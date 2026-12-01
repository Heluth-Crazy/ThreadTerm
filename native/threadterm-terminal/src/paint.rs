use super::*;
use alacritty_terminal::{term::cell::Flags, vte::ansi::CursorShape};

pub(crate) fn text_run(len: usize, color: u32, font: &Font) -> TextRun {
    TextRun {
        len,
        // `Typography` names the CJK fallback so DirectWrite does not choose one
        // based on a per-user locale that may differ between machines.
        font: font.clone(),
        color: rgb(color).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

impl TerminalView {
    pub(crate) fn caret_bounds(&self) -> Bounds<Pixels> {
        let (x, y, _) = self
            .screen
            .as_ref()
            .map_or((0, 0, CursorShape::Block), |s| s.caret);
        let columns = self
            .screen
            .as_ref()
            .and_then(|s| s.rows.get(y as usize))
            .and_then(|row| {
                let next = row.cells.partition_point(|(_, col)| *col <= x);
                row.cells
                    .get(next)
                    .map(|(_, col)| *col)
                    .or_else(|| row.runs.last().map(|run| run.columns.end))
            })
            .map_or(1, |end| end.saturating_sub(x).clamp(1, 2));
        Bounds::new(
            self.bounds.origin
                + point(
                    self.metrics.cell_width * x as f32,
                    self.metrics.cell_height * y as f32,
                ),
            size(
                self.metrics.cell_width * columns as f32,
                self.metrics.cell_height,
            ),
        )
    }
    pub(crate) fn paint(&self, w: &mut Window, cx: &mut App) {
        let Some(s) = &self.screen else { return };
        let focused = self.focus.is_focused(w) && w.is_window_active();
        let h = self.metrics.cell_height;
        let color = rgb(s.cursor_color);
        let caret = self.caret_bounds();
        let shape = if self.ended {
            CursorShape::Hidden
        } else if s.caret.2 != CursorShape::Hidden && !focused {
            CursorShape::HollowBlock
        } else {
            s.caret.2
        };
        w.paint_quad(fill(self.bounds, rgb(s.background)));
        for (line, row) in s.rows.iter().enumerate() {
            let origin = self.bounds.origin + point(px(0.), h * line as f32);
            let mut runs = Vec::with_capacity(row.runs.len());
            let mut start = 0;
            for r in &row.runs {
                let mut run = text_run(r.byte_end - start, r.style.fg, &self.metrics.font);
                if r.style.flags.contains(Flags::BOLD) {
                    run.font.weight = FontWeight::BOLD
                }
                if r.style.flags.contains(Flags::ITALIC) {
                    run.font.style = FontStyle::Italic
                }
                let pos = origin + point(self.metrics.cell_width * r.columns.start as f32, px(0.));
                let width = self.metrics.cell_width * r.columns.len() as f32;
                let area = Bounds::new(pos, size(width, h));
                if r.style.bg != s.background {
                    w.paint_quad(fill(area, rgb(r.style.bg)))
                }
                if r.style.selected {
                    let (selection, opacity) = self.theme.selection();
                    w.paint_quad(fill(area, rgb(selection).opacity(opacity as f32 / 100.)))
                }
                for (enabled, y) in [
                    (r.style.flags.intersects(Flags::ALL_UNDERLINES), h - px(2.)),
                    (r.style.flags.contains(Flags::STRIKEOUT), h * 0.55),
                ] {
                    if enabled {
                        w.paint_quad(fill(
                            Bounds::new(pos + point(px(0.), y), size(width, px(1.))),
                            run.color,
                        ))
                    }
                }
                runs.push(run);
                start = r.byte_end;
            }
            let cursor_row = line as i32 == s.caret.1;
            if cursor_row && shape == CursorShape::Block {
                w.paint_quad(fill(caret, color))
            }
            if row.text.trim().is_empty() {
                continue;
            }
            let shaped = w.text_system().shape_line(
                row.text.clone().into(),
                self.metrics.font_size,
                &runs,
                None,
            );
            // Font fallback advances differ from terminal wcwidth. Anchor each shaped cluster to
            // the emulator column while preserving relative offsets of marks within the cluster.
            for run in &shaped.runs {
                let mut previous = None;
                let mut cluster_x = px(0.);
                for g in &run.glyphs {
                    if row.text.as_bytes().get(g.index) == Some(&b' ') {
                        continue;
                    }
                    let i = row
                        .cells
                        .partition_point(|(byte, _)| *byte <= g.index)
                        .saturating_sub(1);
                    let (byte, col) = row.cells[i];
                    if previous != Some(byte) {
                        cluster_x = g.position.x;
                        previous = Some(byte)
                    }
                    let style =
                        &row.runs[row.runs.partition_point(|r| r.byte_end <= g.index)].style;
                    let pos = origin
                        + point(
                            self.metrics.cell_width * col as f32 + (g.position.x - cluster_x),
                            self.metrics.baseline + g.position.y,
                        );
                    if g.is_emoji {
                        let _ = w.paint_emoji(pos, run.font_id, g.id, self.metrics.font_size);
                    } else {
                        let fg = if cursor_row && col == s.caret.0 && shape == CursorShape::Block {
                            0xffffff
                        } else {
                            style.fg
                        };
                        let _ = w.paint_glyph(
                            pos,
                            run.font_id,
                            g.id,
                            self.metrics.font_size,
                            rgb(fg).into(),
                        );
                    }
                }
            }
        }
        if s.caret.1 >= 0 && (s.caret.1 as usize) < s.rows.len() {
            match shape {
                CursorShape::HollowBlock => w.paint_quad(outline(caret, color, BorderStyle::Solid)),
                CursorShape::Beam => {
                    w.paint_quad(fill(Bounds::new(caret.origin, size(px(2.), h)), color))
                }
                CursorShape::Underline => w.paint_quad(fill(
                    Bounds::new(
                        caret.origin + point(px(0.), h - px(2.)),
                        size(self.metrics.cell_width, px(2.)),
                    ),
                    color,
                )),
                _ => {}
            }
            if !self.composition.text.is_empty() {
                let text = &self.composition.text;
                let shaped = w.text_system().shape_line(
                    text.clone().into(),
                    self.metrics.font_size,
                    &[text_run(
                        text.len(),
                        self.theme.foreground(),
                        &self.metrics.font,
                    )],
                    None,
                );
                w.paint_quad(fill(
                    Bounds::new(caret.origin, size(shaped.width(), h)),
                    rgb(s.background),
                ));
                let shaped_baseline = (h - shaped.ascent - shaped.descent) / 2. + shaped.ascent;
                let composition_origin =
                    caret.origin + point(px(0.), self.metrics.baseline - shaped_baseline);
                let _ = shaped.paint(composition_origin, h, TextAlign::Left, None, w, cx);
                w.paint_quad(fill(
                    Bounds::new(
                        caret.origin + point(px(0.), h - px(1.)),
                        size(shaped.width(), px(1.)),
                    ),
                    color,
                ));
            }
        }
    }
}
