//! Text for a Wayland desktop, typed on the keys that its keyboard layout has for it.

use super::{desktop, locked};
use rustdesk_screen::client;
use std::{collections::HashMap, ffi::CString, io, ptr::null_mut, sync::Mutex};
use unicode_normalization::UnicodeNormalization as _;
use xkbcommon_dl::{
    xkb_context_flags, xkb_key_direction, xkb_keymap_compile_flags, xkb_keymap_format, xkbcommon_option,
};

/// xkb counts the keys from here.
const FIRST_XKB_CODE: u32 = 8;
const LAST_XKB_CODE: u32 = 255;
const SHIFT: u32 = 42;
const ALT_GR: u32 = 100;
const ENTER: u32 = 28;
const TAB: u32 = 15;
const BACKSPACE: u32 = 14;
const SPACE: u32 = 57;
/// Fewest keys first.
const HOLD: [&[u32]; 4] = [&[], &[SHIFT], &[ALT_GR], &[SHIFT, ALT_GR]];
/// The key symbols of accents that wait for a letter, and the marks of Unicode for them.
const ACCENTS: [(u32, char); 16] = [
    (0xfe50, '\u{300}'),
    (0xfe51, '\u{301}'),
    (0xfe52, '\u{302}'),
    (0xfe53, '\u{303}'),
    (0xfe54, '\u{304}'),
    (0xfe55, '\u{306}'),
    (0xfe56, '\u{307}'),
    (0xfe57, '\u{308}'),
    (0xfe58, '\u{30a}'),
    (0xfe59, '\u{30b}'),
    (0xfe5a, '\u{30c}'),
    (0xfe5b, '\u{327}'),
    (0xfe5c, '\u{328}'),
    (0xfe60, '\u{323}'),
    (0xfe61, '\u{309}'),
    (0xfe62, '\u{31b}'),
];

/// A key, and the keys to hold meanwhile.
type Stroke = (u32, &'static [u32]);
type Keys = HashMap<char, Stroke>;

/// What each key gives in one of the layouts of a keymap, found by pressing it in a copy.
fn keys_of(keymap: &str, layout: u32) -> io::Result<Keys> {
    let failed = |what: &str| io::Error::new(io::ErrorKind::Other, what.to_owned());
    let xkb = xkbcommon_option().ok_or_else(|| failed("the system has no libxkbcommon"))?;
    let text = CString::new(keymap)?;
    let mut keys = Keys::new();
    // SAFETY: as the library asks for. What is null is not used, and all is given back at the end.
    unsafe {
        let context = (xkb.xkb_context_new)(xkb_context_flags::XKB_CONTEXT_NO_DEFAULT_INCLUDES);
        if context.is_null() {
            return Err(failed("libxkbcommon does not start"));
        }
        let map = (xkb.xkb_keymap_new_from_string)(
            context,
            text.as_ptr(),
            xkb_keymap_format::XKB_KEYMAP_FORMAT_TEXT_V1,
            xkb_keymap_compile_flags::XKB_KEYMAP_COMPILE_NO_FLAGS,
        );
        if !map.is_null() {
            for hold in HOLD {
                let state = (xkb.xkb_state_new)(map);
                if state.is_null() {
                    break;
                }
                (xkb.xkb_state_update_mask)(state, 0, 0, 0, 0, 0, layout);
                for key in hold {
                    (xkb.xkb_state_update_key)(state, key + FIRST_XKB_CODE, xkb_key_direction::XKB_KEY_DOWN);
                }
                for code in FIRST_XKB_CODE..=LAST_XKB_CODE {
                    let symbol = (xkb.xkb_state_key_get_one_sym)(state, code);
                    let accent = ACCENTS.iter().find(|(accent, _)| *accent == symbol).map(|(_, mark)| *mark);
                    let letter = accent.or_else(|| char::from_u32((xkb.xkb_state_key_get_utf32)(state, code)));
                    // Those of the number pad depend on Num Lock.
                    let on_pad = (0xff80..=0xffbd).contains(&symbol);
                    if let Some(letter) = letter.filter(|letter| !letter.is_control() && !on_pad) {
                        keys.entry(letter).or_insert((code - FIRST_XKB_CODE, hold));
                    }
                }
                (xkb.xkb_state_unref)(state);
            }
            (xkb.xkb_keymap_unref)(map);
        }
        (xkb.xkb_context_unref)(context);
    }
    if keys.is_empty() {
        return Err(failed("the keymap of the desktop cannot be read"));
    }
    Ok(keys)
}

/// The keys to press for a letter: one, or an accent and then the letter without it.
fn strokes(keys: &Keys, letter: char) -> Option<Vec<Stroke>> {
    let plain = match letter {
        '\n' | '\r' => Some(ENTER),
        '\t' => Some(TAB),
        '\u{8}' => Some(BACKSPACE),
        _ => None,
    };
    if let Some(code) = plain {
        return Some(vec![(code, &[])]);
    }
    if let Some(stroke) = keys.get(&letter) {
        return Some(vec![*stroke]);
    }
    if let Some((_, mark)) = ALONE.iter().find(|(alone, _)| *alone == letter) {
        return Some(vec![*keys.get(mark)?, (SPACE, &[])]);
    }
    let mut parts = std::iter::once(letter).nfd();
    match (parts.next(), parts.next(), parts.next()) {
        (Some(base), Some(mark), None) => Some(vec![*keys.get(&mark)?, *keys.get(&base)?]),
        _ => None,
    }
}

/// Signs that some layouts have only as an accent. A space after it gives the sign.
const ALONE: [(char, char); 5] =
    [('`', '\u{300}'), ('^', '\u{302}'), ('~', '\u{303}'), ('\'', '\u{301}'), ('"', '\u{308}')];

/// The keys of the last keymap and layout.
static KEYS: Mutex<Option<(String, u32, Keys)>> = Mutex::new(None);

/// Types what the present layout has keys for, and returns what it has none for. `layout` is its number
/// in the keymap.
pub fn type_text(text: &str, layout: u32) -> io::Result<String> {
    let keymap = desktop::keymap()?;
    let mut known = locked(&KEYS);
    if !matches!(&*known, Some((map, number, _)) if *map == keymap && *number == layout) {
        *known = Some((keymap.clone(), layout, keys_of(&keymap, layout)?));
    }
    let Some((_, _, keys)) = &*known else { return Err(io::ErrorKind::Other.into()) };
    let mut left = String::new();
    // Windows ends a line with both.
    for letter in text.replace("\r\n", "\n").chars() {
        match strokes(keys, letter) {
            Some(strokes) => strokes.into_iter().try_for_each(press)?,
            None => left.push(letter),
        }
    }
    Ok(left)
}

fn press((code, hold): Stroke) -> io::Result<()> {
    // One that a person holds stays down.
    let hold: Vec<u32> = hold.iter().copied().filter(|&key| !client::is_down(key)).collect();
    let mut result = Ok(0);
    for &key in hold.iter().chain([&code]) {
        result = result.and_then(|_| client::key(key, true));
    }
    // Whatever happened, nothing stays down.
    for key in std::iter::once(code).chain(hold.iter().rev().copied()) {
        let released = client::key(key, false);
        result = result.and(released);
    }
    result.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> Keys {
        let keys: [(char, Stroke); 6] = [
            ('e', (18, &[])),
            ('E', (18, &[SHIFT])),
            ('\u{301}', (13, &[])),
            ('\u{302}', (41, &[])),
            ('€', (18, &[ALT_GR])),
            (' ', (SPACE, &[])),
        ];
        keys.iter().copied().collect()
    }

    #[test]
    fn a_letter_is_one_key_or_an_accent_and_a_key() {
        let strokes = |letter| strokes(&keys(), letter);
        assert_eq!(strokes('E'), Some(vec![(18, HOLD[1])]));
        assert_eq!(strokes('€'), Some(vec![(18, HOLD[2])]));
        assert_eq!(strokes('É'), Some(vec![(13, HOLD[0]), (18, HOLD[1])]));
        assert_eq!(strokes('^'), Some(vec![(41, HOLD[0]), (SPACE, HOLD[0])]));
        assert_eq!(strokes('\n'), Some(vec![(ENTER, HOLD[0])]));
        assert_eq!(strokes('日'), None);
        // An accent that this layout has not.
        assert_eq!(strokes('ë'), None);
    }
}
