//! Logical typography for surfaces whose sizes are independent of interface zoom.

use gpui_kit::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Typography {
    pub ui_family: SharedString,
    pub ui_zoom: f32,
    pub chat_px: f32,
    pub composer_family: SharedString,
    pub composer_px: f32,
    pub code_family: SharedString,
    pub code_px: f32,
    pub terminal_family: SharedString,
    pub terminal_px: f32,
}

impl Global for Typography {}

impl Default for Typography {
    fn default() -> Self {
        Self {
            ui_family: "Segoe UI".into(),
            ui_zoom: 1.0,
            chat_px: 14.0,
            composer_family: "Segoe UI".into(),
            composer_px: 14.0,
            code_family: "Cascadia Mono".into(),
            code_px: 12.0,
            terminal_family: "Cascadia Code".into(),
            terminal_px: 13.0,
        }
    }
}

impl Typography {
    pub fn current(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    pub fn font(family: SharedString) -> Font {
        Font {
            fallbacks: Some(FontFallbacks::from_fonts(vec!["Microsoft YaHei UI".into()])),
            ..font(family)
        }
    }

    fn domain_size(&self, size: f32) -> Pixels {
        // Windows applies UI zoom to the whole frame. Cancel only the user
        // component so these sizes still follow the monitor's physical DPI.
        px(size / self.ui_zoom)
    }

    pub fn chat_size(&self) -> Pixels {
        self.domain_size(self.chat_px)
    }

    pub fn composer_font(&self) -> Font {
        Self::font(self.composer_family.clone())
    }

    pub fn composer_size(&self) -> Pixels {
        self.domain_size(self.composer_px)
    }

    pub fn code_font(&self) -> Font {
        Self::font(self.code_family.clone())
    }

    pub fn code_size(&self) -> Pixels {
        self.domain_size(self.code_px)
    }

    pub fn terminal_font(&self) -> Font {
        Self::font(self.terminal_family.clone())
    }

    pub fn terminal_size(&self) -> Pixels {
        self.domain_size(self.terminal_px)
    }
}

#[cfg(test)]
mod tests {
    use super::Typography;

    #[test]
    fn domain_sizes_follow_monitor_dpi_once() {
        let monitor_scale = 1.25;
        for ui_size in [11., 13., 16., 20.] {
            let typography = Typography {
                ui_zoom: ui_size / 13.,
                chat_px: 20.,
                composer_px: 18.,
                code_px: 16.,
                terminal_px: 10.,
                ..Default::default()
            };
            for (logical, independent) in [
                (typography.chat_size(), 20.),
                (typography.composer_size(), 18.),
                (typography.code_size(), 16.),
                (typography.terminal_size(), 10.),
            ] {
                let painted = f32::from(logical) * monitor_scale * typography.ui_zoom;
                assert!((painted - independent * monitor_scale).abs() < 0.001);
            }
        }
    }
}
