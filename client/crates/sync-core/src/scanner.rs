//! Local directory scanner with `(size, mtime)` cache acceleration and streaming
//! chunking for files larger than `CHUNK_THRESHOLD` (32 MiB).

use crate::config::FileEntry;
use crate::ignore::IgnoreRules;
use crate::objects::{
    BlobHasher, CHUNK_SIZE, CHUNK_THRESHOLD, Chunks, Kind, encode_chunks, object_sha, valid_name,
};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::UNIX_EPOCH;

#[derive(Clone, Debug)]
pub struct LocalFile {
    pub entry: FileEntry,
    /// Present only when this file exceeded `chunk_threshold` during this scan.
    pub chunks_manifest: Option<Chunks>,
}

#[derive(Clone, Debug, Default)]
pub struct LocalScan {
    pub files: BTreeMap<String, LocalFile>,
    pub dirs: BTreeSet<String>,
}

pub fn mtime_ms(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn scan_local(root: &Path, baseline: &BTreeMap<String, FileEntry>) -> Result<LocalScan> {
    scan_local_with_limits(root, baseline, CHUNK_THRESHOLD, CHUNK_SIZE)
}

pub fn scan_local_with_limits(
    root: &Path,
    baseline: &BTreeMap<String, FileEntry>,
    chunk_threshold: u64,
    chunk_size: usize,
) -> Result<LocalScan> {
    let ignore = IgnoreRules::load(root);
    let mut scan = LocalScan::default();
    if !root.exists() {
        return Ok(scan);
    }
    walk_dir(root, "", &ignore, baseline, chunk_threshold, chunk_size, &mut scan)?;
    Ok(scan)
}

fn walk_dir(
    abs_dir: &Path,
    rel_prefix: &str,
    ignore: &IgnoreRules,
    baseline: &BTreeMap<String, FileEntry>,
    chunk_threshold: u64,
    chunk_size: usize,
    out: &mut LocalScan,
) -> Result<()> {
    let entries = std::fs::read_dir(abs_dir)
        .with_context(|| format!("read directory {}", abs_dir.display()))?;
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !valid_name(&name) {
            continue;
        }
        let rel = if rel_prefix.is_empty() {
            name.clone()
        } else {
            format!("{rel_prefix}/{name}")
        };
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let is_dir = ft.is_dir();
        if ignore.is_ignored(&rel, is_dir) {
            continue;
        }
        let abs = entry.path();
        if is_dir {
            out.dirs.insert(rel.clone());
            walk_dir(&abs, &rel, ignore, baseline, chunk_threshold, chunk_size, out)?;
        } else if ft.is_file() {
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let size = meta.len();
            let mt = mtime_ms(&meta);

            // Fast path: unchanged (size, mtime) reuses cached SHA without re-reading file.
            if let Some(prev) = baseline.get(&rel)
                && prev.size == size
                && prev.mtime_ms == mt
            {
                out.files.insert(
                    rel,
                    LocalFile {
                        entry: prev.clone(),
                        chunks_manifest: None,
                    },
                );
                continue;
            }

            let hashed = hash_file(&abs, size, mt, chunk_threshold, chunk_size)?;
            out.files.insert(rel, hashed);
        }
    }
    Ok(())
}

pub fn hash_file(
    path: &Path,
    size: u64,
    mtime_ms: u64,
    chunk_threshold: u64,
    chunk_size: usize,
) -> Result<LocalFile> {
    let mut f = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut whole = BlobHasher::new();

    if size <= chunk_threshold {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            whole.update(&buf[..n]);
        }
        let sha = whole.finalize();
        return Ok(LocalFile {
            entry: FileEntry {
                sha,
                size,
                mtime_ms,
                chunks: None,
            },
            chunks_manifest: None,
        });
    }

    // Streaming chunked hashing: peak memory stays bounded to `chunk_size` (8 MiB).
    let mut chunk_shas = Vec::new();
    let mut chunk_buf = vec![0u8; chunk_size];
    loop {
        let mut filled = 0usize;
        while filled < chunk_size {
            let n = f.read(&mut chunk_buf[filled..])?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        if filled == 0 {
            break;
        }
        let slice = &chunk_buf[..filled];
        whole.update(slice);
        chunk_shas.push(object_sha(Kind::Blob, slice));
    }

    let whole_sha = whole.finalize();
    let manifest = Chunks {
        size,
        sha: whole_sha.clone(),
        chunks: chunk_shas,
        chunk_size: (chunk_size != CHUNK_SIZE).then_some(chunk_size),
    };
    let manifest_bytes = encode_chunks(&manifest);
    let manifest_sha = object_sha(Kind::Chunks, &manifest_bytes);

    Ok(LocalFile {
        entry: FileEntry {
            sha: whole_sha,
            size,
            mtime_ms,
            chunks: Some(manifest_sha),
        },
        chunks_manifest: Some(manifest),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_recursively_and_chunks_large_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sub/empty")).unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
        let big = vec![0x42u8; 100_000];
        std::fs::write(dir.path().join("sub/big.bin"), &big).unwrap();

        let scan = scan_local_with_limits(dir.path(), &BTreeMap::new(), 50_000, 32_768).unwrap();
        assert!(scan.dirs.contains("sub"));
        assert!(scan.dirs.contains("sub/empty"));
        assert_eq!(scan.files["a.txt"].entry.size, 5);
        assert!(scan.files["a.txt"].entry.chunks.is_none());

        let bf = &scan.files["sub/big.bin"];
        assert_eq!(bf.entry.size, 100_000);
        assert_eq!(bf.entry.sha, object_sha(Kind::Blob, &big));
        assert!(bf.entry.chunks.is_some());
        let manifest = bf.chunks_manifest.as_ref().unwrap();
        assert_eq!(manifest.chunks.len(), 4);
        assert_eq!(manifest.chunk_size, Some(32_768));
    }
}
