use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};

pub const SAVE_HOTKEY_ID: i32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcut {
    pub modifiers: HOT_KEY_MODIFIERS,
    pub vk: u32,
}

pub fn parse(text: &str) -> Result<Shortcut> {
    let mut modifiers = HOT_KEY_MODIFIERS(0);
    let mut key = None;
    for part in text.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match modifier(part) {
            Some(m) => modifiers |= m,
            None if key.is_none() => key = Some(virtual_key(part).with_context(|| format!("unknown key {part:?}"))?),
            None => bail!("shortcut {text:?} has more than one key"),
        }
    }
    let vk = key.with_context(|| format!("shortcut {text:?} has no key"))?;
    if modifiers.0 == 0 && !is_function_key(vk) {
        bail!("shortcut {text:?} needs Ctrl, Alt, Shift or Win unless it is a function key");
    }
    Ok(Shortcut { modifiers, vk })
}

pub fn register(hwnd: HWND, shortcut: Shortcut) -> Result<()> {
    unsafe { RegisterHotKey(Some(hwnd), SAVE_HOTKEY_ID, shortcut.modifiers | MOD_NOREPEAT, shortcut.vk) }
        .context("the shortcut is already used by another program")
}

pub fn unregister(hwnd: HWND) {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), SAVE_HOTKEY_ID);
    }
}

fn modifier(name: &str) -> Option<HOT_KEY_MODIFIERS> {
    match name.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some(MOD_CONTROL),
        "alt" => Some(MOD_ALT),
        "shift" => Some(MOD_SHIFT),
        "win" | "super" | "meta" => Some(MOD_WIN),
        _ => None,
    }
}

fn is_function_key(vk: u32) -> bool {
    (0x70..=0x87).contains(&vk)
}

fn virtual_key(name: &str) -> Option<u32> {
    let lower = name.to_ascii_lowercase();
    if let Some(n) = lower.strip_prefix('f').and_then(|d| d.parse::<u32>().ok()) {
        return (1..=24).contains(&n).then_some(0x6F + n);
    }
    if let Some(n) = lower.strip_prefix("numpad").and_then(|d| d.parse::<u32>().ok()) {
        return (n <= 9).then_some(0x60 + n);
    }
    if lower.len() == 1 {
        let c = lower.as_bytes()[0];
        return match c {
            b'a'..=b'z' => Some(u32::from(c.to_ascii_uppercase())),
            b'0'..=b'9' => Some(u32::from(c)),
            _ => None,
        };
    }
    named_key(&lower)
}

fn named_key(lower: &str) -> Option<u32> {
    let vk = match lower {
        "space" => 0x20,
        "pageup" | "pgup" => 0x21,
        "pagedown" | "pgdn" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "printscreen" | "prtsc" => 0x2C,
        "insert" | "ins" => 0x2D,
        "delete" | "del" => 0x2E,
        "pause" => 0x13,
        "scrolllock" => 0x91,
        "tab" => 0x09,
        "enter" | "return" => 0x0D,
        "backspace" => 0x08,
        _ => return None,
    };
    Some(vk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_shortcut() {
        let s = parse("Ctrl+Shift+F9").expect("parse");
        assert_eq!(s.modifiers, MOD_CONTROL | MOD_SHIFT);
        assert_eq!(s.vk, 0x78);
    }

    #[test]
    fn names_are_case_insensitive_and_spaced() {
        let s = parse(" alt + win + s ").expect("parse");
        assert_eq!(s.modifiers, MOD_ALT | MOD_WIN);
        assert_eq!(s.vk, u32::from(b'S'));
    }

    #[test]
    fn function_key_alone_is_allowed() {
        assert_eq!(parse("F10").expect("parse").vk, 0x79);
        assert_eq!(parse("F24").expect("parse").vk, 0x87);
    }

    #[test]
    fn plain_letter_needs_modifier() {
        assert!(parse("K").is_err());
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse("Ctrl+Shift").is_err());
        assert!(parse("Ctrl+A+B").is_err());
        assert!(parse("Ctrl+F25").is_err());
        assert!(parse("Ctrl+Banana").is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn named_and_numpad_keys() {
        assert_eq!(parse("Ctrl+Numpad5").expect("parse").vk, 0x65);
        assert_eq!(parse("Ctrl+Alt+Home").expect("parse").vk, 0x24);
        assert_eq!(parse("Shift+7").expect("parse").vk, u32::from(b'7'));
    }
}
