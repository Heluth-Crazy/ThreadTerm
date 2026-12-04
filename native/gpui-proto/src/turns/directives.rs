//! Codex writes inline directives into its prose (#91), in the generic `:name[label]{attributes}` form:
//! `:codex-file-citation[label]{path="src/a.rs" line_range_start="3" line_range_end="9"}` cites a file and
//! `:codex-followup[Run tests]{prompt="Run tests"}` suggests a next message. The chat shows a citation as a file link
//! (its label, else the file name and lines) that opens like any other file link, and a follow-up as its label. Code
//! spans and fenced code keep the source as written; a directive that cannot be read stays as it is.

use std::borrow::Cow;

const CITATION: &str = "codex-file-citation";
const FOLLOWUP: &str = "codex-followup";

/// `text` with every readable Codex directive outside code replaced by the Markdown it shows as.
pub(crate) fn render(text: &str) -> Cow<'_, str> {
    if !text.contains(":codex-") {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    // The open fence's character and length.
    let mut fence: Option<(u8, usize)> = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start_matches(' ');
        let may_fence = line.len() - trimmed.len() <= 3;
        let run = |c: u8| trimmed.bytes().take_while(|&b| b == c).count();
        if let Some((c, length)) = fence {
            if may_fence && run(c) >= length && trimmed[run(c)..].trim().is_empty() {
                fence = None;
            }
            out.push_str(line);
            continue;
        }
        if may_fence && let Some(c) = [b'`', b'~'].into_iter().find(|&c| run(c) >= 3) {
            fence = Some((c, run(c)));
            out.push_str(line);
            continue;
        }
        render_line(line, &mut out);
    }
    Cow::Owned(out)
}

fn render_line(line: &str, out: &mut String) {
    let bytes = line.as_bytes();
    let mut copied = 0;
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'`' => {
                // A code span runs to the next backtick run of the same length on this line.
                let ticks = bytes[at..].iter().take_while(|&&b| b == b'`').count();
                let after = at + ticks;
                at = find_run(bytes, after, ticks).map_or(after, |close| close + ticks);
            }
            b'\\' => at += 2,
            b':' => match directive(&line[at..]) {
                Some((length, shown)) => {
                    out.push_str(&line[copied..at]);
                    out.push_str(&shown);
                    at += length;
                    copied = at;
                }
                None => at += 1,
            },
            _ => at += 1,
        }
    }
    out.push_str(&line[copied.min(line.len())..]);
}

/// Where the next run of exactly `length` backticks starts.
fn find_run(bytes: &[u8], from: usize, length: usize) -> Option<usize> {
    let mut at = from;
    while at < bytes.len() {
        if bytes[at] == b'`' {
            let run = bytes[at..].iter().take_while(|&&b| b == b'`').count();
            if run == length {
                return Some(at);
            }
            at += run;
        } else {
            at += 1;
        }
    }
    None
}

/// The directive at the start of `text` (which starts with `:`): its length and what it shows as.
fn directive(text: &str) -> Option<(usize, String)> {
    let rest = &text[1..];
    let name = [CITATION, FOLLOWUP].into_iter().find(|name| rest.starts_with(name))?;
    let mut at = 1 + name.len();
    if text[at..].starts_with(|c: char| c.is_alphanumeric() || c == '-' || c == '_') {
        return None;
    }
    let label = if text[at..].starts_with('[') {
        let (label, length) = bracketed(&text[at..])?;
        at += length;
        Some(label)
    } else {
        None
    };
    let attributes = if text[at..].starts_with('{') {
        let (attributes, length) = attributes(&text[at..])?;
        at += length;
        attributes
    } else {
        Vec::new()
    };
    let attribute = |key: &str| attributes.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str());
    let label = label.map(str::trim).filter(|label| !label.is_empty());
    let shown = if name == CITATION {
        match attribute("path").map(str::trim).filter(|path| !path.is_empty() && !path.chars().any(char::is_control)) {
            Some(path) => citation_link(path, label, attribute("line_range_start"), attribute("line_range_end")),
            // A citation without a file reads as its label.
            None => escape(label.unwrap_or_default()),
        }
    } else {
        escape(label.or_else(|| attribute("prompt").map(str::trim)).unwrap_or_default())
    };
    Some((at, shown))
}

fn citation_link(path: &str, label: Option<&str>, start: Option<&str>, end: Option<&str>) -> String {
    let line = |value: Option<&str>| value.and_then(|value| value.trim().parse::<u32>().ok()).filter(|line| *line > 0);
    let (start, end) = (line(start), line(end));
    let shown = label.map(str::to_owned).unwrap_or_else(|| {
        let name = path.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(path);
        match (start, end) {
            (Some(start), Some(end)) if end > start => format!("{name}:{start}-{end}"),
            (Some(start), _) => format!("{name}:{start}"),
            _ => name.to_owned(),
        }
    });
    // The link decodes one percent layer (`shell::chat_links`), and Markdown would read `\.` or `&amp;` in a
    // destination as escapes: those characters travel percent-encoded, so the path arrives as written.
    let mut href = String::with_capacity(path.len() + 8);
    for c in path.chars() {
        match c {
            '%' | '#' | '<' | '>' | '\\' | '&' => href.push_str(&format!("%{:02X}", c as u32)),
            c => href.push(c),
        }
    }
    if let Some(start) = start {
        href.push_str(&format!("#L{start}"));
    }
    format!("[{}](<{href}>)", escape(&shown))
}

/// Text that Markdown shows as written.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '~' | '|' | '&' | '!' | ':') {
            out.push('\\');
        }
        out.push(if c.is_control() { ' ' } else { c });
    }
    out
}

/// `[label]` at the start of `text`, brackets balanced, on one line: the label and the length taken.
fn bracketed(text: &str) -> Option<(&str, usize)> {
    let mut depth = 0usize;
    let mut escaped = false;
    for (at, c) in text.char_indices() {
        match c {
            '\n' => return None,
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&text[1..at], at + 1));
                }
            }
            _ => {}
        }
    }
    None
}

/// `{key="value" key='value' key=value key}` at the start of `text`, on one line: the pairs and the length taken.
fn attributes(text: &str) -> Option<(Vec<(String, String)>, usize)> {
    let bytes = text.as_bytes();
    let mut pairs = Vec::new();
    let mut at = 1;
    loop {
        while at < bytes.len() && matches!(bytes[at], b' ' | b'\t') {
            at += 1;
        }
        match bytes.get(at)? {
            b'}' => return Some((pairs, at + 1)),
            b'\n' | b'\r' => return None,
            _ => {}
        }
        let key_start = at;
        while at < bytes.len() && !matches!(bytes[at], b'=' | b' ' | b'\t' | b'}' | b'\n' | b'\r') {
            at += 1;
        }
        let key = text[key_start..at].to_owned();
        let mut value = String::new();
        if bytes.get(at) == Some(&b'=') {
            at += 1;
            match bytes.get(at)? {
                quote @ (b'"' | b'\'') => {
                    let close = text[at + 1..].find(*quote as char)? + at + 1;
                    value = text[at + 1..close].to_owned();
                    if value.contains('\n') {
                        return None;
                    }
                    at = close + 1;
                }
                _ => {
                    let value_start = at;
                    while at < bytes.len() && !matches!(bytes[at], b' ' | b'\t' | b'}' | b'\n' | b'\r') {
                        at += 1;
                    }
                    value = text[value_start..at].to_owned();
                }
            }
        }
        if key.is_empty() {
            return None;
        }
        pairs.push((key, value));
    }
}

#[cfg(test)]
mod tests {
    use super::render;

    #[test]
    fn a_citation_reads_as_a_file_link() {
        assert_eq!(
            render(r#"See :codex-file-citation[a.ts]{path="src/a.ts" line_range_start="3"} now."#),
            "See [a.ts](<src/a.ts#L3>) now."
        );
        assert_eq!(
            render(r#"Read :codex-file-citation{path='src/main.ts' line_range_start=42 line_range_end="48" git_url="https://x"}."#),
            "Read [main.ts\\:42-48](<src/main.ts#L42>)."
        );
        assert_eq!(
            render(r#"Created :codex-file-citation{path="outputs/report.xlsx" purpose="output"}."#),
            "Created [report.xlsx](<outputs/report.xlsx>)."
        );
    }

    #[test]
    fn windows_paths_arrive_as_written() {
        let shown = render(r#":codex-file-citation{path="D:\work\.codex\100% #1.md" line_range_start="7"}"#);
        assert_eq!(shown, "[100% #1.md\\:7](<D:%5Cwork%5C.codex%5C100%25 %231.md#L7>)");
        let href = shown.split("(<").nth(1).unwrap().trim_end_matches(">)");
        let (path, line, _) = crate::shell::file_location(href);
        assert_eq!(line, Some(7));
        assert_eq!(percent_encoding::percent_decode_str(path).decode_utf8().unwrap(), r"D:\work\.codex\100% #1.md");
    }

    #[test]
    fn a_followup_reads_as_its_label() {
        assert_eq!(render(r#"Next: :codex-followup[Run tests]{prompt="Run the tests"}"#), "Next: Run tests");
        assert_eq!(render(r#":codex-followup{prompt="Run the tests"}"#), "Run the tests");
    }

    #[test]
    fn code_and_unreadable_directives_stay_as_written() {
        let code = "Use `:codex-file-citation{path=\"a.rs\"}` and\n```\n:codex-file-citation{path=\"b.rs\"}\n```\n";
        assert_eq!(render(code), code);
        for text in [
            ":codex-file-citations{path=\"a.rs\"}",
            ":codex-file-citation{path=\"a.rs\"",
            ":codex-file-citation[open{path=\"a.rs\"}",
            "plain text: no directive",
        ] {
            assert_eq!(render(text), text);
        }
        assert_eq!(render(":codex-file-citation{purpose='output'} done"), " done");
        assert_eq!(render(":codex-file-citation[the report]{purpose='output'}"), "the report");
    }
}
