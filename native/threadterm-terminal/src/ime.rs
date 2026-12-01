use super::*;
use std::ops::Range;

#[derive(Default)]
pub(crate) struct Composition {
    pub text: String,
    selection: Range<usize>,
}

impl Composition {
    fn len(&self) -> usize {
        self.text.encode_utf16().count()
    }
    /// Map a platform UTF-16 offset to a scalar boundary, rounding down within a surrogate pair.
    fn byte(&self, offset: usize) -> usize {
        let mut units = 0;
        for (i, ch) in self.text.char_indices() {
            units += ch.len_utf16();
            if units > offset {
                return i;
            }
        }
        self.text.len()
    }
    fn replace(&mut self, range: Option<Range<usize>>, new: &str, selection: Option<Range<usize>>) {
        let range = range.unwrap_or(0..self.len());
        let start = self.byte(range.start);
        let from = self.text[..start].encode_utf16().count();
        self.text
            .replace_range(start..self.byte(range.end.max(range.start)), new);
        let end = new.encode_utf16().count();
        let selected = selection.unwrap_or(end..end);
        self.selection = from + selected.start.min(end)..from + selected.end.min(end);
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let c = &self.composition;
        let start = c.byte(range.start);
        let end = c.byte(range.end.max(range.start));
        *actual =
            Some(c.text[..start].encode_utf16().count()..c.text[..end].encode_utf16().count());
        Some(c.text[start..end].into())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.composition.selection.clone(),
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.composition.text.is_empty()).then(|| 0..self.composition.len())
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composition = Default::default();
        cx.notify()
    }
    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composition.replace(range, text, None);
        let committed = std::mem::take(&mut self.composition).text;
        self.input(committed);
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composition.replace(range, text, selection);
        w.notify_text_input_changed(&self.focus);
        cx.notify()
    }
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        w: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let mut bounds = self.caret_bounds();
        let c = &self.composition;
        if !c.text.is_empty() {
            let line = w.text_system().shape_line(
                c.text.clone().into(),
                self.metrics.font_size,
                &[paint::text_run(
                    c.text.len(),
                    self.theme.foreground(),
                    &self.metrics.font,
                )],
                None,
            );
            let x = line.x_for_index(c.byte(range.start));
            bounds.origin.x += x;
            bounds.size.width = (line.x_for_index(c.byte(range.end)) - x).max(px(1.));
        }
        Some(bounds)
    }
    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        w: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let c = &self.composition;
        let shaped = w.text_system().shape_line(
            c.text.clone().into(),
            self.metrics.font_size,
            &[paint::text_run(
                c.text.len(),
                self.theme.foreground(),
                &self.metrics.font,
            )],
            None,
        );
        let byte = shaped.closest_index_for_x(p.x - self.caret_bounds().origin.x);
        Some(c.text[..byte].encode_utf16().count())
    }
    fn paste(&mut self, item: ClipboardItem, _: &mut Window, _: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.input(keys::paste(&text, self.mode()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Composition;
    #[test]
    fn composing_utf16_ranges_across_a_surrogate_pair() {
        let mut c = Composition::default();
        c.replace(None, "你🙂", Some(1..3));
        assert_eq!(c.selection, 1..3);
        c.replace(Some(1..3), "好", None);
        assert_eq!(c.text, "你好");
        assert_eq!(c.selection, 2..2);
    }
}
