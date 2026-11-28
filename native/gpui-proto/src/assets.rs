//! Assets: the AgentTile mark layers exported from `PrototypeIcon.tsx` (`reference/export_tiles.py`), then the whole
//! Lucide catalog.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

pub struct Assets;

const TILES: &[(&str, &[u8])] = &[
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
        if let Some((_, bytes)) = TILES.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        gpui_kit::assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::AllAssets.list(path)
    }
}
