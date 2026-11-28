//! Optional, observational notices from terminal output. Neither notice sends input.
use regex::{Regex, bytes::Regex as ByteRegex};
use std::{collections::HashSet, sync::LazyLock};

static ANSI: LazyLock<ByteRegex> = LazyLock::new(|| {
    ByteRegex::new(r"(?-u)\x1b(?:\][^\x07]*(?:\x07|\x1b\\)|\[[0-?]*[ -/]*[@-~])").unwrap()
});
static PROMPT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|\n)\s*(?:[›❯]|(?:ask|message)\s+(?:codex|claude|kimi|gemini|opencode))\s*$",
    )
    .unwrap()
});
static LOOPBACK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b(https?)://(localhost|127\.0\.0\.1|\[::1\]):(\d{1,5})(?:[/:[:space:]'"\x60)|,;]|$)"#).unwrap()
});
static WEB_LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)https?://[^\s<>"'\x00-\x1f]+"#).unwrap());

pub(crate) fn link_at(line: &str, byte: usize) -> Option<String> {
    let part = WEB_LINK
        .find_iter(line)
        .find(|m| m.start() <= byte && byte < m.end())?;
    let url = part.as_str().trim_end_matches(['.', ',', ';', ')', '}']);
    let parsed = url::Url::parse(url).ok()?;
    parsed.has_host().then(|| url.to_owned())
}

#[derive(Default)]
pub(crate) struct OutputHints {
    pub complete: bool,
    pub offer: Option<String>,
    completion_enabled: bool,
    offers_enabled: bool,
    tail: Vec<u8>,
    pending: Vec<u8>,
    discarding: bool,
    ports: HashSet<u16>,
}

impl OutputHints {
    pub fn configure(&mut self, completion: bool, offers: bool) {
        self.completion_enabled = completion;
        self.offers_enabled = offers;
        if !completion {
            self.complete = false;
            self.tail.clear();
        }
        if !offers {
            self.offer = None;
            self.pending.clear();
            self.discarding = false;
        }
    }
    pub fn push(&mut self, bytes: &[u8]) {
        if self.completion_enabled {
            let chunk = &bytes[bytes.len().saturating_sub(4096)..];
            let remove = (self.tail.len() + chunk.len()).saturating_sub(4096);
            self.tail.drain(..remove);
            self.tail.extend_from_slice(chunk);
            self.complete = PROMPT.is_match(&String::from_utf8_lossy(
                &ANSI.replace_all(&self.tail, &b""[..]),
            ));
        }
        if !self.offers_enabled {
            return;
        }
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            let ended = part.ends_with(b"\n");
            if self.pending.len() + part.len() > 16 * 1024 {
                self.discarding = true;
                self.pending.clear();
            }
            if !self.discarding {
                self.pending.extend_from_slice(part);
            }
            if ended {
                if !self.discarding && self.ports.len() < 256 {
                    let plain = ANSI.replace_all(&self.pending, &b""[..]);
                    let text = String::from_utf8_lossy(&plain);
                    if let Some(cap) = LOOPBACK.captures(&text)
                        && let Ok(port) = cap[3].parse::<u16>()
                        && port != 0
                        && self.ports.insert(port)
                    {
                        self.offer = Some(format!(
                            "{}://{}:{port}",
                            cap[1].to_ascii_lowercase(),
                            cap[2].to_ascii_lowercase()
                        ));
                    }
                }
                self.discarding = false;
                self.pending.clear();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{OutputHints, link_at};
    #[test]
    fn prompt_and_local_offer_survive_arbitrary_chunks() {
        let mut h = OutputHints::default();
        h.configure(true, true);
        h.push(b"http://local");
        h.push(b"host:5173/path\n\x1b[32mAsk Co");
        h.push(b"dex\x1b[0m");
        assert!(h.complete);
        assert_eq!(h.offer.as_deref(), Some("http://localhost:5173"));
        h.push(b"\nhttps://localhost:44evil\nhttp://example.com:4321/\n");
        assert!(!h.complete);
        assert_eq!(h.offer.as_deref(), Some("http://localhost:5173"));
        h.configure(false, false);
        assert!(h.offer.is_none());
    }
    #[test]
    fn only_http_links_under_the_pointer_open() {
        assert_eq!(
            link_at("See https://example.com/a.", 11).as_deref(),
            Some("https://example.com/a")
        );
        assert!(link_at("See https://example.com", 0).is_none());
        assert!(link_at("file:///C:/demo", 8).is_none());
    }
}
