use alacritty_terminal::{
    event::EventListener,
    grid::Dimensions,
    term::{
        Term, TermMode,
        cell::{Cell, Flags},
        color::Colors,
    },
    vte::ansi::{Color, CursorShape, NamedColor, Rgb},
};
use gpui_kit::Hsla;
use threadterm_mac::Tokens;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum TerminalTheme {
    #[default]
    Dark,
    Light,
    Custom {
        background: u32,
        foreground: u32,
        cursor: u32,
        ansi: [u32; 16],
        selection: u32,
        selection_opacity: u8,
        chrome: TerminalChrome,
    },
}

/// Semantic colors for terminal-owned controls. ANSI colors remain isolated
/// from this chrome so a saved terminal screen cannot affect its footer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalChrome {
    pub dark: bool,
    pub footer: u32,
    pub footer_edge: u32,
    pub text: u32,
    pub muted: u32,
    pub control: u32,
    pub control_edge: u32,
    pub control_hover: u32,
}

impl From<Tokens> for TerminalChrome {
    fn from(tokens: Tokens) -> Self {
        let pack = |color: Hsla| {
            let color = color.to_rgb();
            let byte = |channel: f32| (channel * 255.).round() as u8;
            u32::from_be_bytes([0, byte(color.r), byte(color.g), byte(color.b)])
        };
        Self {
            dark: tokens.dark,
            footer: pack(tokens.raised),
            footer_edge: pack(tokens.raised.blend(tokens.border)),
            text: pack(threadterm_mac::label_ink(tokens.text, tokens.raised)),
            muted: pack(threadterm_mac::label_ink(tokens.muted, tokens.raised)),
            control: pack(tokens.control),
            control_edge: pack(tokens.control.blend(tokens.border)),
            control_hover: pack(tokens.control.blend(tokens.hover)),
        }
    }
}

const DARK: [u32; 16] = [
    0x2e3436, 0xcc0000, 0x4e9a06, 0xc4a000, 0x3465a4, 0x75507b, 0x06989a, 0xd3d7cf, 0x555753,
    0xef2929, 0x8ae234, 0xfce94f, 0x729fcf, 0xad7fa8, 0x34e2e2, 0xeeeeec,
];
const LIGHT: [u32; 16] = [
    0xf5f5f7, 0xc41a16, 0x1f8a3b, 0x9a6200, 0x007aff, 0x9b2393, 0x0b4f79, 0x6e6e73, 0xa1a1a6,
    0xff3b30, 0x34c759, 0xff9500, 0x0a84ff, 0xc41a16, 0x5d6c79, 0x1d1d1f,
];

impl TerminalTheme {
    pub(crate) fn background(self) -> u32 {
        match self {
            Self::Dark => 0x1e1e1e,
            Self::Light => 0xffffff,
            Self::Custom { background, .. } => background,
        }
    }
    pub(crate) fn foreground(self) -> u32 {
        match self {
            Self::Dark => 0xececec,
            Self::Light => 0x1d1d1f,
            Self::Custom { foreground, .. } => foreground,
        }
    }
    pub(crate) fn cursor(self) -> u32 {
        match self {
            Self::Dark => 0x0a84ff,
            Self::Light => 0x007aff,
            Self::Custom { cursor, .. } => cursor,
        }
    }
    pub(crate) fn selection(self) -> (u32, u8) {
        match self {
            Self::Dark => (self.cursor(), 35),
            Self::Light => (self.cursor(), 20),
            Self::Custom {
                selection,
                selection_opacity,
                ..
            } => (selection, selection_opacity),
        }
    }
    pub(crate) fn chrome(self) -> TerminalChrome {
        match self {
            Self::Dark => Tokens::neutral(true).into(),
            Self::Light => Tokens::neutral(false).into(),
            Self::Custom { chrome, .. } => chrome,
        }
    }
    fn indexed(self, index: usize) -> u32 {
        match index {
            0..16 => match self {
                Self::Dark => DARK[index],
                Self::Light => LIGHT[index],
                Self::Custom { ansi, .. } => ansi[index],
            },
            16..232 => {
                let n = index - 16;
                let step = |v| [0, 95, 135, 175, 215, 255][v];
                (step(n / 36) << 16) | (step(n / 6 % 6) << 8) | step(n % 6)
            }
            232..256 => (8 + 10 * (index - 232) as u32) * 0x010101,
            256 => self.foreground(),
            257 => self.background(),
            258 => self.cursor(),
            _ => self.foreground(),
        }
    }
    pub(crate) fn color(self, color: Color, overrides: &Colors) -> u32 {
        let index = match color {
            Color::Spec(rgb) => return pack(rgb),
            Color::Named(n) => n as usize,
            Color::Indexed(n) => n as usize,
        };
        self.palette_color(index, overrides)
    }
    pub(crate) fn palette_color(self, index: usize, overrides: &Colors) -> u32 {
        overrides[index]
            .map(pack)
            .unwrap_or_else(|| self.indexed(index))
    }
}

fn pack(c: Rgb) -> u32 {
    u32::from_be_bytes([0, c.r, c.g, c.b])
}

fn blend(a: u32, b: u32, percent: u32) -> u32 {
    let channel = |shift: u32| {
        (((a >> shift) & 255) * (100 - percent) + ((b >> shift) & 255) * percent) / 100
    };
    channel(16) << 16 | channel(8) << 8 | channel(0)
}

/// Match the renderer's minimum contrast for text. Terminal-drawn surfaces and hidden
/// characters keep the application's requested colors.
fn readable(fg: u32, bg: u32, minimum: f32) -> u32 {
    fn luminance(rgb: u32) -> f32 {
        static LINEAR: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
        let linear = LINEAR.get_or_init(|| {
            std::array::from_fn(|i| {
                let s = i as f32 / 255.;
                if s <= 0.04045 {
                    s / 12.92
                } else {
                    ((s + 0.055) / 1.055).powf(2.4)
                }
            })
        });
        let [_, r, g, b] = rgb.to_be_bytes();
        0.2126 * linear[r as usize] + 0.7152 * linear[g as usize] + 0.0722 * linear[b as usize]
    }
    let back = luminance(bg);
    let contrast = |color| {
        let l = luminance(color);
        (back.max(l) + 0.05) / (back.min(l) + 0.05)
    };
    if contrast(fg) >= minimum {
        return fg;
    }
    let preferred = if luminance(fg) < back { 0 } else { 0xffffff };
    let target = if contrast(preferred) >= minimum {
        preferred
    } else {
        0xffffff ^ preferred
    };
    let (mut low, mut high) = (0, 100);
    while low + 1 < high {
        let mid = (low + high) / 2;
        if contrast(blend(fg, target, mid)) >= minimum {
            high = mid
        } else {
            low = mid
        }
    }
    blend(fg, target, high)
}

#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub(crate) struct Style {
    pub fg: u32,
    pub bg: u32,
    pub flags: Flags,
    pub selected: bool,
    preserve_ink: bool,
}

#[derive(Debug)]
pub(crate) struct Run {
    pub byte_end: usize,
    pub columns: std::ops::Range<usize>,
    pub style: Style,
}

#[derive(Default, Debug)]
pub(crate) struct Row {
    pub text: String,
    pub runs: Vec<Run>,
    /// UTF-8 start index and terminal column for every printable cell.
    pub cells: Vec<(usize, usize)>,
}

impl Row {
    fn push(
        &mut self,
        cell: &Cell,
        col: usize,
        selected: bool,
        theme: TerminalTheme,
        colors: &Colors,
    ) {
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            return;
        }
        let start = self.text.len();
        self.cells.push((start, col));
        self.text.push(cell.c);
        if let Some(marks) = cell.zerowidth() {
            self.text.extend(marks);
        }
        let mut fg = cell.fg;
        if cell.flags.contains(Flags::BOLD) {
            fg = match fg {
                Color::Named(n) if (n as usize) < 8 => Color::Named(n.to_bright()),
                Color::Indexed(n @ 0..=7) => Color::Indexed(n + 8),
                other => other,
            }
        }
        let mut fg = theme.color(fg, colors);
        let mut bg = theme.color(cell.bg, colors);
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg)
        }
        if cell.flags.contains(Flags::DIM) {
            fg = blend(fg, bg, 50)
        }
        if cell.flags.contains(Flags::HIDDEN) {
            fg = bg
        }
        let flags = cell.flags
            & (Flags::BOLD | Flags::DIM | Flags::ITALIC | Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
        let style = Style {
            fg,
            bg,
            flags,
            selected,
            preserve_ink: cell.flags.contains(Flags::HIDDEN)
                || matches!(cell.c,'\u{2500}'..='\u{259f}'|'\u{e0a0}'..='\u{e0d7}'),
        };
        let end = col + 1 + usize::from(cell.flags.contains(Flags::WIDE_CHAR));
        if let Some(run) = self.runs.last_mut().filter(|r| r.style == style) {
            run.byte_end = self.text.len();
            run.columns.end = end;
        } else {
            self.runs.push(Run {
                byte_end: self.text.len(),
                columns: col..end,
                style,
            })
        }
    }
}

pub(crate) struct Screen {
    pub rows: Vec<Row>,
    pub offset: i32,
    pub mode: TermMode,
    pub caret: (usize, i32, CursorShape),
    pub cursor_color: u32,
    pub background: u32,
    pub cursor: u64,
    pub notice: Option<String>,
    pub ready: bool,
    pub completion_hint: bool,
    pub dev_offer: Option<String>,
}

impl Screen {
    pub fn capture<T: EventListener>(
        term: &Term<T>,
        theme: TerminalTheme,
        cursor: u64,
        notice: Option<String>,
        ready: bool,
    ) -> Self {
        let content = term.renderable_content();
        let offset = content.display_offset as i32;
        let mut rows: Vec<_> = (0..term.screen_lines()).map(|_| Row::default()).collect();
        for cell in content.display_iter {
            let selected = content.selection.is_some_and(|s| {
                let mut right = cell.point;
                right.column.0 += 1;
                s.contains(cell.point)
                    || (cell.flags.contains(Flags::WIDE_CHAR) && s.contains(right))
            });
            rows[(cell.point.line.0 + offset) as usize].push(
                &cell,
                cell.point.column.0,
                selected,
                theme,
                content.colors,
            );
        }
        for run in rows.iter_mut().flat_map(|row| &mut row.runs) {
            let style = &mut run.style;
            if !style.preserve_ink {
                let ratio = if style.flags.contains(Flags::DIM) {
                    2.25
                } else {
                    4.5
                };
                style.fg = readable(style.fg, style.bg, ratio);
            }
        }
        Self {
            rows,
            offset,
            mode: content.mode,
            caret: (
                content.cursor.point.column.0,
                content.cursor.point.line.0 + offset,
                content.cursor.shape,
            ),
            cursor_color: theme.color(Color::Named(NamedColor::Cursor), content.colors),
            background: theme.color(Color::Named(NamedColor::Background), content.colors),
            cursor,
            notice,
            ready,
            completion_hint: false,
            dev_offer: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::{
        event::VoidListener,
        term::{Config, test::TermSize},
        vte::ansi::Processor,
    };

    #[test]
    fn scrollback_selection_and_modes_survive_split_packets() {
        use alacritty_terminal::{
            grid::Scroll,
            index::{Column, Line, Point, Side},
            selection::{Selection, SelectionType},
        };
        let mut term = Term::new(Config::default(), &TermSize::new(20, 3), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, &b"row\r\n".repeat(10_020));
        assert_eq!(term.history_size(), 10_000);
        term.scroll_display(Scroll::Top);
        let top = Screen::capture(&term, TerminalTheme::Light, 0, None, true);
        assert_eq!(top.rows.len(), 3);
        assert_eq!(top.offset, 10_000);
        assert_eq!(top.rows[0].text.trim_end(), "row");
        let p = Point::new(Line(-top.offset), Column(0));
        let mut sel = Selection::new(SelectionType::Simple, p, Side::Left);
        sel.update(Point::new(p.line, Column(2)), Side::Right);
        term.selection = Some(sel);
        assert_eq!(term.selection_to_string().as_deref(), Some("row"));
        let selected = Screen::capture(&term, TerminalTheme::Light, 0, None, true);
        assert!(selected.rows[0].runs[0].style.selected);
        assert_eq!(selected.rows[0].runs[0].columns, 0..3);
        term.scroll_display(Scroll::Bottom);
        for b in b"\x1b[?1h\x1b[?1006h\x1b[?1002h\x1b[?2004h\x1b[6 q" {
            parser.advance(&mut term, &[*b]);
        }
        let active = Screen::capture(&term, TerminalTheme::Dark, 0, None, true);
        assert!(active.mode.contains(
            TermMode::APP_CURSOR
                | TermMode::BRACKETED_PASTE
                | TermMode::MOUSE_DRAG
                | TermMode::SGR_MOUSE
        ));
        assert_eq!(active.caret.2, CursorShape::Beam);
    }
    #[test]
    fn indexed_truecolor_attributes_and_wide_cells_form_byte_runs() {
        let mut t = Term::new(Config::default(), &TermSize::new(30, 2), VoidListener);
        Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new().advance(
            &mut t,
            "\x1b[1;3;4;38;5;196;48;2;1;2;3m汉🙂a\u{301}\x1b[0;7mX".as_bytes(),
        );
        let s = Screen::capture(&t, TerminalTheme::Dark, 0, None, true);
        let row = &s.rows[0];
        assert!(row.text.starts_with("汉🙂a\u{301}X"));
        assert_eq!(&row.cells[..4], &[(0, 0), (3, 2), (7, 4), (10, 5)]);
        assert_eq!(row.runs[0].columns, 0..5);
        assert_eq!(
            (row.runs[0].style.fg, row.runs[0].style.bg),
            (0xff0000, 0x010203)
        );
        assert!(
            row.runs[0]
                .style
                .flags
                .contains(Flags::BOLD | Flags::ITALIC | Flags::UNDERLINE)
        );
        assert_eq!(row.runs[1].style.fg, TerminalTheme::Dark.background());
        assert_eq!(TerminalTheme::Light.indexed(244), 0x808080);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut t, b"\x1b[2J\x1b[H\x1b[0;30mA\x1b[2mB\x1b[0;8mC");
        let light = Screen::capture(&t, TerminalTheme::Light, 0, None, true);
        let ink = &light.rows[0].runs;
        assert_ne!(ink[0].style.fg, LIGHT[0]); // ANSI black remains legible on the light surface.
        assert_ne!(ink[1].style.fg, ink[0].style.fg);
        assert_eq!(ink[2].style.fg, ink[2].style.bg);
    }

    #[test]
    fn custom_theme_keeps_selection_and_footer_roles_independent() {
        let chrome = Tokens::neutral(true).into();
        let selection = u32::from_be_bytes([0, 180, 203, 255]);
        let theme = TerminalTheme::Custom {
            background: 0,
            foreground: TerminalTheme::Light.foreground(),
            cursor: TerminalTheme::Light.cursor(),
            ansi: [0; 16],
            selection,
            selection_opacity: 25,
            chrome,
        };
        assert_eq!(theme.selection(), (selection, 25));
        assert_eq!(theme.chrome(), chrome);
    }

    #[test]
    fn archived_cmd_replay_keeps_its_recorded_grid() {
        fn replay(cols: usize, rows: usize) -> Vec<String> {
            let mut term = Term::new(Config::default(), &TermSize::new(cols, rows), VoidListener);
            let mut parser: Processor = Processor::new();
            parser.advance(
                &mut term,
                concat!(
                    "Microsoft Windows [Version 10.0.19045.6332]\r\n",
                    "(c) Microsoft Corporation. All rights reserved.\r\n\r\n",
                    "D:\\project\\ThreadTerm\\ThreadTerm-v3>echo GPUI-TERMINAL-OKecho MERGED-TERMINAL-OK\r\n",
                    "GPUI-TERMINAL-OKecho MERGED-TERMINAL-OK\r\n\r\n",
                    "D:\\project\\ThreadTerm\\ThreadTerm-v3>"
                )
                .as_bytes(),
            );
            Screen::capture(&term, TerminalTheme::Light, 0, None, true)
                .rows
                .into_iter()
                .map(|row| row.text.trim_end().to_owned())
                .collect()
        }

        let recorded = replay(152, 44);
        assert!(
            recorded
                .iter()
                .any(|line| line.starts_with("Microsoft Windows"))
        );
        assert!(
            recorded
                .iter()
                .any(|line| line.contains("echo GPUI-TERMINAL-OKecho MERGED-TERMINAL-OK"))
        );

        // A short viewport both wraps the command and evicts the banner, which is
        // exactly what happened when saved sessions replayed at the canvas-fit grid.
        let viewport_fit = replay(40, 4);
        assert!(
            !viewport_fit
                .iter()
                .any(|line| line.starts_with("Microsoft Windows"))
        );
    }
}
