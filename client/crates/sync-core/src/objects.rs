//! Content-addressed object format shared with the TypeScript server.
//! Object ID = SHA-256("<kind>\0" || bytes) as 64 lowercase hex characters.
//! Byte-for-byte parity is verified against `server/shared/vectors.json`.

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const OBJECT_VERSION: u32 = 1;
pub const CHUNK_THRESHOLD: u64 = 32 * 1024 * 1024;
pub const CHUNK_SIZE: usize = 8 * 1024 * 1024;
pub const MAX_UPLOAD_OBJECTS: usize = 64;
pub const MAX_REQUEST_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Blob,
    Tree,
    Commit,
    Chunks,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Blob => "blob",
            Kind::Tree => "tree",
            Kind::Commit => "commit",
            Kind::Chunks => "chunks",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "blob" => Some(Kind::Blob),
            "tree" => Some(Kind::Tree),
            "commit" => Some(Kind::Commit),
            "chunks" => Some(Kind::Chunks),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    File,
    Dir,
}

/// One entry in a directory tree. Field order is canonical and must match `server/src/objects.ts`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub name: String,
    pub kind: ItemKind,
    pub sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunks: Option<String>,
}

/// One snapshot commit. Field order is canonical and must match `server/src/objects.ts`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    pub v: u32,
    pub tree: String,
    pub parent: Option<String>,
    pub device: String,
    pub device_name: String,
    pub time: u64,
    pub message: String,
    pub source: String,
}

/// Chunk manifest for files larger than `CHUNK_THRESHOLD`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chunks {
    pub size: u64,
    pub sha: String,
    pub chunks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunk_size: Option<usize>,
}

pub fn object_sha(kind: Kind, bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(kind.as_str().as_bytes());
    h.update([0u8]);
    h.update(bytes);
    hex::encode(h.finalize())
}

pub struct BlobHasher(Sha256);

impl BlobHasher {
    pub fn new() -> Self {
        let mut h = Sha256::new();
        h.update(b"blob\0");
        Self(h)
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub fn finalize(self) -> String {
        hex::encode(self.0.finalize())
    }
}

impl Default for BlobHasher {
    fn default() -> Self {
        Self::new()
    }
}

pub fn is_sha(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 255
        && n != "."
        && n != ".."
        && !n.contains(['/', '\\', '\0'])
}

pub fn encode_tree(items: &[Item]) -> Vec<u8> {
    let mut sorted: Vec<&Item> = items.iter().collect();
    sorted.sort_by(|a, b| a.name.as_bytes().cmp(b.name.as_bytes()));
    serde_json::to_vec(&sorted).expect("tree serialization cannot fail")
}

pub fn empty_tree_bytes() -> Vec<u8> {
    b"[]".to_vec()
}

pub fn empty_tree_sha() -> String {
    object_sha(Kind::Tree, b"[]")
}

pub fn decode_tree(bytes: &[u8]) -> Result<Vec<Item>> {
    let items: Vec<Item> = serde_json::from_slice(bytes)?;
    let mut last: Option<&[u8]> = None;
    for it in &items {
        let is_file = it.kind == ItemKind::File;
        let ok = valid_name(&it.name)
            && is_sha(&it.sha)
            && it.chunks.as_deref().is_none_or(is_sha)
            && (is_file == it.size.is_some())
            && (is_file || (it.chunks.is_none() && it.mtime.is_none()))
            && last.is_none_or(|prev| prev < it.name.as_bytes());
        if !ok {
            bail!("invalid tree item {:?}", it.name);
        }
        last = Some(it.name.as_bytes());
    }
    Ok(items)
}

pub fn encode_commit(c: &Commit) -> Vec<u8> {
    serde_json::to_vec(c).expect("commit serialization cannot fail")
}

pub fn decode_commit(bytes: &[u8]) -> Result<Commit> {
    let c: Commit = serde_json::from_slice(bytes)?;
    if !is_sha(&c.tree) || !c.parent.as_deref().is_none_or(is_sha) {
        bail!("invalid commit sha fields");
    }
    Ok(c)
}

pub fn encode_chunks(c: &Chunks) -> Vec<u8> {
    serde_json::to_vec(c).expect("chunks serialization cannot fail")
}

pub fn decode_chunks(bytes: &[u8]) -> Result<Chunks> {
    let c: Chunks = serde_json::from_slice(bytes)?;
    if !is_sha(&c.sha) || c.chunks.is_empty() || !c.chunks.iter().all(|s| is_sha(s)) {
        bail!("invalid chunks manifest");
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framing::{decode_framed, encode_framed};

    #[derive(Deserialize)]
    struct VecEntry {
        sha: String,
        text: String,
    }
    #[derive(Deserialize)]
    struct PushEntry {
        text: String,
    }
    #[derive(Deserialize)]
    struct Vectors {
        empty_tree: VecEntry,
        blob: VecEntry,
        chunks: VecEntry,
        tree: VecEntry,
        commit: VecEntry,
        push: PushEntry,
    }

    #[test]
    fn matches_shared_vectors_byte_for_byte() {
        let raw = include_str!("../../../../server/shared/vectors.json");
        let v: Vectors = serde_json::from_str(raw).unwrap();

        assert_eq!(empty_tree_sha(), v.empty_tree.sha);

        assert_eq!(object_sha(Kind::Blob, v.blob.text.as_bytes()), v.blob.sha);
        let mut hasher = BlobHasher::new();
        hasher.update(&v.blob.text.as_bytes()[..5]);
        hasher.update(&v.blob.text.as_bytes()[5..]);
        assert_eq!(hasher.finalize(), v.blob.sha);

        let chunks = decode_chunks(v.chunks.text.as_bytes()).unwrap();
        let re_chunks = encode_chunks(&chunks);
        assert_eq!(std::str::from_utf8(&re_chunks).unwrap(), v.chunks.text);
        assert_eq!(object_sha(Kind::Chunks, &re_chunks), v.chunks.sha);

        let mut items = decode_tree(v.tree.text.as_bytes()).unwrap();
        items.reverse();
        let re_tree = encode_tree(&items);
        assert_eq!(std::str::from_utf8(&re_tree).unwrap(), v.tree.text);
        assert_eq!(object_sha(Kind::Tree, &re_tree), v.tree.sha);

        let commit = decode_commit(v.commit.text.as_bytes()).unwrap();
        let re_commit = encode_commit(&commit);
        assert_eq!(std::str::from_utf8(&re_commit).unwrap(), v.commit.text);
        assert_eq!(object_sha(Kind::Commit, &re_commit), v.commit.sha);

        #[derive(Serialize, Deserialize, Debug, PartialEq)]
        struct PushHead {
            expect: Option<String>,
            commit: String,
        }
        let (head, objs): (PushHead, _) = decode_framed(v.push.text.as_bytes()).unwrap();
        assert_eq!(
            head,
            PushHead {
                expect: None,
                commit: v.commit.sha.clone()
            }
        );
        assert_eq!(objs.len(), 1);
        assert_eq!(objs[0].0, v.blob.sha);
        assert_eq!(objs[0].1, Kind::Blob);
        assert_eq!(objs[0].2, v.blob.text.as_bytes());
        let re_framed = encode_framed(&head, &objs);
        assert_eq!(std::str::from_utf8(&re_framed).unwrap(), v.push.text);
    }
}
