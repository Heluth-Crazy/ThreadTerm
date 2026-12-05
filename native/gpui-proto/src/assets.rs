//! Assets: the AgentTile mark layers exported from `PrototypeIcon.tsx` (`reference/export_tiles.py`), then the whole
//! Lucide catalog.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

pub struct Assets;

const TILES: &[(&str, &[u8])] = &[
    ("settings/appearance.svg", include_bytes!("../assets/settings/appearance.svg")),
    ("settings/controls.svg", include_bytes!("../assets/settings/controls.svg")),
    ("settings/bell.svg", include_bytes!("../assets/settings/bell.svg")),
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
    ("tiles/agy-0.svg", include_bytes!("../assets/tiles/agy-0.svg")),
    ("tiles/codebuddy-0.svg", include_bytes!("../assets/tiles/codebuddy-0.svg")),
    ("tiles/copilot-0.svg", include_bytes!("../assets/tiles/copilot-0.svg")),
    ("tiles/codex-0.svg", include_bytes!("../assets/tiles/codex-0.svg")),
    ("tiles/dsh-0.svg", include_bytes!("../assets/tiles/dsh-0.svg")),
    ("tiles/gemini.svg", include_bytes!("../assets/tiles/gemini.svg")),
    ("tiles/grok-0.svg", include_bytes!("../assets/tiles/grok-0.svg")),
    ("tiles/kimi-0.svg", include_bytes!("../assets/tiles/kimi-0.svg")),
    ("tiles/kimi-1.svg", include_bytes!("../assets/tiles/kimi-1.svg")),
    ("tiles/mcode-0.svg", include_bytes!("../assets/tiles/mcode-0.svg")),
    ("tiles/opencode-0.svg", include_bytes!("../assets/tiles/opencode-0.svg")),
    ("tiles/pi-0.svg", include_bytes!("../assets/tiles/pi-0.svg")),
    ("tiles/pi-1.svg", include_bytes!("../assets/tiles/pi-1.svg")),
    ("tiles/pi-2.svg", include_bytes!("../assets/tiles/pi-2.svg")),
    ("tiles/shell-0.svg", include_bytes!("../assets/tiles/shell-0.svg")),
    ("tiles/workbuddy-0.svg", include_bytes!("../assets/tiles/workbuddy-0.svg")),
    ("tiles/zcode-0.svg", include_bytes!("../assets/tiles/zcode-0.svg")),
];

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = TILES.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        let asset = gpui_kit::assets::AllAssets.load(path)?;
        // Lucide's upstream catalogue uses a 2px default. The workbench's
        // compact controls use the approved 1.75px optical stroke instead.
        Ok(asset.map(|bytes| {
            if path.starts_with("icons/")
                && bytes
                    .windows(b"stroke-width=\"2\"".len())
                    .any(|window| window == b"stroke-width=\"2\"")
            {
                Cow::Owned(
                    String::from_utf8_lossy(&bytes)
                        .replace("stroke-width=\"2\"", "stroke-width=\"1.75\"")
                        .into_bytes(),
                )
            } else {
                bytes
            }
        }))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::AllAssets.list(path)
    }
}
