use anyhow::{Context as _, Result, ensure};
use futures::{StreamExt, channel::mpsc, executor::block_on};
use gpui_kit::{
    component::{Theme, ThemeMode},
    *,
};
use serde_json::json;
use threadterm_client::{Client, Endpoint, Incoming, protocol::Snapshot};
use threadterm_workbench::{Language, Scope, Workbench, WorkbenchTheme};

/// workbench-demo PROJECT_ID [--worktree PATH] [--zh] [--light]
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let project_id = args
        .first()
        .context("usage: workbench-demo PROJECT_ID [--worktree PATH] [--zh] [--light]")?
        .clone();
    for name in ["THREADTERM_V3_PIPE", "THREADTERM_V3_DATA"] {
        ensure!(
            std::env::var(name).is_ok_and(|v| !v.is_empty()),
            "Set {name} explicitly for the demo"
        )
    }
    let endpoint = Endpoint::from_env()?;
    let (send, mut events) = mpsc::unbounded();
    let client = Client::connect(&endpoint, "workbench-demo", send)?;
    let snapshot: Snapshot = block_on(client.call("runtime.snapshot", json!({})))?;
    let project = snapshot
        .projects
        .iter()
        .find(|p| p.id == project_id)
        .context("Unknown project ID")?;
    let path = args
        .windows(2)
        .find(|v| v[0] == "--worktree")
        .map(|v| v[1].clone());
    // Main-worktree sessions may carry the runtime's verbatim Windows root even
    // when the demo was opened with just the project ID.
    let path_key = |path: &str| {
        let windows = path.replace('/', "\\").to_lowercase();
        let normal = windows.strip_prefix(r"\\?\").unwrap_or(&windows);
        normal
            .strip_prefix(r"unc\")
            .map(|unc| format!(r"\\{unc}"))
            .unwrap_or_else(|| normal.to_owned())
            .trim_end_matches('\\')
            .to_owned()
    };
    let root = path_key(path.as_deref().unwrap_or(&project.path));
    let members: Vec<_> = snapshot
        .sessions
        .into_iter()
        .filter(|s| {
            s.project_id.as_ref() == Some(&project_id)
                && path_key(s.worktree_path.as_deref().unwrap_or(&project.path)) == root
        })
        .map(|s| s.id)
        .collect();
    let lang = if args.iter().any(|v| v == "--zh") {
        Language::Chinese
    } else {
        Language::English
    };
    let light = args.iter().any(|v| v == "--light");
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            Theme::change(
                if light {
                    ThemeMode::Light
                } else {
                    ThemeMode::Dark
                },
                None,
                cx,
            );
            let mut palette = WorkbenchTheme::default();
            if light {
                palette.background = rgb(0xf5f5f7).into();
                palette.panel = rgb(0xffffff).into();
                palette.text = rgb(0x1c1c1e).into();
                palette.muted = rgb(0x65656b).into();
                palette.faint = rgb(0x747479).into();
                palette.hover = rgba(0x0000000b).into();
                palette.border = rgba(0x0000001a).into();
                palette.success = rgb(0x1a7f37).into();
                palette.warning = rgb(0x9a6700).into();
                palette.danger = rgb(0xcf222e).into();
            }
            let theme = Theme::global_mut(cx);
            theme.font_family = palette.ui_font.clone();
            theme.mono_font_family = palette.mono_font.clone();
            theme.font_size = px(13.);
            theme.colors.background = palette.panel;
            theme.colors.foreground = palette.text;
            theme.colors.border = palette.border;
            theme.colors.input = palette.border;
            theme.colors.primary = palette.accent;
            theme.colors.primary_foreground = rgb(0xffffff).into();
            theme.colors.ring = palette.accent;
            Theme::sync_base(cx);
            let opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(480.), px(580.)),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some("ThreadTerm Workbench".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let (_, panel) = gpui_kit::open_window(opts, cx, move |w, cx| {
                cx.new(|cx| {
                    Workbench::new(
                        client,
                        Scope {
                            project_id,
                            worktree_path: path,
                        },
                        lang,
                        palette,
                        w,
                        cx,
                    )
                })
            })
            .expect("open workbench");
            panel.update(cx, |p, cx| {
                p.set_sessions(members.clone(), members.first().cloned(), cx)
            });
            cx.spawn(async move |cx| {
                while let Some(event) = events.next().await {
                    match event {
                        Incoming::Event(e) => {
                            panel.update(cx, |p, cx| p.on_runtime_event(&e, cx));
                        }
                        Incoming::Closed(why) => {
                            eprintln!("{why}");
                            break;
                        }
                    }
                }
            })
            .detach();
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
        });
    Ok(())
}
