//! Local folder and editor actions used by the session overview.
//!
//! This module intentionally discovers only local executable files. It never
//! uses a shell, so a worktree path stays one argument even when it contains
//! spaces or shell metacharacters.

use super::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum EditorId {
    VsCode,
    Cursor,
}

impl EditorId {
    fn label(self) -> &'static str {
        match self {
            Self::VsCode => "Visual Studio Code",
            Self::Cursor => "Cursor",
        }
    }

    fn executable_names(self) -> &'static [&'static str] {
        match self {
            Self::VsCode => &["Code.exe", "code.exe"],
            Self::Cursor => &["Cursor.exe", "cursor.exe"],
        }
    }
}

#[derive(Clone)]
struct InstalledEditor {
    id: EditorId,
    executable: PathBuf,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct EditorPreferences {
    preferred: Option<EditorId>,
}

pub(super) struct EditorLauncher {
    preferred: Option<EditorId>,
    installed: Vec<InstalledEditor>,
    pub(super) menu_open: bool,
}

impl EditorLauncher {
    pub(super) fn load(root: Option<&Path>) -> Self {
        let preferred = root
            .and_then(|root| std::fs::read(root.join("editor-preferences.json")).ok())
            .and_then(|bytes| serde_json::from_slice::<EditorPreferences>(&bytes).ok())
            .and_then(|preferences| preferences.preferred);
        Self {
            preferred,
            installed: discover_editors(),
            menu_open: false,
        }
    }

    fn selected(&self) -> Option<&InstalledEditor> {
        self.preferred
            .and_then(|preferred| self.installed.iter().find(|editor| editor.id == preferred))
            .or_else(|| self.installed.first())
    }

    fn save(&self, root: Option<&Path>) {
        let Some(root) = root else { return };
        let result = (|| -> anyhow::Result<()> {
            std::fs::create_dir_all(root)?;
            let path = root.join("editor-preferences.json");
            let mut temporary = tempfile::NamedTempFile::new_in(root)?;
            serde_json::to_writer(
                &mut temporary,
                &EditorPreferences {
                    preferred: self.preferred,
                },
            )?;
            temporary.persist(path)?;
            Ok(())
        })();
        if let Err(error) = result {
            eprintln!("editor preferences write: {error:#}");
        }
    }
}

fn discover_editors() -> Vec<InstalledEditor> {
    let mut found = Vec::new();
    for id in [EditorId::VsCode, EditorId::Cursor] {
        if let Some(executable) = editor_candidates(id)
            .into_iter()
            .find(|path| path.is_file())
        {
            found.push(InstalledEditor { id, executable });
        }
    }
    found
}

fn editor_candidates(id: EditorId) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let local = PathBuf::from(local);
        match id {
            EditorId::VsCode => directories.push(local.join("Programs/Microsoft VS Code")),
            EditorId::Cursor => directories.push(local.join("Programs/cursor")),
        }
    }
    for variable in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(program_files) = std::env::var_os(variable) {
            let root = PathBuf::from(program_files);
            directories.push(match id {
                EditorId::VsCode => root.join("Microsoft VS Code"),
                EditorId::Cursor => root.join("Cursor"),
            });
        }
    }
    let mut candidates = directories
        .iter()
        .flat_map(|directory| {
            id.executable_names()
                .iter()
                .map(|name| directory.join(name))
        })
        .collect::<Vec<_>>();
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).flat_map(|directory| {
            id.executable_names()
                .iter()
                .map(move |name| directory.join(name))
        }));
    }
    candidates
}

impl Shell {
    pub(super) fn has_local_editor(&self) -> bool {
        self.editor_launcher.selected().is_some()
    }

    pub(super) fn open_preferred_editor(&mut self, path: String, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor_launcher.selected().cloned() {
            self.launch_editor(editor, path, cx);
        }
    }

    /// Opens Explorer at the local worktree. Peer windows cannot make a local
    /// reveal claim because their path belongs to the remote machine.
    pub(super) fn reveal_local_folder(&mut self, path: String, cx: &mut Context<Self>) {
        if self.store.read(cx).is_peer() {
            self.show_issue(
                if self.zh {
                    "远程会话无法在本机打开文件夹。"
                } else {
                    "A remote session cannot open a local folder."
                }
                .into(),
                cx,
            );
            return;
        }
        let folder = PathBuf::from(path);
        if !folder.is_dir() {
            self.show_issue(
                if self.zh {
                    "工作目录在本机不可用。"
                } else {
                    "The worktree is unavailable on this machine."
                }
                .into(),
                cx,
            );
            return;
        }
        // #90: GPUI's reveal_path fails silently; this starts Explorer and says when it cannot.
        if let Err(error) = threadterm_workbench::reveal::reveal(&folder) {
            self.show_issue(
                if self.zh { format!("无法打开资源管理器：{error}") } else { format!("Explorer did not open: {error}") },
                cx,
            );
        }
    }

    fn launch_editor(&mut self, editor: InstalledEditor, path: String, cx: &mut Context<Self>) {
        if self.store.read(cx).is_peer() {
            self.show_issue(
                if self.zh {
                    "远程会话无法在本机编辑器中打开。"
                } else {
                    "A remote session cannot open in a local editor."
                }
                .into(),
                cx,
            );
            return;
        }
        if !Path::new(&path).is_dir() {
            self.show_issue(
                if self.zh {
                    "工作目录在本机不可用。"
                } else {
                    "The worktree is unavailable on this machine."
                }
                .into(),
                cx,
            );
            return;
        }
        if let Err(error) = Command::new(&editor.executable).arg(&path).spawn() {
            let prefix = if self.zh {
                format!("无法启动 {}", editor.id.label())
            } else {
                format!("Could not start {}", editor.id.label())
            };
            self.show_issue(format!("{prefix}: {error}"), cx);
        }
    }

    /// T3-style split row. Its primary target opens the saved preferred
    /// editor, while the menu button exposes installed alternatives.
    pub(super) fn overview_editor_row(&self, path: String, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let peer = self.store.read(cx).is_peer();
        let selected = self.editor_launcher.selected().cloned();
        let unavailable = if peer {
            Some(if zh {
                "远程会话无法使用本机编辑器"
            } else {
                "Remote session"
            })
        } else if selected.is_none() {
            Some(if zh {
                "此设备未找到受支持的编辑器"
            } else {
                "No supported editor was found"
            })
        } else if !Path::new(&path).is_dir() {
            Some(if zh {
                "工作目录在本机不可用"
            } else {
                "Worktree is unavailable on this machine"
            })
        } else {
            None
        };
        let label = selected.as_ref().map_or_else(
            || {
                if zh {
                    "在编辑器中打开"
                } else {
                    "Open in editor"
                }
                .to_owned()
            },
            |editor| {
                if zh {
                    format!("在 {} 中打开", editor.id.label())
                } else {
                    format!("Open in {}", editor.id.label())
                }
            },
        );
        let primary_editor = selected.clone();
        let primary_path = path.clone();
        let editor_menu_trigger = threadterm_mac::MenuTrigger::default();
        let mut row = div()
            .id("overview-editor")
            .relative()
            .h(px(threadterm_mac::BUTTON_HEIGHT))
            .w_full()
            .px(px(10.))
            .rounded(px(8.))
            .flex()
            .items_center()
            .gap(px(9.))
            .text_size(px(13.))
            .when(unavailable.is_some(), |row| row.opacity(0.64))
            .child(
                crate::icon("square-pen", 16., p.muted)
                    .relative()
                    .top(px(if zh { -1. } else { 0. })),
            )
            .child(
                threadterm_mac::style_button(
                    gpui_kit::base::Button::new("overview-editor-primary")
                        .accessibility_id("overview-editor-primary")
                        .accessibility_label(label.clone()),
                    p.into(),
                    threadterm_mac::ButtonKind::Row,
                )
                    .disabled(unavailable.is_some())
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px_0()
                    .justify_start()
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        if let Some(editor) = primary_editor.clone() {
                            shell.launch_editor(editor, primary_path.clone(), cx);
                        }
                    }))
                    .child(div().min_w_0().truncate().child(label)),
            );
        if let Some(reason) = unavailable {
            row = row.tooltip(move |window, cx| crate::tooltip(reason, window, cx));
        } else if selected.is_some() {
            row = row.child(editor_menu_trigger.track(
                div()
                    .id("overview-editor-menu")
                    .role(Role::Button)
                    .aria_label(if zh {
                        "选择编辑器"
                    } else {
                        "Choose editor"
                    })
                    .focusable()
                    .tab_stop(true)
                    .size(px(22.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |style| style.bg(p.fill_hover))
                    .active(move |style| style.bg(p.fill_selected))
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.editor_launcher.menu_open = !shell.editor_launcher.menu_open;
                        cx.notify();
                    }))
                    .child(crate::icon("ellipsis", 14., p.muted)),
            ));
        }
        if self.editor_launcher.menu_open && unavailable.is_none() {
            let outside_trigger = editor_menu_trigger.clone();
            let mut menu = threadterm_mac::menu(p.into())
                .id("overview-editor-menu-popup").role(Role::Menu)
                // Standard §6: an outside click closes it; a click on ⋯ is the trigger's own toggle.
                .on_mouse_down_out(cx.listener(move |shell, event: &MouseDownEvent, _, cx| {
                    if shell.editor_launcher.menu_open
                        && !outside_trigger.bounds().is_some_and(|bounds| bounds.contains(&event.position))
                    {
                        shell.editor_launcher.menu_open = false;
                        cx.notify();
                    }
                }))
                .absolute()
                .right(px(0.))
                .top(px(34.))
                .w(px(220.));
            for editor in self.editor_launcher.installed.iter().cloned() {
                let id = editor.id;
                let choose_path = path.clone();
                menu = menu.child(
                    threadterm_mac::menu_item(SharedString::from(format!("overview-editor-choice-{}", id.label())),
                        id.label(), p.into(), false, false)
                        .child(threadterm_mac::check(Some(id) == self.editor_launcher.selected().map(|e| e.id)))
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            shell.editor_launcher.preferred = Some(id);
                            shell.editor_launcher.menu_open = false;
                            shell
                                .editor_launcher
                                .save(shell.catalogue_preferences_root.as_deref());
                            shell.launch_editor(editor.clone(), choose_path.clone(), cx);
                            cx.notify();
                        }))
                        .child(id.label()),
                );
            }
            row = row.child(menu);
        }
        row.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::EditorId;

    #[test]
    fn editor_ids_use_the_expected_windows_executables() {
        assert!(EditorId::VsCode.executable_names().contains(&"Code.exe"));
        assert!(EditorId::Cursor.executable_names().contains(&"Cursor.exe"));
    }
}
