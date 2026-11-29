use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use threadterm_client::Client;

pub(super) const MAX_BYTES: usize = 100 * 1024 * 1024;
const CHUNK_BYTES: usize = 1024 * 1024;

#[derive(Deserialize)]
struct Chunk {
    size: usize,
    offset: usize,
    fingerprint: String,
    chunk: String,
    eof: bool,
}

#[derive(Default)]
struct Download {
    identity: Option<(usize, String)>,
    bytes: Vec<u8>,
}

impl Download {
    fn append(&mut self, reply: Chunk) -> Result<bool> {
        ensure!(reply.size <= MAX_BYTES, "file_too_large");
        ensure!(
            reply.offset == self.bytes.len() && !reply.fingerprint.is_empty(),
            "file_changed"
        );
        if let Some((size, token)) = &self.identity {
            ensure!(
                *size == reply.size && *token == reply.fingerprint,
                "file_changed"
            );
        }
        let remaining = reply
            .size
            .checked_sub(reply.offset)
            .ok_or_else(|| anyhow::anyhow!("file_changed"))?;
        let expected = remaining.min(CHUNK_BYTES);
        ensure!(
            expected > 0 && reply.chunk.len() == expected.div_ceil(3) * 4,
            "file_changed"
        );
        let data = STANDARD.decode(reply.chunk)?;
        ensure!(
            data.len() == expected && reply.eof == (expected == remaining),
            "file_changed"
        );
        if self.identity.is_none() {
            self.bytes.try_reserve_exact(reply.size)?;
            self.identity = Some((reply.size, reply.fingerprint));
        }
        self.bytes.extend(data);
        Ok(reply.eof)
    }
}

pub(super) async fn read(
    client: Client,
    method: &'static str,
    mut params: Value,
) -> Result<Vec<u8>> {
    let mut download = Download::default();
    params["limit"] = json!(CHUNK_BYTES);
    loop {
        params["offset"] = json!(download.bytes.len());
        let reply = client.call(method, params.clone()).await?;
        if download.append(reply)? {
            return Ok(download.bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(offset: usize, data: &[u8], size: usize, eof: bool) -> Chunk {
        Chunk {
            size,
            offset,
            fingerprint: "v1".into(),
            chunk: STANDARD.encode(data),
            eof,
        }
    }

    #[test]
    fn combines_consecutive_pages_from_one_version() {
        let mut doc = Download::default();
        let first = vec![0x55; CHUNK_BYTES];
        let size = CHUNK_BYTES + 3;
        assert!(!doc.append(chunk(0, &first, size, false)).unwrap());
        assert!(doc.append(chunk(CHUNK_BYTES, b"end", size, true)).unwrap());
        assert_eq!(&doc.bytes[..CHUNK_BYTES], first);
        assert_eq!(&doc.bytes[CHUNK_BYTES..], b"end");
    }

    #[test]
    fn rejects_replaced_file_short_or_overlapping_chunks_and_false_eof() {
        let mut doc = Download::default();
        let size = CHUNK_BYTES + 1;
        doc.append(chunk(0, &vec![1; CHUNK_BYTES], size, false))
            .unwrap();
        let mut replaced = chunk(CHUNK_BYTES, b"x", size, true);
        replaced.fingerprint = "v2".into();
        for bad in [
            replaced,
            chunk(CHUNK_BYTES, b"", size, true),
            chunk(CHUNK_BYTES, b"xx", size + 1, true),
            chunk(0, b"x", size, true),
            chunk(CHUNK_BYTES, b"x", size, false),
        ] {
            assert_eq!(doc.append(bad).unwrap_err().to_string(), "file_changed");
            assert_eq!(doc.bytes.len(), CHUNK_BYTES);
        }
        assert_eq!(
            Download::default()
                .append(chunk(0, b"x", MAX_BYTES + 1, false))
                .unwrap_err()
                .to_string(),
            "file_too_large"
        );
    }
}
