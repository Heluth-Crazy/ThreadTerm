//! Assets: the AgentTile marks exported from `PrototypeIcon.tsx`, then the whole Lucide catalog.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

pub struct Assets;

const TILES: &[(&str, &[u8])] = &[
    ("tiles/claude.svg", include_bytes!("../assets/tiles/claude.svg")),
    ("tiles/codex.svg", include_bytes!("../assets/tiles/codex.svg")),
    ("tiles/kimi.svg", include_bytes!("../assets/tiles/kimi.svg")),
    ("tiles/pi.svg", include_bytes!("../assets/tiles/pi.svg")),
    ("tiles/shell.svg", include_bytes!("../assets/tiles/shell.svg")),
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
