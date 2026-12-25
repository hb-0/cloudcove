import { describe, expect, it } from "vitest";
import vectors from "../shared/vectors.json";
import { decodeBatch, decodeFramed, encodeBatch, encodeFramed } from "../src/framing";
import {
  EMPTY_TREE_SHA,
  decodeChunks,
  decodeCommit,
  decodeTree,
  diff,
  encodeChunks,
  encodeCommit,
  encodeTree,
  introduced,
  objectSha,
  splitPath,
  verifyObject,
  type Item,
} from "../src/objects";

const utf8 = (s: string) => new TextEncoder().encode(s);
const text = (b: Uint8Array) => new TextDecoder().decode(b);

describe("CAS objects & cross-language vectors", () => {
  it("matches server/shared/vectors.json byte-for-byte", () => {
    expect(EMPTY_TREE_SHA).toBe(vectors.empty_tree.sha);

    const blobBytes = utf8(vectors.blob.text);
    expect(objectSha("blob", blobBytes)).toBe(vectors.blob.sha);
    expect(verifyObject("blob", vectors.blob.sha, blobBytes)).toBe(true);

    const chunksObj = decodeChunks(utf8(vectors.chunks.text));
    const reChunks = encodeChunks(chunksObj);
    expect(text(reChunks)).toBe(vectors.chunks.text);
    expect(objectSha("chunks", reChunks)).toBe(vectors.chunks.sha);

    const treeItems = decodeTree(utf8(vectors.tree.text));
    // Re-encode from shuffled order must produce identical canonical bytes & SHA.
    const reTree = encodeTree([...treeItems].reverse());
    expect(text(reTree)).toBe(vectors.tree.text);
    expect(objectSha("tree", reTree)).toBe(vectors.tree.sha);

    const commitObj = decodeCommit(utf8(vectors.commit.text));
    const reCommit = encodeCommit(commitObj);
    expect(text(reCommit)).toBe(vectors.commit.text);
    expect(objectSha("commit", reCommit)).toBe(vectors.commit.sha);

    const [head, objs] = decodeFramed<{ expect: string | null; commit: string }>(utf8(vectors.push.text));
    expect(head).toEqual({ expect: null, commit: vectors.commit.sha });
    expect(objs).toHaveLength(1);
    expect(objs[0][0]).toBe(vectors.blob.sha);
    expect(objs[0][1]).toBe("blob");
    expect(text(objs[0][2])).toBe(vectors.blob.text);
    expect(text(encodeFramed(head, objs))).toBe(vectors.push.text);
  });

  it("rejects malformed paths, unsorted trees and tampered objects", () => {
    expect(splitPath("")).toEqual([]);
    expect(splitPath("/")).toEqual([]);
    expect(splitPath("/docs/中文/a.md/")).toEqual(["docs", "中文", "a.md"]);
    expect(splitPath("../secret")).toBeNull();
    expect(splitPath("a/../b")).toBeNull();
    expect(splitPath("a/./b")).toBeNull();
    expect(splitPath("a\\b")).toBeNull();
    expect(splitPath("a\0b")).toBeNull();

    const unsorted = utf8(
      JSON.stringify([
        { name: "b.txt", kind: "file", sha: vectors.blob.sha, size: 1 },
        { name: "a.txt", kind: "file", sha: vectors.blob.sha, size: 1 },
      ]),
    );
    expect(() => decodeTree(unsorted)).toThrow();
    expect(verifyObject("blob", vectors.blob.sha, utf8("tampered"))).toBe(false);

    const batch = encodeBatch([[vectors.blob.sha, "blob", utf8(vectors.blob.text)]]);
    expect(decodeBatch(batch)).toHaveLength(1);
    expect(() => decodeBatch(batch.subarray(0, batch.length - 1))).toThrow();
  });

  it("computes introduced objects and file diffs accurately", async () => {
    const trees = new Map<string, Item[]>();
    const putTree = (items: Item[]) => {
      const b = encodeTree(items);
      const s = objectSha("tree", b);
      trees.set(s, items);
      return s;
    };
    const shaA = objectSha("blob", utf8("A"));
    const shaB = objectSha("blob", utf8("B"));
    const shaC = objectSha("blob", utf8("C"));

    const sub1 = putTree([{ name: "x.txt", kind: "file", sha: shaA, size: 1 }]);
    const root1 = putTree([
      { name: "keep.txt", kind: "file", sha: shaA, size: 1 },
      { name: "sub", kind: "dir", sha: sub1 },
    ]);

    const sub2 = putTree([
      { name: "x.txt", kind: "file", sha: shaB, size: 1 },
      { name: "y.txt", kind: "file", sha: shaC, size: 1 },
    ]);
    const root2 = putTree([
      { name: "keep.txt", kind: "file", sha: shaA, size: 1 },
      { name: "sub", kind: "dir", sha: sub2 },
    ]);

    const fetch = async (s: string) => trees.get(s)!;
    const added = await introduced(root2, root1, fetch);
    expect(added.map(([s, k]) => `${k}:${s}`)).toEqual([
      `tree:${root2}`,
      `tree:${sub2}`,
      `blob:${shaB}`,
      `blob:${shaC}`,
    ]);

    const changes = await diff(root1, root2, fetch);
    expect(changes.map(([p, before, after]) => [p, before?.sha ?? null, after?.sha ?? null])).toEqual([
      ["sub/x.txt", shaA, shaB],
      ["sub/y.txt", null, shaC],
    ]);
  });
});
