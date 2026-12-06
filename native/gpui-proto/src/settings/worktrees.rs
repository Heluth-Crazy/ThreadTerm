use super::*;
const PARENT: &str = "worktree-parent";
const PREFIX: &str = "worktree-prefix";
const START: &str = "worktree-start";

/// The path is interpreted by the Git host, which can use different separators from this window.
pub(crate) fn absolute_worktree_path(path: &str) -> bool {
    if path.chars().any(char::is_control) {
        return false;
    }
    let bytes = path.as_bytes();
    if path.starts_with('\\') || path.starts_with("//") {
        return (path.starts_with("\\\\") || path.starts_with("//"))
            && path
                .split(['\\', '/'])
                .filter(|component| !component.is_empty())
                .take(2)
                .count()
                == 2;
    }
    path.starts_with('/')
        || matches!(bytes, [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
}

pub(crate) fn worktree_path_parent(path: &str) -> Option<&str> {
    if !absolute_worktree_path(path) {
        return None;
    }
    let windows = !path.starts_with('/') || path.starts_with("//");
    let separator = |c: char| c == '/' || (windows && c == '\\');
    let path = path.trim_end_matches(separator);
    let index = path.rfind(separator)?;
    let parent = &path[..index];
    if parent.is_empty() || parent.ends_with(':') {
        return Some(&path[..=index]);
    }
    absolute_worktree_path(parent).then_some(parent)
}

pub(crate) fn suggested_worktree_path(
    project: &str,
    parent: Option<&str>,
    branch: &str,
) -> Option<String> {
    let parent = parent.or_else(|| worktree_path_parent(project))?;
    let windows = !parent.starts_with('/') || parent.starts_with("//");
    let separator = if windows && parent.contains('\\') {
        '\\'
    } else {
        '/'
    };
    let project_name = project
        .trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("");
    let slug = |value: &str| {
        value
            .chars()
            .take(56)
            .map(|c| {
                if c.is_alphanumeric() || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect::<String>()
            .trim_matches('-')
            .to_owned()
    };
    let project_name = slug(project_name);
    let branch = slug(branch);
    Some(format!(
        "{}{separator}{}-{}",
        parent.trim_end_matches(['\\', '/']),
        if project_name.is_empty() {
            "project"
        } else {
            &project_name
        },
        if branch.is_empty() {
            "worktree"
        } else {
            &branch
        },
    ))
}

pub(crate) fn remote_start_ref(value: &str) -> Option<String> {
    let name = value.strip_prefix("refs/remotes/").unwrap_or(value);
    let (remote, branch) = name.split_once('/')?;
    (!remote.is_empty()
        && !branch.is_empty()
        && branch != "HEAD"
        && !name.starts_with('-')
        && !name.starts_with("refs/")
        && !name.chars().any(|c| c.is_whitespace() || c.is_control()))
    .then(|| format!("refs/remotes/{name}"))
}

impl Dialog {
    pub(super) fn worktree_preferences(
        &mut self,
        zh: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.p;
        let store = self.store.read(cx);
        let saved = store
            .settings
            .worktree_preferences
            .clone()
            .unwrap_or_default();
        let host = self.setting_computer_name(cx);
        let host_help = if zh {
            format!("在「{host}」上新建工作树时使用。")
        } else {
            format!("Applies when creating a worktree on {host}.")
        };
        let mut group = mac::group(p.into()).child(mac::group_row().child(hint(host_help, p)));
        for (id, label, help, initial, placeholder) in [
            (
                PARENT,
                tr(zh, "默认父文件夹", "Default parent folder"),
                tr(
                    zh,
                    "留空时，首次创建会建议项目旁边的文件夹。",
                    "Leave blank to suggest a folder next to the project on first use.",
                ),
                saved.parent_folder.as_deref().unwrap_or(""),
                tr(zh, "完整文件夹路径", "Absolute folder path"),
            ),
            (
                PREFIX,
                tr(zh, "分支名前缀", "Branch name prefix"),
                tr(
                    zh,
                    "预填到新分支名称中。",
                    "Prefills the name of a new branch.",
                ),
                saved.branch_prefix.as_deref().unwrap_or(""),
                "feature/",
            ),
            (
                START,
                tr(zh, "默认起点", "Default start point"),
                tr(
                    zh,
                    "留空使用当前起点，也可指定远端跟踪分支。",
                    "Leave blank to use the current starting point, or enter a remote-tracking branch.",
                ),
                saved
                    .start_point
                    .as_deref()
                    .unwrap_or("")
                    .trim_start_matches("refs/remotes/"),
                "origin/main",
            ),
        ] {
            let field = self.fields.entry(id.to_owned()).or_insert_with(|| {
                cx.new(|cx| {
                    let mut field = InputState::new(w, cx).placeholder(placeholder);
                    field.set_value(initial.to_owned(), w, cx);
                    field
                })
            });
            let input = mac::inline_control(Input::new(field)).accessibility_id(id).aria_label(label);
            group = group.child(mac::inset_separator(p.into())).child(
                self.indexed_card(
                    id,
                    mac::group_row()
                        .child(labels(label, help, p))
                        .child(div().w(px(176.)).flex_shrink_0().child(input)),
                ),
            );
        }
        let save_focus = self.popup_trigger_focus("worktree-save", cx);
        let save_anchor = self.scroll_anchor("worktree-save");
        column().child(group).child(
            row().justify_end().child(
                button("worktree-save", tr(zh, "保存", "Save"), p)
                    .track_focus(&save_focus)
                    .anchor_scroll(Some(save_anchor))
                    .when(self.saving, |button| button.opacity(0.5).tab_stop(false))
                    .when(!self.saving, |button| {
                        button.on_click(
                            cx.listener(move |s, _, _, cx| s.save_worktree_preferences(zh, cx)),
                        )
                    }),
            ),
        )
    }

    fn save_worktree_preferences(&mut self, zh: bool, cx: &mut Context<Self>) {
        let value = |id| {
            let value = self.value(id, cx);
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_owned())
        };
        let parent_folder = value(PARENT);
        if parent_folder
            .as_ref()
            .is_some_and(|path| !absolute_worktree_path(path))
        {
            self.issue = Some(
                tr(
                    zh,
                    "请输入完整的父文件夹路径。",
                    "Enter an absolute parent folder path.",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let start = value(START);
        let start_point = start.as_deref().and_then(remote_start_ref);
        if start.is_some() && start_point.is_none() {
            self.issue = Some(
                tr(
                    zh,
                    "请输入远端跟踪分支，例如 origin/main。",
                    "Enter a remote-tracking branch such as origin/main.",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let old = self.store.read(cx).settings.worktree_preferences.as_ref();
        let patch: serde_json::Map<String, Value> = [
            (
                "parentFolder",
                parent_folder,
                old.is_some_and(|old| old.parent_folder.is_some()),
            ),
            (
                "branchPrefix",
                value(PREFIX),
                old.is_some_and(|old| old.branch_prefix.is_some()),
            ),
            (
                "startPoint",
                start_point,
                old.is_some_and(|old| old.start_point.is_some()),
            ),
        ]
        .into_iter()
        .filter(|(_, value, was_set)| value.is_some() || *was_set)
        .map(|(key, value, _)| (key.to_owned(), json!(value)))
        .collect();
        self.patch_then_or(
            json!({"worktreePreferences": patch}),
            move |s, _| {
                s.status = Some(tr(zh, "已保存工作树偏好。", "Worktree preferences saved.").into());
            },
            move |s, error| {
                if unsupported_settings_patch(&error) {
                    for id in [PARENT, PREFIX, START] {
                        s.fields.remove(id);
                    }
                    s.issue = Some(
                        tr(
                            zh,
                            "运行时不支持工作树偏好，请更新 ThreadTerm。",
                            "A newer runtime is needed to save worktree preferences.",
                        )
                        .into(),
                    );
                } else {
                    s.issue = Some(raw_issue(error));
                }
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{
        absolute_worktree_path, remote_start_ref, suggested_worktree_path, worktree_path_parent,
    };

    #[test]
    fn worktree_paths_use_the_git_hosts_path_syntax() {
        assert_eq!(worktree_path_parent(r"D:\repo"), Some(r"D:\"));
        assert_eq!(worktree_path_parent("/repo"), Some("/"));
        assert_eq!(worktree_path_parent(r"\\pc\share"), None);
        assert_eq!(
            worktree_path_parent(r"\\pc\share\repo"),
            Some(r"\\pc\share")
        );
        assert!(!absolute_worktree_path(r"D:repo"));
        assert!(!absolute_worktree_path(r"\repo"));
        assert!(!absolute_worktree_path("repo"));
    }

    #[test]
    fn first_use_suggests_a_sibling_and_saved_parent_overrides_it() {
        assert_eq!(
            suggested_worktree_path(r"D:\src\repo", None, ""),
            Some(r"D:\src\repo-worktree".into())
        );
        assert_eq!(
            suggested_worktree_path(r"D:\src\repo", Some(r"E:\trees"), "feature/a"),
            Some(r"E:\trees\repo-feature-a".into()),
        );
        assert_eq!(
            suggested_worktree_path("/repo", Some("/"), "fix/a"),
            Some("/repo-fix-a".into())
        );
    }

    #[test]
    fn remote_bases_use_full_refs() {
        assert_eq!(
            remote_start_ref("origin/main").as_deref(),
            Some("refs/remotes/origin/main")
        );
        assert_eq!(
            remote_start_ref("refs/remotes/upstream/release/2").as_deref(),
            Some("refs/remotes/upstream/release/2")
        );
        for invalid in [
            "",
            "main",
            "origin/HEAD",
            "refs/heads/main",
            "origin/invalid branch",
        ] {
            assert!(remote_start_ref(invalid).is_none(), "{invalid}");
        }
    }
}
