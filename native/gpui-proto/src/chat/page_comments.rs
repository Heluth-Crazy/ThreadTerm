//! Chrome page comments (`externalPageComments.ts`): the extension's "Add to draft" puts a page comment into the
//! runtime's review drafts for this chat (`scopeProjectId` `chrome-composer`, `scopeRoot` the session id). While the
//! composer can write, this view takes each one: it reads the cropped screenshot (`attachment.read`), adds it as an
//! image and the comment as text (`formatReviewComments`, one page comment as `P1`), saves the draft, then deletes the
//! review draft with its revision. A comment already in the text (`[shot:<id>]`) is not added twice. It runs when the
//! draft has loaded and whenever a `reviewDrafts` change for a `chrome:` draft arrives.

use gpui_kit::*;
use serde_json::{Value, json};

use super::{ChatView, MAX_IMAGE_BYTES, MAX_IMAGES, decode_data_url};
use crate::store::operation_id;

/// `attachment.read` limit for a page screenshot (640 KiB).
const SHOT_LIMIT: u64 = 640 * 1024;

fn uuid_like(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12].iter().zip(&parts).all(|(len, part)| part.len() == *len && part.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()))
}

fn num(value: &Value, key: &str) -> i64 {
    value.get(key).and_then(Value::as_f64).unwrap_or(0.).round() as i64
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

fn attributes(value: &Value) -> String {
    value.get("attributes").and_then(Value::as_object).map(|map| map.iter().map(|(k, v)| format!("{k}={}", quoted(v.as_str().unwrap_or_default()))).collect::<Vec<_>>().join(" ")).unwrap_or_default()
}

fn styles(value: &Value) -> Option<String> {
    let map = value.get("computedStyles")?.as_object()?;
    (!map.is_empty()).then(|| map.iter().map(|(k, v)| format!("{k}: {}", v.as_str().unwrap_or_default())).collect::<Vec<_>>().join("; "))
}

fn source(value: &Value) -> Option<String> {
    let source = value.get("source")?;
    let file = source.get("file")?.as_str()?;
    let line = source.get("line").and_then(Value::as_i64);
    let column = source.get("column").and_then(Value::as_i64);
    Some(match (line, column) {
        (Some(line), Some(column)) => format!("{file}:{line}:{column}"),
        (Some(line), None) => format!("{file}:{line}"),
        _ => file.to_owned(),
    })
}

fn components(value: &Value) -> Vec<String> {
    value.get("components").and_then(Value::as_array).map(|c| c.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default()
}

/// `pageCommentLabel`.
fn label(target: &Value, zh: bool) -> String {
    if text(target, "type") == "element" {
        let label = text(target, "label");
        return if label.is_empty() { text(target, "tag").to_owned() } else { label.to_owned() };
    }
    let rect = &target["rect"];
    if zh { format!("区域 {}×{}", num(rect, "width"), num(rect, "height")) } else { format!("Area {}×{}", num(rect, "width"), num(rect, "height")) }
}

/// `formatReviewComments([comment], …)` for one Chrome page comment: the page context, the target as `P1`, then the
/// requested change.
pub fn format(draft: &Value, session_id: &str, zh: bool) -> String {
    let target = &draft["target"];
    let rect = &target["rect"];
    let viewport = &draft["viewport"];
    let shot = &draft["shot"];
    let (shot_id, shot_path) = (text(shot, "id"), text(shot, "path"));
    let page_title = text(draft, "title");
    let mut out = vec![format!(
        "{} — {}{}{} {}×{}:",
        if zh { "页面信息" } else { "Page context" },
        text(draft, "url"),
        if page_title.is_empty() { String::new() } else if zh { format!("（“{page_title}”）") } else { format!(" ({})", quoted(page_title)) },
        if zh { "，视口" } else { ", viewport" },
        num(viewport, "width"),
        num(viewport, "height"),
    )];
    let provenance = &draft["provenance"];
    let title = provenance.get("sessionTitle").and_then(Value::as_str);
    let source_session = match title {
        Some(title) => format!("{title} [{session_id}]"),
        None => session_id.to_owned(),
    };
    out.push(format!("{}{source_session}", if zh { "  来源会话：" } else { "  Source session: " }));
    out.push(format!("{}chrome", if zh { "  预览 ID：" } else { "  Preview ID: " }));
    let at = if zh { "位于" } else { "at" };
    if text(target, "type") == "area" {
        let elements: Vec<&str> = target.get("elements").and_then(Value::as_array).map(|e| e.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        let contains = if elements.is_empty() {
            String::new()
        } else if zh {
            format!("。包含：{}", elements.iter().map(|e| format!("“{e}”")).collect::<Vec<_>>().join("、"))
        } else {
            format!(". Contains: {}", elements.iter().map(|e| quoted(e)).collect::<Vec<_>>().join(", "))
        };
        out.push(format!("- [P1] {} {at} ({}, {}){contains}", label(target, zh), num(rect, "x"), num(rect, "y")));
        out.push(format!("  {}{shot_path} [shot:{shot_id}]", if zh { "截图：" } else { "Screenshot: " }));
    } else {
        out.push(format!("- [P1] {} ({})", label(target, zh), text(target, "selector")));
        let names = components(target);
        if let Some(source) = source(target) {
            let framework = match text(&target["source"], "framework") {
                "react" => "React",
                "vue" => "Vue",
                "svelte" => "Svelte",
                other => other,
            };
            let suffix = if names.is_empty() { String::new() } else { format!(" ({framework}: {})", names.join(" › ")) };
            out.push(format!("  {}{source}{suffix}", if zh { "来源：" } else { "Source: " }));
        } else if !names.is_empty() {
            out.push(format!("  {}{}", if zh { "组件：" } else { "Components: " }, names.join(" › ")));
        }
        let attrs = attributes(target);
        if !attrs.is_empty() {
            out.push(format!("  {}{attrs}", if zh { "属性：" } else { "Attributes: " }));
        }
        let selector = text(target, "selector").to_owned();
        let mut seen = vec![selector];
        let related = draft.get("elements").and_then(Value::as_array).cloned().unwrap_or_default();
        let mut index = 1;
        for element in related {
            let selector = text(&element, "selector").to_owned();
            if seen.contains(&selector) {
                continue;
            }
            seen.push(selector.clone());
            index += 1;
            let box_rect = &element["rect"];
            out.push(format!("  {} {index}: {} ({selector})", if zh { "关联元素" } else { "Related element" }, text(&element, "label")));
            out.push(format!("    HTML: {}", text(&element, "html")));
            out.push(format!("    {}: {}×{} {at} ({}, {})", if zh { "边框" } else { "Box" }, num(box_rect, "width"), num(box_rect, "height"), num(box_rect, "x"), num(box_rect, "y")));
            let attrs = attributes(&element);
            if !attrs.is_empty() {
                out.push(format!("    {}: {attrs}", if zh { "属性" } else { "Attributes" }));
            }
            if let Some(source) = source(&element) {
                out.push(format!("    {}: {source}", if zh { "来源" } else { "Source" }));
            }
            let names = components(&element);
            if !names.is_empty() {
                out.push(format!("    {}: {}", if zh { "组件" } else { "Components" }, names.join(" › ")));
            }
            if let Some(styles) = styles(&element) {
                out.push(format!("    {}: {styles}", if zh { "计算样式" } else { "Computed styles" }));
            }
        }
        if let Some(styles) = styles(target) {
            out.push(format!("  {}: {styles}", if zh { "计算样式" } else { "Computed styles" }));
        }
        for edit in draft.get("cssEdits").and_then(Value::as_array).into_iter().flatten() {
            out.push(format!("  CSS {}: {} → {}", text(edit, "property"), quoted(text(edit, "before")), quoted(text(edit, "after"))));
        }
        for edit in draft.get("textEdits").and_then(Value::as_array).into_iter().flatten() {
            out.push(format!("  {} {}: {} → {}", if zh { "文本编辑" } else { "Text edit" }, text(edit, "selector"), quoted(text(edit, "before")), quoted(text(edit, "after"))));
        }
        out.push(format!("  HTML: {}", text(target, "html")));
        let shot = format!("{}{shot_path} [shot:{shot_id}]", if zh { " · 截图：" } else { " · Screenshot: " });
        out.push(format!(
            "  {}{}×{} {at} ({}, {}){shot}",
            if zh { "边框：" } else { "Box: " },
            num(rect, "width"),
            num(rect, "height"),
            num(rect, "x"),
            num(rect, "y"),
        ));
    }
    let body = text(draft, "body");
    let mut lines = body.lines();
    let mut request = vec![if zh { "页面评论 / 修改要求（对应上面的编号）：" } else { "Page comments / requested changes (match the references above):" }.to_owned()];
    request.push(format!("- [P1] {}", lines.next().unwrap_or_default()));
    request.extend(lines.map(|line| format!("  {line}")));
    format!("{}\n\n{}", out.join("\n"), request.join("\n"))
}

/// The checks `unpack` makes before trusting a review draft as this chat's page comment.
pub fn valid(row: &Value, session_id: &str) -> Option<String> {
    let draft = row.get("draft")?;
    let id = draft.get("id")?.as_str()?;
    let ok = text(draft, "kind") == "page"
        && text(row, "scopeProjectId") == "chrome-composer"
        && text(row, "scopeRoot") == session_id
        && text(&draft["provenance"], "sessionId") == session_id
        && uuid_like(id)
        && text(row, "draftId") == format!("chrome:{id}")
        && text(&draft["shot"], "id") == id
        && draft["shot"].get("path").is_some_and(Value::is_string)
        && draft["shot"].get("width").is_some_and(Value::is_number)
        && draft["shot"].get("height").is_some_and(Value::is_number)
        && draft.get("body").is_some_and(Value::is_string);
    ok.then(|| id.to_owned())
}

fn comment_fits(count: usize, used: usize, url_len: usize) -> bool {
    count < MAX_IMAGES && used.saturating_add(url_len) <= MAX_IMAGE_BYTES
}

impl ChatView {
    /// The composer can take a page comment: this window controls the chat and its draft has loaded.
    fn page_comments_ready(&self, cx: &App) -> bool {
        self.live && self.draft_loaded && self.writable(cx) && self.epoch(cx).is_some()
    }

    /// A `reviewDrafts` change for a Chrome draft, or the draft loading: take what is waiting.
    pub(super) fn page_comment_event(&mut self, event: &threadterm_client::protocol::RuntimeEvent, window: &mut Window, cx: &mut Context<Self>) {
        let data = &event.data;
        if event.event == "state.changed" && text(data, "kind") == "reviewDrafts" && text(data, "draftId").starts_with("chrome:") {
            self.take_page_comments(window, cx);
        }
    }

    pub(super) fn take_page_comments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.page_comments_ready(cx) {
            return;
        }
        if self.page_comments_busy {
            self.page_comments_dirty = true;
            return;
        }
        self.page_comments_busy = true;
        self.page_comments_dirty = false;
        let store = self.store.clone();
        let session = self.session_id.clone();
        let zh = self.zh;
        cx.spawn_in(window, async move |this, cx| {
            let mut after: Option<String> = None;
            let mut failed = false;
            'pages: loop {
                let mut params = json!({"scopeProjectId": "chrome-composer", "scopeRoot": session});
                if let Some(after) = &after {
                    params["after"] = json!(after);
                }
                let list = store.read_with(cx, |store, _| store.request("reviewDrafts.list", params));
                let Ok(page) = list.await else {
                    failed = true;
                    break;
                };
                for row in page.get("drafts").and_then(Value::as_array).cloned().unwrap_or_default() {
                    let Some(id) = valid(&row, &session) else {
                        failed = true;
                        continue;
                    };
                    let read = store.read_with(cx, |store, _| store.request("attachment.read", json!({"assetId": id, "limit": SHOT_LIMIT})));
                    let shot = read.await.ok().filter(|r| {
                        text(r, "assetId") == id && text(r, "name") == "page-comment.png" && r.get("offset").and_then(Value::as_u64) == Some(0) && r.get("eof").and_then(Value::as_bool) == Some(true)
                    });
                    let Some(chunk) = shot.as_ref().and_then(|r| r.get("chunk")?.as_str().map(str::to_owned)) else {
                        failed = true;
                        continue;
                    };
                    let url = format!("data:image/png;base64,{chunk}");
                    let Some(image) = decode_data_url(&url) else {
                        failed = true;
                        continue;
                    };
                    let note = format(&row["draft"], &session, zh);
                    let applied = this.update_in(cx, |this, window, cx| {
                        if !this.page_comments_ready(cx) {
                            return None;
                        }
                        let epoch = this.epoch(cx)?;
                        let revision = this.draft_revision?;
                        let before = this.composer.read(cx).value().to_string();
                        let has_note = before.contains(&format!("[shot:{id}]"));
                        let has_image = this.attachments.iter().any(|(data, _)| data == &url);
                        let used: usize = this.attachments.iter().map(|(data, _)| data.len()).sum();
                        if !has_image && !comment_fits(this.attachments.len(), used, url.len()) {
                            this.notice = Some(
                                if zh {
                                    "页面评论的图片未添加，草稿已保留。移除图片后重试。"
                                } else {
                                    "Page comment image was not added. Its draft was kept. Remove an image to retry."
                                }
                                .into(),
                            );
                            cx.notify();
                            return Some(Err(()));
                        }
                        if !has_image {
                            this.attachments.push((url, image));
                        }
                        if !has_note {
                            let next = super::attachments::join_drafts(&before, &note);
                            this.composer.update(cx, |composer, cx| composer.set_value(next, window, cx));
                        }
                        let draft_text = super::mention_context::encode_draft(&this.composer.read(cx).value(), &this.mention_context);
                        let saved = this.draft_saved == draft_text;
                        cx.notify();
                        Some(Ok((draft_text, epoch, revision, saved)))
                    });
                    let (draft_text, epoch, revision, saved) = match applied {
                        Ok(Some(Ok(draft))) => draft,
                        Ok(Some(Err(()))) => continue,
                        _ => break 'pages,
                    };
                    if !saved {
                        let write = store.read_with(cx, |s, _| {
                            s.request(
                                "chat.draft.save",
                                json!({
                                    "sessionId": session, "text": draft_text, "expectedRevision": revision,
                                    "leaseEpoch": epoch, "operationId": operation_id()
                                }),
                            )
                        });
                        let receipt = match write.await {
                            Ok(receipt) => Some(receipt),
                            // A debounced autosave can win the revision race. Verify the saved marker
                            // before removing the original review draft in either case.
                            Err(_) => {
                                store.read_with(cx, |s, _| s.request("chat.draft.read", json!({"sessionId": session}))).await.ok()
                            }
                        };
                        let marker = format!("[shot:{id}]");
                        let Some(receipt) = receipt.filter(|r| text(r, "text").contains(&marker)) else {
                            failed = true;
                            continue;
                        };
                        if this
                            .update(cx, |this, cx| {
                                if receipt["revision"].as_i64() >= this.draft_revision {
                                    this.draft_revision = receipt["revision"].as_i64();
                                    this.draft_saved = text(&receipt, "text").to_owned();
                                }
                                this.save_draft_soon(cx);
                            })
                            .is_err()
                        {
                            break 'pages;
                        }
                    }
                    let revision = row.get("revision").cloned().unwrap_or(json!(0));
                    let delete = store.read_with(cx, |store, _| {
                        store.request("reviewDrafts.delete", json!({"draftId": row["draftId"], "expectedRevision": revision, "operationId": operation_id()}))
                    });
                    if delete.await.map(|r| text(&r, "status") == "conflict").unwrap_or(true) {
                        failed = true;
                    }
                }
                after = page.get("nextAfter").and_then(Value::as_str).map(str::to_owned);
                if after.is_none() {
                    break;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.page_comments_busy = false;
                if failed {
                    this.notice = Some(if zh { "无法载入页面评论，草稿已保留。".into() } else { "Could not load a page comment. Its draft was kept.".into() });
                    cx.notify();
                }
                if this.page_comments_dirty {
                    this.take_page_comments(window, cx);
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_IMAGE_BYTES, comment_fits, format, valid};

    #[test]
    fn a_comment_requires_room_for_its_image_before_applying_text() {
        assert!(comment_fits(3, MAX_IMAGE_BYTES - 100, 100));
        assert!(!comment_fits(4, 0, 100));
        assert!(!comment_fits(0, MAX_IMAGE_BYTES - 99, 100));
    }

    fn row() -> serde_json::Value {
        serde_json::json!({
            "draftId": "chrome:3ec983b2-7666-4657-8444-cab8edd7a64a",
            "scopeProjectId": "chrome-composer",
            "scopeRoot": "s1",
            "revision": 1,
            "draft": {
                "kind": "page", "id": "3ec983b2-7666-4657-8444-cab8edd7a64a", "body": "Make it green\nand larger",
                "url": "https://example.test/a", "title": "Example", "viewport": {"width": 1280, "height": 720},
                "target": {"type": "element", "label": "Buy", "tag": "button", "selector": "#buy", "attributes": {"class": "cta"},
                           "html": "<button id=\"buy\">Buy</button>", "rect": {"x": 10.4, "y": 20, "width": 120, "height": 60}},
                "shot": {"id": "3ec983b2-7666-4657-8444-cab8edd7a64a", "path": "attachments/x/page-comment.png", "width": 240, "height": 120},
                "provenance": {"previewId": "chrome", "sessionId": "s1", "sessionTitle": "Fix page"}
            }
        })
    }

    #[test]
    fn a_page_comment_reads_as_the_desktop_formats_it() {
        let row = row();
        assert_eq!(valid(&row, "s1").as_deref(), Some("3ec983b2-7666-4657-8444-cab8edd7a64a"));
        assert_eq!(valid(&row, "s2"), None);
        let text = format(&row["draft"], "s1", false);
        assert!(text.starts_with("Page context — https://example.test/a (\"Example\"), viewport 1280×720:\n  Source session: Fix page [s1]\n  Preview ID: chrome\n- [P1] Buy (#buy)"), "{text}");
        assert!(text.contains("  Attributes: class=\"cta\""), "{text}");
        assert!(text.contains("  Box: 120×60 at (10, 20) · Screenshot: attachments/x/page-comment.png [shot:3ec983b2-7666-4657-8444-cab8edd7a64a]"), "{text}");
        assert!(text.ends_with("Page comments / requested changes (match the references above):\n- [P1] Make it green\n  and larger"), "{text}");
    }
}
