use std::ops::Deref;

mod ar;
mod be;
mod bg;
mod ca;
mod cn;
mod cs;
mod da;
mod de;
mod el;
mod en;
mod eo;
mod es;
mod et;
mod eu;
mod fa;
mod fi;
mod fr;
mod ge;
mod gu;
mod he;
mod hi;
mod hr;
mod hu;
mod id;
mod it;
mod ja;
mod ko;
mod kz;
#[path = "lang_locale.rs"]
mod locale;
mod lt;
mod lv;
mod ml;
mod nb;
mod nl;
mod pl;
#[path = "lang/pt_PT.rs"]
mod pt_pt;
mod ptbr;
mod ro;
mod ru;
mod sc;
mod sk;
mod sl;
mod sq;
mod sr;
mod sv;
mod ta;
mod th;
mod tr;
mod tw;
mod uk;
mod vi;

pub const LANGS: &[(&str, &str)] = &[
    ("en", "English"),
    ("it", "Italiano"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("nl", "Nederlands"),
    ("nb", "Norsk bokmål"),
    ("zh-cn", "简体中文"),
    ("zh-tw", "繁體中文"),
    ("pt", "Português (Brasil)"),
    ("pt-pt", "Português (Portugal)"),
    ("es", "Español"),
    ("et", "Eesti keel"),
    ("eu", "Euskara"),
    ("hu", "Magyar"),
    ("bg", "Български"),
    ("be", "Беларуская"),
    ("ru", "Русский"),
    ("sk", "Slovenčina"),
    ("id", "Indonesia"),
    ("cs", "Čeština"),
    ("da", "Dansk"),
    ("eo", "Esperanto"),
    ("tr", "Türkçe"),
    ("vi", "Tiếng Việt"),
    ("pl", "Polski"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("kz", "Қазақ"),
    ("uk", "Українська"),
    ("fa", "فارسی"),
    ("ca", "Català"),
    ("el", "Ελληνικά"),
    ("sv", "Svenska"),
    ("sq", "Shqip"),
    ("sr", "Srpski"),
    ("th", "ภาษาไทย"),
    ("sl", "Slovenščina"),
    ("ro", "Română"),
    ("lt", "Lietuvių"),
    ("lv", "Latviešu"),
    ("ar", "العربية"),
    ("he", "עברית"),
    ("hr", "Hrvatski"),
    ("sc", "Sardu"),
    ("ta", "தமிழ்"),
    ("ge", "ქართული"),
    ("fi", "Suomi"),
    ("ml", "മലയാളം"),
    ("hi", "हिंदी"),
    ("gu", "ગુજરાતી"),
];

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn translate(name: String) -> String {
    let locale = sys_locale::get_locale().unwrap_or_default();
    translate_locale(name, &locale)
}

pub fn translate_locale(name: String, locale: &str) -> String {
    let configured = hbb_common::config::LocalConfig::get_option("lang");
    let lang = locale::select_language(&configured, locale);
    let m = match lang.as_str() {
        "fr" => fr::T.deref(),
        "zh-cn" => cn::T.deref(),
        "it" => it::T.deref(),
        "zh-tw" => tw::T.deref(),
        "de" => de::T.deref(),
        "nb" => nb::T.deref(),
        "nl" => nl::T.deref(),
        "es" => es::T.deref(),
        "et" => et::T.deref(),
        "eu" => eu::T.deref(),
        "hu" => hu::T.deref(),
        "ru" => ru::T.deref(),
        "eo" => eo::T.deref(),
        "id" => id::T.deref(),
        "br" => ptbr::T.deref(),
        "pt" => ptbr::T.deref(),
        "pt-pt" => pt_pt::T.deref(),
        "tr" => tr::T.deref(),
        "cs" => cs::T.deref(),
        "da" => da::T.deref(),
        "sk" => sk::T.deref(),
        "vi" => vi::T.deref(),
        "pl" => pl::T.deref(),
        "ja" => ja::T.deref(),
        "ko" => ko::T.deref(),
        "kz" => kz::T.deref(),
        "uk" => uk::T.deref(),
        "fa" => fa::T.deref(),
        "fi" => fi::T.deref(),
        "ca" => ca::T.deref(),
        "el" => el::T.deref(),
        "sv" => sv::T.deref(),
        "sq" => sq::T.deref(),
        "sr" => sr::T.deref(),
        "th" => th::T.deref(),
        "sl" => sl::T.deref(),
        "ro" => ro::T.deref(),
        "lt" => lt::T.deref(),
        "lv" => lv::T.deref(),
        "ar" => ar::T.deref(),
        "bg" => bg::T.deref(),
        "be" => be::T.deref(),
        "he" => he::T.deref(),
        "hr" => hr::T.deref(),
        "sc" => sc::T.deref(),
        "ta" => ta::T.deref(),
        "ge" => ge::T.deref(),
        "ml" => ml::T.deref(),
        "hi" => hi::T.deref(),
        "gu" => gu::T.deref(),
        _ => en::T.deref(),
    };
    let (name, placeholder_value) = extract_placeholder(&name);
    let replace = |s: &&str| {
        let mut s = s.to_string();
        if let Some(value) = placeholder_value.as_ref() {
            s = s.replace("{}", &value);
        }
        if !crate::is_rustdesk() {
            if s.contains("RustDesk") && !name.starts_with("upgrade_rustdesk_server_pro") {
                let app_name = crate::get_app_name();
                if !app_name.contains("RustDesk") {
                    s = s.replace("RustDesk", &app_name);
                } else {
                    // https://github.com/rustdesk/rustdesk-server-pro/issues/845
                    // If app_name contains "RustDesk" (e.g., "RustDesk-Admin"), we need to avoid
                    // replacing "RustDesk" within the already-substituted app_name, which would
                    // cause duplication like "RustDesk-Admin" -> "RustDesk-Admin-Admin".
                    //
                    // app_name only contains alphanumeric and hyphen.
                    const PLACEHOLDER: &str = "#A-P-P-N-A-M-E#";
                    if !s.contains(PLACEHOLDER) {
                        s = s.replace(&app_name, PLACEHOLDER);
                        s = s.replace("RustDesk", &app_name);
                        s = s.replace(PLACEHOLDER, &app_name);
                    } else {
                        // It's very unlikely to reach here.
                        // Skip replacement to avoid incorrect result.
                    }
                }
            }
        }
        s
    };
    if let Some(v) = m.get(&name as &str) {
        if !v.is_empty() {
            return replace(v);
        }
    }
    if lang != "en" {
        if let Some(v) = en::T.get(&name as &str) {
            if !v.is_empty() {
                return replace(v);
            }
        }
    }
    replace(&name.as_str())
}

// Matching pattern is {}
// Write {value} in the UI and {} in the translation file
//
// Example:
// Write in the UI: translate("There are {24} hours in a day")
// Write in the translation file: ("There are {} hours in a day", "{} hours make up a day")
fn extract_placeholder(input: &str) -> (String, Option<String>) {
    let mut start = None;
    for (index, byte) in input.bytes().enumerate() {
        match byte {
            b'\n' => start = None,
            b'{' if start.is_none() => start = Some(index),
            b'}' => {
                if let Some(start) = start {
                    // ASCII delimiter offsets are UTF-8 boundaries.
                    let mut name = String::with_capacity(input.len() - (index - start - 1));
                    name.push_str(&input[..start]);
                    name.push_str("{}");
                    name.push_str(&input[index + 1..]);
                    return (name, Some(input[start + 1..index].to_owned()));
                }
            }
            _ => {}
        }
    }
    (input.to_string(), None)
}

mod test {
    #[test]
    fn test_extract_placeholders() {
        use super::extract_placeholder as f;

        assert_eq!(f(""), ("".to_string(), None));
        assert_eq!(
            f("{3} sessions"),
            ("{} sessions".to_string(), Some("3".to_string()))
        );
        assert_eq!(f(" } { "), (" } { ".to_string(), None));
        // Allow empty value
        assert_eq!(
            f("{} sessions"),
            ("{} sessions".to_string(), Some("".to_string()))
        );
        // Match only the first one
        assert_eq!(
            f("{2} times {4} makes {8}"),
            ("{} times {4} makes {8}".to_string(), Some("2".to_string()))
        );
        let expression = hbb_common::regex::Regex::new(r#"\{(.*?)\}"#).unwrap();
        let compare = |input: &str| {
            let expected = match expression.captures(input) {
                Some(captures) => (
                    expression.replace(input, "{}").into_owned(),
                    Some(captures.get(1).unwrap().as_str().to_owned()),
                ),
                None => (input.to_owned(), None),
            };
            assert_eq!(f(input), expected, "{input:?}");
        };
        for input in [
            "before {α/שלום.txt} after {second}", "{\u{2028}}", "{\u{2029}}",
            "{\0}", "{one\ntwo} {three}", "{one\r\ntwo} {three}",
            "{{nested}}", "{unclosed\n{valid}",
        ] {
            compare(input);
        }
        let alphabet = ['{', '}', '\n', '\r', 'a', 'é'];
        for length in 0..=4 {
            for mut value in 0..alphabet.len().pow(length) {
                let mut input = String::new();
                for _ in 0..length {
                    input.push(alphabet[value % alphabet.len()]);
                    value /= alphabet.len();
                }
                compare(&input);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hbb_common::config::LocalConfig;

    /// `text` in the language that the owner has chosen, or in that of the system.
    fn text(chosen: &str, system: &str, text: &str) -> String {
        LocalConfig::set_option("lang".to_owned(), chosen.to_owned()).unwrap();
        let translated = translate_locale(text.to_owned(), system);
        LocalConfig::set_option("lang".to_owned(), String::new()).unwrap();
        translated
    }

    #[test]
    fn the_chosen_language_comes_before_that_of_the_system() {
        let (portugal, brazil, english) = ("Data de compilação", "Data da Build", "Build date");
        for (chosen, system, expected) in [
            ("", "pt_PT", portugal), ("", "pt-Latn-PT", portugal), ("", "pt_BR", brazil), ("", "pt", brazil),
            ("", "fr_FR", "Date de compilation"), ("", "he_IL", "תאריך בנייה"), ("", "unknown", english),
            ("pt-pt", "pt_BR", portugal), ("PT-PT", "en_US", portugal), ("pt", "pt_PT", brazil), ("br", "pt_PT", brazil),
            ("en", "pt_PT", english), ("unknown", "pt_PT", english),
        ] {
            assert_eq!(text(chosen, system, "Build Date"), expected, "{chosen} {system}");
        }
    }

    #[test]
    fn every_language_of_the_menu_has_texts_of_its_own() {
        let mut names = std::collections::HashSet::new();
        let english = text("en", "en_US", "chat-history-limited-tip");
        for (key, name) in LANGS {
            assert!(names.insert(*key) && names.insert(*name), "{key} {name} is there twice");
            let translated = text(key, "en_US", "chat-history-limited-tip");
            assert_eq!(translated == english, *key == "en", "{key}: {translated}");
        }
    }

    #[test]
    fn names_inside_of_a_text_stay_as_they_are() {
        for name in ["", "report.txt", "α/שלום.txt", "$1\\report.txt"] {
            assert_eq!(text("pt-pt", "en_US", &format!("Downloading {{{name}}}")), format!("A transferir {name}"));
        }
        for (given, expected) in [("unknown status", "unknown status"), ("unknown {α} status", "unknown α status"), (" } { ", " } { ")] {
            assert_eq!(text("pt-pt", "en_US", given), expected);
        }
    }
}
