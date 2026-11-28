use gpui_kit::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

pub const MAX_FILE_CONTEXTS: usize = 12;
const MAX_CONTEXT_BYTES: usize = 128 * 1024;
static CONTEXT_IO: OnceLock<Mutex<()>> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileContext {
    pub id: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    #[serde(default)]
    pub external: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
}

fn root() -> Option<PathBuf> {
    std::env::var_os("THREADTERM_NATIVE_DATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("ThreadTermNative"))
        })
}
fn file_in(root: &Path, session: &str) -> Option<PathBuf> {
    if session.is_empty() || session.len() > 256 {
        return None;
    }
    let name = session
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    Some(root.join("file-contexts").join(format!("{name}.json")))
}
fn file(session: &str) -> Option<PathBuf> {
    root().and_then(|root| file_in(&root, session))
}
fn load_file(path: &Path) -> Vec<FileContext> {
    if fs::metadata(path).map_or(true, |meta| meta.len() > 512 * 1024) {
        return Vec::new();
    }
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<FileContext>>(&bytes).ok())
        .map(|items| {
            items
                .into_iter()
                .filter(valid)
                .take(MAX_FILE_CONTEXTS)
                .collect()
        })
        .unwrap_or_default()
}
fn save_file(path: &Path, contexts: &[FileContext]) {
    let Some(parent) = path.parent() else { return };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let Ok(bytes) = serde_json::to_vec(contexts) else {
        return;
    };
    let tmp = parent.join(format!(".context-{}.tmp", uuid::Uuid::new_v4()));
    if fs::write(&tmp, bytes).is_ok() {
        // `rename` maps to replace-capable MoveFileExW for this native target.
        // Never delete the old profile after an unrelated rename failure.
        if fs::rename(&tmp, path).is_err() {
            let _ = fs::remove_file(tmp);
        }
    }
}
fn mutate_file<T>(path: &Path, mutate: impl FnOnce(&mut Vec<FileContext>) -> T) -> T {
    let mut items = load_file(path);
    let value = mutate(&mut items);
    save_file(path, &items);
    value
}
fn valid(value: &FileContext) -> bool {
    !value.path.trim().is_empty()
        && value.path.encode_utf16().count() <= 4_096
        && !value.path.chars().any(char::is_control)
        && value.start_line.is_none_or(|line| line > 0)
        && value
            .end_line
            .is_none_or(|line| line > 0 && value.start_line.is_some())
        && !matches!((value.start_line, value.end_line), (Some(start), Some(end)) if end < start)
        && value
            .quote
            .as_ref()
            .is_none_or(|text| text.len() <= 32 * 1024)
}
fn key(value: &FileContext) -> (String, Option<u32>, Option<u32>, Option<&str>) {
    let slashed = value.path.replace('\\', "/");
    let is_unc = slashed.starts_with("//");
    let parts = slashed
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    let path = if is_unc {
        format!("//{}", parts.to_lowercase())
    } else if parts.as_bytes().get(1) == Some(&b':') {
        parts.to_lowercase()
    } else {
        parts
    };
    (
        path,
        value.start_line,
        value.end_line,
        value.quote.as_deref(),
    )
}
fn fence(text: &str) -> String {
    let longest = text.split(|ch| ch != '`').map(str::len).max().unwrap_or(0);
    "`".repeat(longest.max(3) + 1)
}

impl FileContext {
    pub fn new(
        path: String,
        start_line: Option<u32>,
        end_line: Option<u32>,
        external: bool,
        quote: Option<String>,
    ) -> Option<Self> {
        let context = Self {
            id: uuid::Uuid::new_v4().to_string(),
            path,
            start_line,
            end_line,
            external,
            quote: quote.filter(|text| !text.trim().is_empty()),
        };
        valid(&context).then_some(context)
    }
    pub fn load(session: &str) -> Vec<Self> {
        let Some(path) = file(session) else {
            return Vec::new();
        };
        let Ok(_guard) = CONTEXT_IO.get_or_init(|| Mutex::new(())).lock() else {
            return Vec::new();
        };
        load_file(&path)
    }
    /// Mutates the newest persisted tray state while holding the native
    /// process lock. Callers use this for actions, rather than writing a stale
    /// whole-vector snapshot from a second window.
    pub fn attach_persist(session: &str, item: Self) -> Option<(Vec<Self>, bool)> {
        Self::mutate_persisted(session, |items| {
            let attached = Self::attach(items, item);
            (items.clone(), attached)
        })
    }
    pub fn remove_persist(session: &str, id: &str) -> Option<Vec<Self>> {
        Self::mutate_persisted(session, |items| {
            Self::remove(items, id);
            items.clone()
        })
    }
    pub fn remove_sent_persist(session: &str, sent_ids: &HashSet<String>) -> Option<Vec<Self>> {
        Self::mutate_persisted(session, |items| {
            Self::remove_sent(items, sent_ids);
            items.clone()
        })
    }
    fn mutate_persisted<T>(session: &str, mutate: impl FnOnce(&mut Vec<Self>) -> T) -> Option<T> {
        let path = file(session)?;
        let _guard = CONTEXT_IO.get_or_init(|| Mutex::new(())).lock().ok()?;
        Some(mutate_file(&path, mutate))
    }
    pub fn attach(items: &mut Vec<Self>, item: Self) -> bool {
        if items.iter().any(|existing| key(existing) == key(&item)) {
            return true;
        }
        if items.len() >= MAX_FILE_CONTEXTS {
            return false;
        }
        items.push(item);
        true
    }
    pub fn remove(items: &mut Vec<Self>, id: &str) -> bool {
        let before = items.len();
        items.retain(|item| item.id != id);
        items.len() != before
    }
    /// Drops just the contexts present in a completed request. Contexts attached
    /// while that request was in flight remain available for the next message.
    pub fn remove_sent(items: &mut Vec<Self>, sent_ids: &HashSet<String>) {
        items.retain(|item| !sent_ids.contains(&item.id));
    }
    pub fn label(&self) -> String {
        match (self.start_line, self.end_line) {
            (Some(start), Some(end)) if start != end => format!("{}:{start}-{end}", self.path),
            (Some(line), _) => format!("{}:{line}", self.path),
            _ => self.path.clone(),
        }
    }
    /// Stable presentation data for host composer trays. Keeping the UIA
    /// vocabulary here makes shell integrations use the same removable item.
    pub fn remove_button_id(&self) -> String {
        format!("remove-file-context-{}", self.id)
    }
    pub fn remove_label(&self, zh: bool) -> &'static str {
        if zh {
            "移除文件上下文"
        } else {
            "Remove file context"
        }
    }
    pub fn attach_to_draft(
        session: &str,
        items: &mut Vec<Self>,
        context: Self,
        zh: bool,
    ) -> Result<(), String> {
        let accepted =
            if let Some((latest, accepted)) = Self::attach_persist(session, context.clone()) {
                *items = latest;
                accepted
            } else {
                Self::attach(items, context)
            };
        if accepted {
            Ok(())
        } else {
            Err(if zh {
                "最多可添加 12 个文件上下文。"
            } else {
                "At most 12 file contexts can be attached."
            }
            .into())
        }
    }

    pub fn complete_send(session: &str, items: &mut Vec<Self>, sent: &HashSet<String>) {
        if let Some(latest) = Self::remove_sent_persist(session, sent) {
            *items = latest;
        } else {
            Self::remove_sent(items, sent);
        }
    }

    pub fn tray<T: 'static>(
        items: &[Self],
        zh: bool,
        fill: Hsla,
        muted: Hsla,
        state: fn(&mut T) -> (&str, &mut Vec<Self>),
        cx: &mut Context<T>,
    ) -> Option<AnyElement> {
        if items.is_empty() {
            return None;
        }
        let remove = move |host: &mut T, id: &str, cx: &mut Context<T>| {
            let (session, items) = state(host);
            if let Some(latest) = Self::remove_persist(session, id) {
                *items = latest;
            } else {
                Self::remove(items, id);
            }
            cx.notify();
        };
        let chips = items.iter().map(|item| {
            let click_id = item.id.clone();
            let key_id = click_id.clone();
            let button_id = item.remove_button_id();
            let label = item.label();
            div()
                .id(SharedString::from(format!("file-context-{}", item.id)))
                .role(Role::Group)
                .aria_label(label.clone())
                .max_w_full()
                .h(px(22.))
                .px(px(7.))
                .rounded(px(5.))
                .bg(fill)
                .flex()
                .items_center()
                .gap(px(5.))
                .child(div().min_w_0().truncate().child(label))
                .child(
                    div()
                        .id(SharedString::from(button_id.clone()))
                        .accessibility_id(button_id)
                        .role(Role::Button)
                        .aria_label(item.remove_label(zh))
                        .focusable()
                        .tab_stop(true)
                        .cursor_pointer()
                        .size(px(16.))
                        .rounded(px(3.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .focus_visible(move |button| button.border_1().border_color(muted))
                        .on_key_down(cx.listener(move |host, event: &KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "space" | "enter") {
                                remove(host, &key_id, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .on_click(cx.listener(move |host, _, _, cx| remove(host, &click_id, cx)))
                        .child(svg().path("icons/x.svg").size(px(10.)).text_color(muted)),
                )
        });
        Some(
            div()
                .px(px(8.))
                .pt(px(8.))
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .children(chips)
                .into_any_element(),
        )
    }

    pub fn envelope(items: &[Self], text: &str) -> Option<String> {
        if items.is_empty() {
            // An image-only native chat send has no text, and must continue to
            // work exactly as it did before the context tray existed.
            return Some(text.to_owned());
        }
        let mut blocks = Vec::new();
        for (index, item) in items.iter().enumerate() {
            if let Some(quote) = &item.quote {
                let marker = fence(quote);
                blocks.push(format!(
                    "[ThreadTerm context {}/{}] Quote: {}\n{}text\n{}\n{}",
                    index + 1,
                    items.len(),
                    item.path,
                    marker,
                    quote,
                    marker
                ));
            } else {
                let range = match (item.start_line, item.end_line) {
                    (Some(start), Some(end)) if start != end => format!(":{start}-{end}"),
                    (Some(line), _) => format!(":{line}"),
                    _ => String::new(),
                };
                blocks.push(format!(
                    "[ThreadTerm context {}/{}] File: {}{}",
                    index + 1,
                    items.len(),
                    item.path,
                    range
                ));
            }
        }
        blocks.push(format!("[ThreadTerm message]\n{text}"));
        let result = blocks.join("\n");
        (result.len() <= MAX_CONTEXT_BYTES).then_some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::{FileContext, MAX_FILE_CONTEXTS, file_in, load_file, mutate_file, save_file};
    use std::{collections::HashSet, fs, path::Path};
    #[test]
    fn file_uses_desktop_context_envelope() {
        let item = FileContext::new("src/lib.rs".into(), Some(2), Some(4), false, None).unwrap();
        assert_eq!(
            FileContext::envelope(&[item], "Review").unwrap(),
            "[ThreadTerm context 1/1] File: src/lib.rs:2-4\n[ThreadTerm message]\nReview"
        );
    }
    #[test]
    fn duplicate_range_is_not_added() {
        let a = FileContext::new("src/lib.rs".into(), Some(2), Some(2), false, None).unwrap();
        let b = FileContext::new("src/lib.rs".into(), Some(2), Some(2), false, None).unwrap();
        let mut items = vec![a];
        assert!(FileContext::attach(&mut items, b));
        assert_eq!(items.len(), 1);
    }
    #[test]
    fn external_selection_uses_quote_block() {
        let item = FileContext::new(
            "C:\\outside.txt".into(),
            None,
            None,
            true,
            Some("selected".into()),
        )
        .unwrap();
        assert!(
            FileContext::envelope(&[item], "")
                .unwrap()
                .contains("Quote: C:\\outside.txt\n````text\nselected\n````")
        );
    }
    #[test]
    fn session_files_are_isolated_and_safe_without_process_environment() {
        let root = Path::new("data");
        assert_eq!(
            file_in(root, "session/a").unwrap(),
            Path::new("data/file-contexts/73657373696f6e2f61.json")
        );
        assert_ne!(file_in(root, "a").unwrap(), file_in(root, "b").unwrap());
    }
    #[test]
    fn persists_a_session_without_mutating_process_environment() {
        let root =
            std::env::temp_dir().join(format!("threadterm-file-context-{}", uuid::Uuid::new_v4()));
        let path = file_in(&root, "session/a").unwrap();
        let item = FileContext::new("src/lib.rs".into(), Some(1), Some(1), false, None).unwrap();
        save_file(&path, &[item.clone()]);
        assert_eq!(load_file(&path), vec![item]);
        let _ = fs::remove_dir_all(root);
    }
    #[test]
    fn persisted_mutations_do_not_clobber_a_second_stale_view() {
        let root =
            std::env::temp_dir().join(format!("threadterm-file-context-{}", uuid::Uuid::new_v4()));
        let path = file_in(&root, "shared-session").unwrap();
        let first = FileContext::new("first.rs".into(), None, None, false, None).unwrap();
        let second = FileContext::new("second.rs".into(), None, None, false, None).unwrap();
        mutate_file(&path, |items| {
            assert!(FileContext::attach(items, first.clone()))
        });
        // This represents another window whose in-memory tray was still empty.
        mutate_file(&path, |items| {
            assert!(FileContext::attach(items, second.clone()))
        });
        assert_eq!(load_file(&path).len(), 2);
        mutate_file(&path, |items| {
            assert!(FileContext::remove(items, &first.id))
        });
        assert_eq!(load_file(&path), vec![second]);
        let _ = fs::remove_dir_all(root);
    }
    #[test]
    fn remove_and_completed_send_keep_newer_contexts() {
        let first = FileContext::new("a.rs".into(), None, None, false, None).unwrap();
        let newer = FileContext::new("b.rs".into(), None, None, false, None).unwrap();
        let mut items = vec![first.clone(), newer.clone()];
        FileContext::remove_sent(&mut items, &HashSet::from([first.id.clone()]));
        assert_eq!(items, vec![newer]);
        let newer_id = items[0].id.clone();
        assert!(FileContext::remove(&mut items, &newer_id));
        assert!(items.is_empty());
    }
    #[test]
    fn attachment_limit_does_not_replace_existing_items() {
        let mut items = Vec::new();
        for index in 0..MAX_FILE_CONTEXTS {
            assert!(FileContext::attach(
                &mut items,
                FileContext::new(format!("{index}.rs"), None, None, false, None).unwrap()
            ));
        }
        assert!(!FileContext::attach(
            &mut items,
            FileContext::new("too-many.rs".into(), None, None, false, None).unwrap()
        ));
        assert_eq!(items.len(), MAX_FILE_CONTEXTS);
    }
}
