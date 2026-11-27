use alacritty_terminal::term::TermMode;
use gpui_kit::{Keystroke, Modifiers};

pub(crate) fn key(stroke: &Keystroke, mode: TermMode) -> Option<String> {
    let m = stroke.modifiers;
    let k = stroke.key.as_str();
    let modifier = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.control);
    let suffix = match k {
        "up" => "A",
        "down" => "B",
        "right" => "C",
        "left" => "D",
        "home" => "H",
        "end" => "F",
        "f1" => "P",
        "f2" => "Q",
        "f3" => "R",
        "f4" => "S",
        _ => "",
    };
    if !suffix.is_empty() {
        let prefix = if modifier != 1 {
            format!("\x1b[1;{modifier}")
        } else if k.starts_with('f') || mode.contains(TermMode::APP_CURSOR) {
            "\x1bO".into()
        } else {
            "\x1b[".into()
        };
        return Some(format!("{prefix}{suffix}"));
    }
    let number = match k {
        "insert" => 2,
        "delete" => 3,
        "pageup" => 5,
        "pagedown" => 6,
        "f5" => 15,
        "f6" => 17,
        "f7" => 18,
        "f8" => 19,
        "f9" => 20,
        "f10" => 21,
        "f11" => 23,
        "f12" => 24,
        _ => 0,
    };
    if number != 0 {
        return Some(if modifier == 1 {
            format!("\x1b[{number}~")
        } else {
            format!("\x1b[{number};{modifier}~")
        });
    }
    let raw = match k {
        "enter" => "\r".into(),
        "escape" => "\x1b".into(),
        "backspace" if m.control => "\x08".into(),
        "backspace" => "\x7f".into(),
        "tab" if m.shift => "\x1b[Z".into(),
        "tab" => "\t".into(),
        "space" if m.alt && !m.control => " ".into(),
        _ if m.control => {
            let b = match k {
                "space" | "@" | "2" => 0,
                "[" | "3" => 27,
                "\\" | "4" => 28,
                "]" | "5" => 29,
                "^" | "6" => 30,
                "_" | "-" | "7" => 31,
                "?" | "8" => 127,
                _ if k.len() == 1 && k.as_bytes()[0].is_ascii_alphabetic() => {
                    k.as_bytes()[0].to_ascii_uppercase() - 64
                }
                _ => return None,
            };
            char::from(b).to_string()
        }
        _ if m.alt && k.chars().count() == 1 => stroke
            .key_char
            .clone()
            .unwrap_or_else(|| if m.shift { k.to_uppercase() } else { k.into() }),
        _ => return None,
    };
    Some(if m.alt { format!("\x1b{raw}") } else { raw })
}

pub(crate) fn paste(text: &str, mode: TermMode) -> String {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', ""))
    } else {
        text
    }
}

pub(crate) fn mouse(
    code: u8,
    col: usize,
    row: usize,
    released: bool,
    m: Modifiers,
    mode: TermMode,
) -> Option<String> {
    let mods = 4 * u8::from(m.shift) + 8 * u8::from(m.alt) + 16 * u8::from(m.control);
    if mode.contains(TermMode::SGR_MOUSE) {
        return Some(format!(
            "\x1b[<{};{};{}{}",
            code + mods,
            col + 1,
            row + 1,
            if released { 'm' } else { 'M' }
        ));
    }
    let code = if released { 3 } else { code };
    // The control RPC carries UTF-8 strings. Legacy raw mouse coordinates above ASCII
    // cannot be represented losslessly. UTF-8 mouse mode permits larger coordinates.
    let max = if mode.contains(TermMode::UTF8_MOUSE) {
        2014
    } else {
        94
    };
    if col > max || row > max {
        return None;
    }
    Some(format!(
        "\x1b[M{}{}{}",
        char::from(32 + code + mods),
        char::from_u32(33 + col as u32)?,
        char::from_u32(33 + row as u32)?
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn xterm_sequences_and_platform_text() {
        for (key_name, mode, expected) in [
            ("up", TermMode::NONE, Some("\x1b[A")),
            ("up", TermMode::APP_CURSOR, Some("\x1bOA")),
            ("ctrl-left", TermMode::APP_CURSOR, Some("\x1b[1;5D")),
            ("alt-f12", TermMode::NONE, Some("\x1b[24;3~")),
            ("ctrl-c", TermMode::NONE, Some("\x03")),
            ("alt-x", TermMode::NONE, Some("\x1bx")),
            ("ctrl-alt-x", TermMode::NONE, Some("\x1b\x18")),
            ("shift-tab", TermMode::NONE, Some("\x1b[Z")),
            ("a", TermMode::NONE, None),
        ] {
            assert_eq!(
                key(&Keystroke::parse(key_name).unwrap(), mode).as_deref(),
                expected,
                "{key_name}"
            );
        }
        assert_eq!(
            paste("a\r\nb\x1b[201~", TermMode::BRACKETED_PASTE),
            "\x1b[200~a\rb[201~\x1b[201~"
        );
        assert_eq!(
            mouse(64, 4, 6, false, Modifiers::default(), TermMode::SGR_MOUSE).unwrap(),
            "\x1b[<64;5;7M"
        );
    }
}
