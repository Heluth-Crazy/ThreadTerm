use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use threadterm_client::protocol::group::*;

pub fn tr<'a>(zh: bool, en: &'a str, cn: &'a str) -> &'a str {
    if zh { cn } else { en }
}

pub fn state_label(state: &str, zh: bool) -> &str {
    match state {
        "idle" => tr(zh, "Idle", "空闲"),
        "queued" => tr(zh, "Queued", "已排队"),
        "working" => tr(zh, "Working", "进行中"),
        "needs_user" => tr(zh, "Needs you", "需要你处理"),
        "failed" => tr(zh, "Failed", "失败"),
        "replied" => tr(zh, "Replied", "已回复"),
        "stopped" => tr(zh, "Stopped", "已停止"),
        state => state,
    }
}

pub fn issue_text(code: &str, zh: bool) -> &str {
    let detail = code
        .split_once(": ")
        .filter(|(prefix, _)| prefix.starts_with("group."))
        .map_or(code, |(_, rest)| rest);
    match detail.split_once(": ").map_or(detail, |(prefix, _)| prefix) {
        "group_delivery_not_retryable" => tr(
            zh,
            "This delivery cannot be resent in its current state.",
            "此投递当前无法重新发送。",
        ),
        "group_delivery_not_queued" => tr(zh, "This delivery is no longer queued.", "此投递已不在队列中。"),
        "group_delivery_not_found" => tr(zh, "This delivery is no longer available.", "此投递已不可用。"),
        "revision_conflict" => tr(
            zh,
            "The group changed. Refresh it and try again.",
            "群聊已更新，请刷新后重试。",
        ),
        "group_archived" => tr(zh, "This group is archived.", "此群聊已归档。"),
        "group_not_found" => tr(zh, "This group is no longer available.", "此群聊已不可用。"),
        "group_member_not_found" => tr(zh, "This member is no longer in the group.", "此成员已不在群聊中。"),
        "group_member_busy" => tr(
            zh,
            "Wait for this member to finish before changing it.",
            "请等待此成员完成后再修改。",
        ),
        "group_message_not_found" => tr(zh, "This message is no longer available.", "此消息已不可用。"),
        "group_full" => tr(zh, "A group can have up to six members.", "群聊最多可有六名成员。"),
        "group_folder_mismatch" => tr(zh, "Choose the same folder as the group.", "请选择与群聊相同的目录。"),
        "invalid_group_file" => tr(zh, "Choose a file inside the group folder.", "请选择群聊目录中的文件。"),
        "invalid_group_url" => tr(zh, "Choose an HTTP(S) URL.", "请选择 HTTP(S) 网址。"),
        "invalid_group_handle" => tr(
            zh,
            "Use a unique handle with letters, numbers or hyphens.",
            "请使用由字母、数字或连字符组成的唯一昵称。",
        ),
        "invalid_group_members" => tr(zh, "Choose one to six available agents.", "请选择一至六个可用智能体。"),
        "invalid_group_recipients" => tr(zh, "Choose at least one group member.", "请至少选择一名群聊成员。"),
        "invalid_group_reference" => tr(zh, "Load or remove the unavailable reference.", "请加载或移除不可用的引用。"),
        "too_many_group_references" => tr(zh, "Include up to eight references.", "最多可附加八条引用。"),
        "invalid_group_message" => tr(zh, "Enter a message within the length limit.", "请输入长度限制内的消息。"),
        "invalid_group_title" => tr(
            zh,
            "Enter a group name within the length limit.",
            "请输入长度限制内的群聊名称。",
        ),
        "invalid_group_mode" => tr(zh, "Choose an available permission mode.", "请选择可用的权限模式。"),
        "invalid_group_model" => tr(zh, "Choose an available model.", "请选择可用的模型。"),
        "invalid_group_source" => tr(zh, "Choose an available Chat session.", "请选择可用的聊天会话。"),
        "invalid_group_cursor" => tr(zh, "Reload the group history and try again.", "请重新加载群聊历史后重试。"),
        "provider_unavailable" => tr(
            zh,
            "This agent is unavailable. Check its installation and configuration.",
            "此智能体不可用，请检查其安装和配置。",
        ),
        "provider_not_found" => tr(
            zh,
            "Install or configure this agent before continuing.",
            "请先安装或配置此智能体。",
        ),
        "provider_failed" => tr(
            zh,
            "The agent could not complete this request. Open its Chat for details.",
            "智能体未能完成此请求，请打开其聊天查看详情。",
        ),
        "chat_busy" => tr(
            zh,
            "This Chat is busy. Try again when it finishes.",
            "此聊天正在忙碌，请在完成后重试。",
        ),
        "connection_closed" => tr(
            zh,
            "The connection closed. Reconnect and try again.",
            "连接已关闭，请重新连接后重试。",
        ),
        _ => code,
    }
}

pub fn system_message(body: &str, zh: bool) -> String {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body)
        && v["kind"] == "read_only_files_changed"
        && let Some(paths) = v["paths"]
            .as_array()
            .and_then(|p| p.iter().map(|s| s.as_str()).collect::<Option<Vec<_>>>())
    {
        let paths = paths.join(", ");
        if zh {
            format!("只读成员处理期间文件已更改：{paths}。并发文件夹更改不会归因于该成员；其“已更改”输出仅来自自身工具事件。")
        } else {
            format!(
                "Files changed during a read-only member's turn: {paths}. Concurrent folder changes are not attributed to this member; its Changed outputs come only from its own tool events."
            )
        }
    } else {
        body.to_owned()
    }
}

pub fn file_in_folder(cwd: &str, raw: &str) -> Option<String> {
    fn normalized(s: &str) -> String {
        let path = s.trim().replace('\\', "/");
        if let Some(unc) = path.strip_prefix("//?/UNC/") {
            format!("//{unc}")
        } else {
            path.strip_prefix("//?/").unwrap_or(&path).into()
        }
    }
    let path = normalized(raw);
    let root = normalized(cwd);
    let root = root.trim_end_matches('/');
    let relative = if path.get(..root.len()).is_some_and(|s| s.eq_ignore_ascii_case(root)) {
        path[root.len()..].strip_prefix('/').unwrap_or(&path)
    } else {
        &path
    };
    relative_file(relative).then(|| relative.to_owned())
}

pub fn relative_file(path: &str) -> bool {
    !path.is_empty()
        && !path.contains([':', '\0'])
        && !path.starts_with(['/', '\\'])
        && !path.split(['/', '\\']).any(|s| s == "..")
}

// Incoming pages can overlap, and a stale page may arrive after a mutation.
pub fn reconcile(old: &mut Option<Group>, mut page: Group, older: bool) {
    if let Some(previous) = old.take() {
        let stale = previous.revision > page.revision;
        let (before, more) = if older {
            (page.before.clone(), page.has_more)
        } else {
            (previous.before.clone(), previous.has_more)
        };
        // group.read pages follow the runtime's sequence, including when timestamps tie.
        let mut previous = previous;
        let old_rows = std::mem::take(&mut previous.messages);
        let new_rows = std::mem::take(&mut page.messages);
        let (first, second) = if older { (new_rows, old_rows) } else { (old_rows, new_rows) };
        let prefer_second = if older { stale } else { !stale };
        let mut messages = first;
        let mut by_id: HashMap<String, usize> = messages.iter().enumerate().map(|(i, m)| (m.id.clone(), i)).collect();
        for message in second {
            if let Some(i) = by_id.get(&message.id) {
                if prefer_second {
                    messages[*i] = message;
                }
            } else {
                by_id.insert(message.id.clone(), messages.len());
                messages.push(message);
            }
        }
        let mut newest = if stale { previous } else { page };
        newest.messages = messages;
        newest.before = before;
        newest.has_more = more;
        page = newest;
    }
    *old = Some(page);
}

#[derive(Default, Debug)]
pub struct Mentions {
    pub to: Vec<String>,
    pub references: Vec<String>,
    pub unknown: Vec<String>,
    pub leading: Vec<String>,
}

fn push_unique(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|s| s == value) {
        list.push(value.to_owned());
    }
}

pub fn mentions(text: &str, handles: &[&str], previous: &[String]) -> Mentions {
    static HANDLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i-u)@([a-z0-9-]{1,24})\b").unwrap());
    let mut result = Mentions::default();
    let mut end = Some(0);
    for matched in HANDLE.find_iter(text) {
        let handle = matched.as_str()[1..].to_ascii_lowercase();
        let known = handles.contains(&handle.as_str());
        let leading = end.is_some_and(|i| text[i..matched.start()].trim().is_empty());
        if leading && handle == "all" {
            result.to = vec![handle];
        } else if leading && known && !result.to.iter().any(|s| s == "all") {
            push_unique(&mut result.to, &handle);
        } else {
            end = None;
            if known {
                push_unique(&mut result.references, &handle);
            } else if handle != "all" {
                push_unique(&mut result.unknown, &handle);
            }
            continue;
        }
        end = Some(matched.end());
    }
    result.leading.clone_from(&result.to);
    if result.to.is_empty() {
        result.to = if previous.is_empty() {
            vec!["all".into()]
        } else {
            previous.to_vec()
        };
    }
    result
}

pub fn valid_handles(handles: &[String]) -> bool {
    let mut seen = HashSet::new();
    handles.iter().all(|h| {
        h.is_empty()
            || (h.len() <= 24
                && h != "all"
                && h.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                && seen.insert(h))
    })
}

pub fn prerequisite_text(check: &ProviderCheck, zh: bool) -> String {
    if let Some(fix) = &check.fix {
        if !zh {
            return fix.text.clone();
        }
        let name = &check.provider;
        return match fix.kind.as_str() {
            "install" => format!("安装 {name} 命令行工具，确认它在 PATH 中，然后刷新检测。"),
            "sign_in" => format!("在“设置 → 提供者”中登录 {name}，然后刷新检测。"),
            "update" => format!("更新 {name} 以支持聊天，然后刷新检测。"),
            "enable_plugin" => format!("在“设置 → 插件”中启用 {name}，然后刷新检测。"),
            _ => format!("在“设置 → 提供者”中配置 {name} 的聊天支持，然后刷新检测。"),
        };
    }
    check.reason.clone().unwrap_or_else(|| tr(zh, "Unavailable", "不可用").into())
}

pub fn ordered_groups<'a>(groups: &'a [GroupSummary], project: &str) -> Vec<&'a GroupSummary> {
    let mut result: Vec<_> = groups.iter().filter(|g| g.project_id.as_deref() == Some(project)).collect();
    result.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    result
}

pub fn catalog_label(group: &GroupSummary, sessions: &[threadterm_client::protocol::Session], zh: bool) -> String {
    let mut working = 0;
    let mut failed = 0;
    for m in &group.members {
        let session = sessions.iter().find(|s| s.id == m.session_id);
        let activity = session.and_then(|s| s.activity.as_ref()).map(|a| a.state.as_str());
        let state = match activity {
            Some("awaiting_approval") => "needs_user",
            Some("awaiting_input") if session.is_some_and(|s| s.status == "waiting") => "needs_user",
            Some("awaiting_input") if m.state == "needs_user" => "idle",
            Some("running" | "awaiting_parent") => "working",
            _ => m.state.as_str(),
        };
        match state {
            "needs_user" => return state_label(state, zh).into(),
            "working" | "queued" => working += 1,
            "failed" => failed += 1,
            _ => {}
        }
    }
    if working > 0 {
        format!("{working} {}", tr(zh, "working", "个进行中"))
    } else if failed > 0 {
        format!("{failed} {}", tr(zh, "failed", "个失败"))
    } else {
        state_label("idle", zh).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, json};

    #[test]
    fn dropped_files_stay_in_the_shared_folder() {
        assert_eq!(
            file_in_folder(r"\\?\D:\Work", r"d:\work\Units\Report.md").as_deref(),
            Some("Units/Report.md")
        );
        assert!(file_in_folder(r"D:\Work", r"D:\Working\file").is_none());
        assert!(file_in_folder("D:/Work", "../private").is_none());
    }

    #[test]
    fn mentions_keep_routing_separate_from_context() {
        let m = mentions(" @A @b review @b with @unknown @b", &["a", "b"], &[]);
        assert_eq!(m.to, ["a", "b"]);
        assert_eq!(m.references, ["b"]);
        assert_eq!(m.unknown, ["unknown"]);
        assert_eq!(mentions("请问 @a", &["a"], &["b".into()]).to, ["b"]);
        assert_eq!(mentions("@a @All hi", &["a"], &[]).to, ["all"]);
        assert_eq!(mentions("hello", &[], &[]).to, ["all"]);
    }

    fn page(rev: u64, ids: &[&str]) -> Group {
        from_value(json!({"id":"g","title":"group","cwd":"x","revision":rev,"updatedAt":"t","members":[],"before":"cursor","hasMore":true,"messages":ids.iter().map(|id| json!({"id":id,"createdAt":id,"author":"user","body":rev.to_string()})).collect::<Vec<_>>() })).unwrap()
    }

    #[test]
    fn stale_history_cannot_roll_back_a_delivery_or_metadata() {
        let mut room = Some(page(4, &["02", "03"]));
        let mut older = page(2, &["01", "02"]);
        older.before = None;
        older.has_more = false;
        reconcile(&mut room, older, true);
        let g = room.unwrap();
        assert_eq!(
            g.messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["01", "02", "03"]
        );
        assert_eq!(g.messages[1].body, "4");
        assert_eq!(g.revision, 4);
        assert!(!g.has_more);
    }

    #[test]
    fn overlapping_pages_preserve_sequence_even_when_timestamps_tie() {
        let mut current = page(1, &["c", "d"]);
        let mut history = page(1, &["a", "b", "c"]);
        let mut latest = page(2, &["d", "e"]);
        for row in current
            .messages
            .iter_mut()
            .chain(&mut history.messages)
            .chain(&mut latest.messages)
        {
            row.created_at = "2026-11-27T12:00:00Z".into();
        }
        let mut room = Some(current);
        reconcile(&mut room, history, true);
        reconcile(&mut room, latest, false);
        let rows = room.unwrap().messages;
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["a", "b", "c", "d", "e"]
        );
        assert_eq!(rows[3].body, "2");
    }

    #[test]
    fn unavailable_provider_explains_remediation_in_both_languages() {
        let p = from_value(
            json!({"provider":"codex","usable":false,"readOnly":"enforced","fix":{"kind":"sign_in","text":"Sign in to Codex."}}),
        )
        .unwrap();
        assert_eq!(prerequisite_text(&p, false), "Sign in to Codex.");
        assert!(prerequisite_text(&p, true).contains("登录 codex"));
        assert!(!valid_handles(&["a".into(), "a".into()]));
        assert!(!valid_handles(&["all".into()]));
    }

    #[test]
    fn catalog_orders_groups_by_last_mutation() {
        let mut a = page(1, &[]).summary;
        a.project_id = Some("p".into());
        a.updated_at = "01".into();
        let mut b = a.clone();
        b.id = "b".into();
        b.updated_at = "02".into();
        let groups = [a, b];
        assert_eq!(ordered_groups(&groups, "p")[0].id, "b");
    }
}
