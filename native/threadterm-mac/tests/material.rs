use gpui_kit::{Hsla, black, px, rgb, white};
use threadterm_mac::{Elevation, Tokens};

#[test]
fn stock_inspectors_and_status_labels_use_readable_ink() {
    for (dark, rgb_value) in [(false, 0xf6f6f8), (true, 0x232325)] {
        let background = threadterm_mac::inspector(dark);
        assert_eq!(background, Hsla::from(rgb(rgb_value)));
        let tokens = Tokens::neutral(dark);
        assert_eq!(threadterm_mac::label_ink(tokens.text, background), tokens.text);
        let ink = threadterm_mac::label_ink(tokens.faint, background);
        let luminance = |color: Hsla| {
            let rgb = color.to_rgb();
            let linear = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
            0.2126 * linear(rgb.r) + 0.7152 * linear(rgb.g) + 0.0722 * linear(rgb.b)
        };
        let (a, b) = (luminance(ink), luminance(background));
        assert!((a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5);
    }
}

#[test]
fn destructive_control_keeps_white_label_contrast_across_presets() {
    for danger in [rgb(0xd70015), rgb(0xff453a), rgb(0xffcfcf)] {
        let t = Tokens {
            danger: danger.into(),
            ..Tokens::neutral(false)
        };
        let fill = t.danger_fill().to_rgb();
        let linear = |c: f32| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let luminance = 0.2126 * linear(fill.r) + 0.7152 * linear(fill.g) + 0.0722 * linear(fill.b);
        assert!(1.05 / (luminance + 0.05) >= 4.5);
        assert!(fill.r > fill.b && fill.r > fill.g);
        assert_eq!(fill.a, 1.);
    }
}

#[test]
fn light_and_dark_material_tables_match_the_desktop_tokens() {
    for (dark, expected_menu, edge, sheet_alpha, window_alpha) in [
        (false, 0xf4f4f6, black().opacity(0.07), 0.45, 0.45),
        (true, 0x28282a, white().opacity(0.06), 0.7, 0.75),
    ] {
        let t = Tokens::neutral(dark);
        let menu: Hsla = rgb(expected_menu).into();
        assert_eq!(t.menu_fill(), menu);
        assert_eq!(Elevation::Popover.edge(t), edge);
        assert_eq!(t.focus_color().a, 0.45);
        for (level, offset, blur, spread, alpha) in [
            (Elevation::Window, 30., 90., -10., window_alpha),
            (Elevation::Sheet, 24., 70., -10., sheet_alpha),
            (Elevation::Popover, 12., 34., -6., 0.28),
            (Elevation::Palette, 24., 70., -10., 0.4),
            (Elevation::Card, 8., 24., 0., if dark { 0.32 } else { 0.08 }),
            (Elevation::Tooltip, 12., 34., -6., 0.28),
        ] {
            let shadow = level.shadow(t);
            assert_eq!(
                (shadow.offset.y, shadow.blur_radius, shadow.spread_radius),
                (px(offset), px(blur), px(spread))
            );
            assert_eq!(shadow.color.a, alpha);
        }
        let preset = Tokens {
            raised: rgb(0x786654).opacity(0.7).into(),
            ..t
        };
        assert_eq!(preset.menu_fill().a, 1.);
        assert_ne!(preset.menu_fill(), t.menu_fill());
    }
}
