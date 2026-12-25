//! Compact binary batch & framed payload codecs matching `server/src/framing.ts`.

use crate::objects::{Kind, is_sha};
use anyhow::{Result, bail};
use serde::{Serialize, de::DeserializeOwned};

pub fn encode_batch(objects: &[(String, Kind, Vec<u8>)]) -> Vec<u8> {
    let cap: usize = objects.iter().map(|(s, _, b)| s.len() + 24 + b.len()).sum();
    let mut out = Vec::with_capacity(cap);
    for (sha, kind, bytes) in objects {
        out.extend_from_slice(format!("{sha} {} {}\n", kind.as_str(), bytes.len()).as_bytes());
        out.extend_from_slice(bytes);
    }
    out
}

pub fn decode_batch(buf: &[u8]) -> Result<Vec<(String, Kind, Vec<u8>)>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < buf.len() {
        let Some(rel_nl) = buf[at..].iter().position(|&b| b == b'\n') else {
            bail!("bad batch framing: missing newline");
        };
        let nl = at + rel_nl;
        let line = std::str::from_utf8(&buf[at..nl])?;
        let mut parts = line.split(' ');
        let sha = parts.next().unwrap_or("");
        let kind_str = parts.next().unwrap_or("");
        let len_str = parts.next().unwrap_or("");
        if parts.next().is_some() {
            bail!("bad batch framing: extra header token");
        }
        let Some(kind) = Kind::parse(kind_str) else {
            bail!("bad batch framing: invalid kind {kind_str}");
        };
        let len: usize = len_str.parse()?;
        if !is_sha(sha) || nl + 1 + len > buf.len() {
            bail!("bad batch framing: invalid sha or truncated payload");
        }
        out.push((sha.to_string(), kind, buf[nl + 1..nl + 1 + len].to_vec()));
        at = nl + 1 + len;
    }
    Ok(out)
}

pub fn encode_framed<T: Serialize>(head: &T, objects: &[(String, Kind, Vec<u8>)]) -> Vec<u8> {
    let mut out = serde_json::to_vec(head).expect("framed head serialization cannot fail");
    out.push(b'\n');
    out.extend_from_slice(&encode_batch(objects));
    out
}

pub fn decode_framed<T: DeserializeOwned>(buf: &[u8]) -> Result<(T, Vec<(String, Kind, Vec<u8>)>)> {
    let Some(nl) = buf.iter().position(|&b| b == b'\n') else {
        bail!("bad framing: missing header newline");
    };
    let head: T = serde_json::from_slice(&buf[..nl])?;
    let objs = decode_batch(&buf[nl + 1..])?;
    Ok((head, objs))
}
