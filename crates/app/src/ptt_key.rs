pub const DEFAULT_KEY: &str = "N";

const NAMED: [(u32, &str); 36] = [
    (0x04, "Mouse3"),
    (0x05, "Mouse4"),
    (0x06, "Mouse5"),
    (0x08, "Backspace"),
    (0x09, "Tab"),
    (0x0D, "Enter"),
    (0x10, "Shift"),
    (0x11, "Ctrl"),
    (0x12, "Alt"),
    (0x13, "Pause"),
    (0x14, "CapsLock"),
    (0x20, "Space"),
    (0x21, "PageUp"),
    (0x22, "PageDown"),
    (0x23, "End"),
    (0x24, "Home"),
    (0x25, "Left"),
    (0x26, "Up"),
    (0x27, "Right"),
    (0x28, "Down"),
    (0x2D, "Insert"),
    (0x2E, "Delete"),
    (0x6A, "NumpadMultiply"),
    (0x6B, "NumpadAdd"),
    (0x6D, "NumpadSubtract"),
    (0x6E, "NumpadDecimal"),
    (0x6F, "NumpadDivide"),
    (0x91, "ScrollLock"),
    (0xBA, "Semicolon"),
    (0xBB, "Equals"),
    (0xBC, "Comma"),
    (0xBD, "Minus"),
    (0xBE, "Period"),
    (0xBF, "Slash"),
    (0xC0, "Backtick"),
    (0xDE, "Quote"),
];

pub fn name(vk: u32) -> Option<String> {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).map(String::from),
        0x60..=0x69 => Some(format!("Numpad{}", vk - 0x60)),
        0x70..=0x87 => Some(format!("F{}", vk - 0x6F)),
        _ => NAMED.iter().find(|(code, _)| *code == vk).map(|(_, n)| (*n).to_string()),
    }
}

pub fn code(name: &str) -> Option<u32> {
    let name = name.trim();
    if let Some((code, _)) = NAMED.iter().find(|(_, n)| n.eq_ignore_ascii_case(name)) {
        return Some(*code);
    }
    let upper = name.to_ascii_uppercase();
    let mut chars = upper.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && c.is_ascii_alphanumeric()
    {
        return Some(u32::from(c));
    }
    if let Some(n) = upper.strip_prefix("NUMPAD").and_then(|d| d.parse::<u32>().ok()).filter(|n| *n <= 9) {
        return Some(0x60 + n);
    }
    upper.strip_prefix('F').and_then(|d| d.parse::<u32>().ok()).filter(|n| (1..=24).contains(n)).map(|n| 0x6F + n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_named_key_round_trips() {
        for vk in 0..=0xFF {
            if let Some(n) = name(vk) {
                assert_eq!(code(&n), Some(vk), "{n}");
            }
        }
    }

    #[test]
    fn parsing_is_case_insensitive_and_rejects_unknown_keys() {
        assert_eq!(code("n"), Some(0x4E));
        assert_eq!(code("mouse4"), Some(0x05));
        assert_eq!(code("f13"), Some(0x7C));
        assert_eq!(code("Mouse1"), None);
        assert_eq!(code("F25"), None);
        assert_eq!(code(""), None);
        assert_eq!(code(DEFAULT_KEY), Some(0x4E));
    }

    #[test]
    fn mouse_side_buttons_have_names() {
        assert_eq!(name(0x05).as_deref(), Some("Mouse4"));
        assert_eq!(name(0x06).as_deref(), Some("Mouse5"));
        assert_eq!(name(0x01), None);
    }
}
