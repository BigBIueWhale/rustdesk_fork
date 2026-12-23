//! What is refused as a new password, because strangers would guess it.
//!
//! Every computer with this program can be reached by everybody, and a stranger can try thousands of
//! passwords in a day from each address (R-S10). No pause helps a password that is among the first
//! ones tried. So what is easy to guess is refused when somebody sets it, and never at a login: a
//! password that is in use keeps working.
//!
//! The rule counts how many tries a stranger needs who knows how people choose: common words with a
//! capital, a year or a few digits, rows of keys, repeated characters, and the names of the computer
//! and its user. It only knows the commonest words, so what it lets pass is not always good.

use hbb_common::{
    config::{Config, PermanentPasswordPrsRead},
    rand::{rngs::OsRng, Rng},
    sha2::{Digest, Sha256},
    sodiumoxide::base64,
};
use std::{collections::HashMap, sync::OnceLock};

/// Fewer tries than two to the power of this are too few. Five thousand addresses together, which
/// may be wrong some 850,000 times a day (R-S10), need two centuries for them.
const ENOUGH: f64 = 36.0;

/// The commonest first. They are the words in the 10,000 commonest passwords that the Dart package
/// `password_strength` lists (MIT licence), without digits at their ends, and a few more.
const COMMON: &str = include_str!("password_rules_common.txt");

/// Rows of keys, also of German and French keyboards, and the columns.
const ROWS: [&str; 11] = [
    "qwertyuiop",
    "qwertzuiop",
    "azertyuiop",
    "asdfghjkl",
    "zxcvbnm",
    "yxcvbnm",
    "1234567890",
    "1q2w3e4r5t6y7u8i9o0p",
    "q1w2e3r4t5y6u7i8o9p0",
    "1qaz2wsx3edc4rfv5tgb6yhn7ujm8ik9ol0p",
    "qazwsxedcrfvtgbyhnujmikolp",
];

const COMMON_WORDS: &str =
    "It consists of common words and a few characters, which strangers try first.";
const PATTERN: &str = "Rows of keys, counted or repeated characters and dates are easy to guess.";
const NAME: &str = "The name of the computer or of its user is easy to guess.";
const TOO_SHORT: &str = "It is too short.";

/// Why `password` must not be set, as a sentence for the person, or `None` if it may. `names` are
/// those of the computer and its users.
pub fn weakness(password: &str, names: &[String]) -> Option<&'static str> {
    let characters: Vec<char> = password.chars().collect();
    let (tries, reason) = cheapest(&characters, names);
    (tries < ENOUGH).then_some(reason)
}

/// The names that a stranger who has found this computer may know or try.
pub fn names() -> Vec<String> {
    use hbb_common::whoami;
    let caller_of_sudo = std::env::var("SUDO_USER").unwrap_or_default();
    vec![
        whoami::username(),
        whoami::realname(),
        whoami::devicename(),
        caller_of_sudo,
        crate::common::hostname(),
        crate::common::get_app_name(),
    ]
}

/// A password that nobody guesses and that can be read out: four groups without characters that look
/// alike. It has some 90 bits.
pub fn suggestion() -> String {
    const CHARACTERS: &[u8] = b"abcdefghjkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let group = |_| -> String {
        (0..4)
            .map(|_| char::from(CHARACTERS[OsRng.gen_range(0..CHARACTERS.len())]))
            .collect()
    };
    [0; 4].map(group).join("-")
}

/// The program does not know the password that is in use, only what it has derived from it. This is
/// the beginning of the SHA-256 of that for some thousand common ones. The test
/// `write_common_in_use` makes the file.
const COMMON_IN_USE: &[u8] = include_bytes!("password_rules_in_use.bin");
const MARK_BYTES: usize = 8;

fn mark(derived: &str) -> [u8; MARK_BYTES] {
    let mut mark = [0; MARK_BYTES];
    mark.copy_from_slice(&Sha256::digest(derived)[..MARK_BYTES]);
    mark
}

/// What a server says about its password, so that whoever types one can tell whether it is the same. It says
/// nothing about what was typed to the server.
pub fn check_value(derived: &str) -> String {
    let salt: [u8; 16] = OsRng.gen();
    check_value_with(&base64::encode(salt, base64::Variant::Original), derived)
}

fn check_value_with(salt: &str, derived: &str) -> String {
    let hash = Sha256::digest(format!("{salt}:{derived}"));
    format!("{salt}:{}", base64::encode(hash, base64::Variant::Original))
}

pub fn is_password_of(check_value: &str, derived: &str) -> bool {
    let salt = check_value.split(':').next().unwrap_or_default();
    check_value == check_value_with(salt, derived)
}

/// Whether the current password is among the first that strangers try. The desktop then recommends
/// another one.
pub fn is_common_in_use() -> bool {
    match Config::read_permanent_password_prs() {
        PermanentPasswordPrsRead::Available(derived) => is_common(&derived),
        _ => false,
    }
}

fn is_common(derived: &str) -> bool {
    let mark = mark(derived);
    COMMON_IN_USE.chunks_exact(MARK_BYTES).any(|common| common == mark)
}

/// The tries for the whole, as a power of two, and what makes it so few. The password is cut into
/// the pieces that need the fewest.
fn cheapest(password: &[char], names: &[String]) -> (f64, &'static str) {
    let length = password.len();
    for block in (1..=length / 2).filter(|block| length % block == 0) {
        if password
            .chunks(block)
            .all(|chunk| chunk == &password[..block])
        {
            return (cheapest(&password[..block], names).0 + 2.0, PATTERN);
        }
    }
    // The beginning decides; a password may have thousands of characters.
    let length = length.min(100);
    let password = &password[..length];
    let names: Vec<Vec<char>> = names.iter().flat_map(|name| parts(name)).collect();
    let single = tries_for_a_character(password);
    // For each length of a beginning: the tries, and where its last piece begins and what it is.
    let mut best = vec![(0.0, 0, TOO_SHORT)];
    for end in 1..=length {
        let (before, ..) = best[end - 1];
        let mut cheapest = (before + single, end - 1, TOO_SHORT);
        // No piece is longer than the longest row or word.
        for start in end.saturating_sub(40)..end.saturating_sub(2) {
            if let Some((tries, reason)) = piece(&password[start..end], &names) {
                let tries = best[start].0 + tries + 1.0;
                if tries < cheapest.0 {
                    cheapest = (tries, start, reason);
                }
            }
        }
        best.push(cheapest);
    }
    // The longest piece that is no single character gives the reason.
    let (mut end, mut longest, mut reason) = (length, 1, TOO_SHORT);
    while end > 0 {
        let (_, start, why) = best[end];
        if end - start > longest {
            (longest, reason) = (end - start, why);
        }
        end = start;
    }
    (best[length].0, reason)
}

/// The tries for one character that belongs to nothing known.
fn tries_for_a_character(password: &[char]) -> f64 {
    let kinds: [(fn(&char) -> bool, f64); 5] = [
        (char::is_ascii_lowercase, 26.0),
        (char::is_ascii_uppercase, 26.0),
        (char::is_ascii_digit, 10.0),
        (
            |character| character.is_ascii() && !character.is_ascii_alphanumeric(),
            33.0,
        ),
        (|character| !character.is_ascii(), 100.0),
    ];
    kinds
        .iter()
        .filter(|(is_kind, _)| password.iter().any(is_kind))
        .map(|(_, size)| size)
        .sum::<f64>()
        .log2()
}

fn piece(piece: &[char], names: &[Vec<char>]) -> Option<(f64, &'static str)> {
    let length = (piece.len() as f64).log2();
    let steps = |step: i64| {
        let next = |pair: &[char]| i64::from(u32::from(pair[1])) - i64::from(u32::from(pair[0]));
        piece.windows(2).all(|pair| next(pair) == step)
    };
    if [0, 1, -1].into_iter().any(steps) {
        return Some((3.0 + length, PATTERN));
    }
    let lower: String = piece
        .iter()
        .flat_map(|character| character.to_lowercase())
        .collect();
    let backwards: String = lower.chars().rev().collect();
    if ROWS
        .iter()
        .any(|row| row.contains(&lower) || row.contains(&backwards))
    {
        return Some((4.0 + length, PATTERN));
    }
    if piece.len() == 4 && matches!(lower.parse(), Ok(1900..=2059)) {
        return Some((7.0, PATTERN));
    }
    let changed = piece.iter().any(|character| character.is_uppercase());
    plain_words(&lower)
        .into_iter()
        .enumerate()
        .filter_map(|(replaced, word)| {
            let changes = f64::from(u8::from(changed) + u8::from(replaced > 0));
            let characters: Vec<char> = word.chars().collect();
            if names.contains(&characters) {
                return Some((2.0 + changes, NAME));
            }
            let rank = common_words().get(word.as_str())?;
            Some((f64::from(rank + 2).log2() + changes, COMMON_WORDS))
        })
        .min_by(|one, other| one.0.total_cmp(&other.0))
}

/// The word as it is, and what it may stand for if digits and signs replace letters.
fn plain_words(word: &str) -> Vec<String> {
    let mut words = vec![word.to_owned()];
    for one in ['i', 'l'] {
        let plain = word.chars().map(|character| match character {
            '0' => 'o',
            '1' | '!' => one,
            '3' => 'e',
            '4' | '@' => 'a',
            '5' | '$' => 's',
            '7' => 't',
            other => other,
        });
        let plain: String = plain.collect();
        if !words.contains(&plain) {
            words.push(plain);
        }
    }
    words
}

fn common_words() -> &'static HashMap<&'static str, u32> {
    static WORDS: OnceLock<HashMap<&'static str, u32>> = OnceLock::new();
    WORDS.get_or_init(|| COMMON.lines().zip(0..).collect())
}

/// A name as a whole and its parts, in small letters.
fn parts(name: &str) -> Vec<Vec<char>> {
    let name = name.to_lowercase();
    let whole: String = name
        .chars()
        .filter(|character| character.is_alphanumeric())
        .collect();
    name.split(|character: char| !character.is_alphanumeric())
        .chain([whole.as_str(), name.as_str()])
        .filter(|part| part.chars().count() >= 3)
        .map(|part| part.chars().collect())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(password: &str) -> Option<&'static str> {
        let names = ["maria.lindqvist", "Workshop-PC", "RustDesk"].map(str::to_owned);
        weakness(password, &names)
    }

    #[test]
    fn a_check_value_fits_only_its_password() {
        let value = check_value("one");
        assert!(is_password_of(&value, "one"));
        assert!(!is_password_of(&value, "another"));
        assert!(!value.contains("one"));
        assert_ne!(value, check_value("one"), "nobody can compare two of them");
        for wrong in ["", ":", "no value"] {
            assert!(!is_password_of(wrong, "one"), "{wrong:?}");
        }
    }

    #[test]
    fn what_strangers_try_first_is_refused_with_its_reason() {
        for password in [
            "password",
            "Password1",
            "P@ssw0rd!",
            "passw0rd2024",
            "Welcome123",
            "Summer2024!",
            "Dragon99",
            "iloveyou",
            "letmein",
            "Monkey!",
            "FootballDragon",
        ] {
            assert_eq!(refused(password), Some(COMMON_WORDS), "{password}");
        }
        for password in [
            "12345678",
            "123456789012",
            "qwertyuiop",
            "Qwerty123",
            "asdfasdf",
            "1qaz2wsx",
            "1q2w3e4r5t",
            "aaaaaaaaaaaa",
            "abcdefgh",
            "abcabcabcabc",
            "k7k7k7k7k7k7",
            "09121987",
            "zyxwvuts",
        ] {
            assert_eq!(refused(password), Some(PATTERN), "{password}");
        }
        for password in [
            "Lindqvist1",
            "maria2024",
            "workshop-pc",
            "W0rkshopPC!",
            "RustDesk1",
        ] {
            assert_eq!(refused(password), Some(NAME), "{password}");
        }
        for password in ["", "x7", "tg6Bq", "4815162"] {
            assert_eq!(refused(password), Some(TOO_SHORT), "{password}");
        }
    }

    #[test]
    fn good_passwords_pass() {
        for password in [
            "k7Hq2mXz",
            "correct horse battery staple",
            "t8vq-2mxz-9rwb",
            "Eichhörnchen im Schnee",
            "Str0ng-Test-Pw-123",
            "482915073664",
            "gzkvmwqpxh",
        ] {
            assert_eq!(refused(password), None, "{password}");
        }
        for _ in 0..200 {
            let password = suggestion();
            assert_eq!(refused(&password), None, "{password}");
            assert_eq!(password.len(), 19);
        }
    }

    /// The first ones that a stranger tries, also those that the dialog used to accept.
    fn common_passwords() -> Vec<String> {
        const ENDS: [&str; 16] = [
            "", "1", "12", "123", "1234", "12345", "123456", "!", "1!", "123!", "@123", "2022",
            "2023", "2024", "2025", "2026",
        ];
        const OTHERS: &str = "123456 1234567 12345678 123456789 1234567890 111111 11111111 000000 \
            00000000 123123 123123123 654321 87654321 987654321 666666 888888 88888888 121212 \
            112233 11223344 123321 147258369 159753 qwerty qwerty1 qwerty12 qwerty123 Qwerty123 \
            Qwerty123! qwertyuiop asdfgh asdfghjkl zxcvbnm 1q2w3e 1q2w3e4r 1q2w3e4r5t 1qaz2wsx \
            1qaz@WSX qazwsx qazwsxedc abc123 Abc123 Abc12345 Abcd1234 abcd1234 a123456 a12345678 \
            aa123456 Aa123456 Aa123456! aaaaaa P@ssw0rd P@ssword1 Passw0rd Passw0rd! passw0rd \
            Pa$$w0rd P@$$w0rd trustno1 iloveyou1 test1234 Test1234 admin@123 Admin@123 root1234";
        let mut passwords: Vec<String> = OTHERS.split_whitespace().map(str::to_owned).collect();
        for word in COMMON.lines().take(210) {
            let capital = word[..1].to_uppercase() + &word[1..];
            for end in ENDS {
                passwords.extend([format!("{word}{end}"), format!("{capital}{end}")]);
            }
        }
        passwords
    }

    /// Takes some minutes. The file has to replace `src/password_rules_in_use.bin`.
    #[test]
    #[ignore = "writes the list of common passwords in use"]
    fn write_common_in_use() {
        let passwords = common_passwords();
        let derive =
            |password: &String| mark(&hbb_common::config::derive_cpace_prs(password).unwrap());
        let mut marks: Vec<[u8; MARK_BYTES]> = std::thread::scope(|threads| {
            let parts = passwords.chunks(passwords.len() / 12 + 1);
            let workers: Vec<_> = parts
                .map(|part| threads.spawn(move || part.iter().map(derive).collect::<Vec<_>>()))
                .collect();
            workers
                .into_iter()
                .flat_map(|worker| worker.join().unwrap())
                .collect()
        });
        marks.sort_unstable();
        marks.dedup();
        let file = std::path::Path::new("/cargo-target/password_rules_in_use.bin");
        std::fs::write(file, marks.concat()).unwrap();
        println!("COMMON_IN_USE={} of {}", marks.len(), passwords.len());
    }

    #[test]
    fn a_common_password_in_use_is_recognised() {
        let derive = |password| hbb_common::config::derive_cpace_prs(password).unwrap();
        for password in ["12345678", "Password1", "Dragon2024", "Admin123!"] {
            assert!(is_common(&derive(password)), "{password}");
            assert!(refused(password).is_some(), "{password}");
        }
        assert!(!is_common(&derive("k7Hq2mXz")));
    }

    #[test]
    fn a_long_password_is_judged_quickly() {
        let started = std::time::Instant::now();
        assert_eq!(refused(&"k7Hq2mXzR!".repeat(400)[1..]), None);
        assert_eq!(refused(&"a".repeat(4096)), Some(PATTERN));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }
}
