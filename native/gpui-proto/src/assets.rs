//! Assets: the AgentTile mark layers exported from `PrototypeIcon.tsx` (`reference/export_tiles.py`), then the whole
//! Lucide catalog.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

pub struct Assets;

const TILES: &[(&str, &[u8])] = &[
    ("settings/appearance.svg", include_bytes!("../assets/settings/appearance.svg")),
    ("settings/controls.svg", include_bytes!("../assets/settings/controls.svg")),
    ("settings/terminal.svg", include_bytes!("../assets/settings/terminal.svg")),
    ("settings/browser.svg", include_bytes!("../assets/settings/browser.svg")),
    ("settings/agents.svg", include_bytes!("../assets/settings/agents.svg")),
    ("settings/tools.svg", include_bytes!("../assets/settings/tools.svg")),
    ("settings/plugins.svg", include_bytes!("../assets/settings/plugins.svg")),
    ("settings/computers.svg", include_bytes!("../assets/settings/computers.svg")),
    ("settings/mobile.svg", include_bytes!("../assets/settings/mobile.svg")),
    ("settings/data.svg", include_bytes!("../assets/settings/data.svg")),
    ("settings/usage.svg", include_bytes!("../assets/settings/usage.svg")),
    ("tiles/claude-0.svg", include_bytes!("../assets/tiles/claude-0.svg")),
    ("tiles/codex-0.svg", include_bytes!("../assets/tiles/codex-0.svg")),
    ("tiles/gemini.svg", include_bytes!("../assets/tiles/gemini.svg")),
    ("tiles/grok-0.svg", include_bytes!("../assets/tiles/grok-0.svg")),
    ("tiles/kimi-0.svg", include_bytes!("../assets/tiles/kimi-0.svg")),
    ("tiles/kimi-1.svg", include_bytes!("../assets/tiles/kimi-1.svg")),
    ("tiles/opencode-0.svg", include_bytes!("../assets/tiles/opencode-0.svg")),
    ("tiles/pi-0.svg", include_bytes!("../assets/tiles/pi-0.svg")),
    ("tiles/pi-1.svg", include_bytes!("../assets/tiles/pi-1.svg")),
    ("tiles/pi-2.svg", include_bytes!("../assets/tiles/pi-2.svg")),
    ("tiles/shell-0.svg", include_bytes!("../assets/tiles/shell-0.svg")),
];

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        // ux2-c / ux2-icons: scope the Lucide weight override to the new chat controls.
        if let Some(icon_path) = path.strip_prefix("ux2-c/") {
            return Ok(gpui_kit::assets::AllAssets.load(icon_path)?.map(|bytes| {
                Cow::Owned(String::from_utf8_lossy(&bytes)
                    .replace("stroke-width=\"2\"", "stroke-width=\"1.75\"").into_bytes())
            }));
        }
        if let Some((_, bytes)) = TILES.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        // ux2-icons: the revised controls use the lighter Lucide stroke.
        if let Some(name) = path.strip_prefix("layout-icons/").or_else(|| path.strip_prefix("sidebar-lucide/")) {
            let resource = format!("icons/{name}");
            return Ok(gpui_kit::assets::AllAssets.load(&resource)?.map(|svg| {
                Cow::Owned(String::from_utf8_lossy(&svg).replace("stroke-width=\"2\"", "stroke-width=\"1.75\"").into_bytes())
            }));
        }
        gpui_kit::assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::AllAssets.list(path)
    }
}
