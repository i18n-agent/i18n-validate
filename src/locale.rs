use regex::Regex;
use std::sync::LazyLock;

static LOCALE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-zA-Z]{2,3}(?:[_-][a-zA-Z]{4})?(?:[_-](?:[a-zA-Z]{2}|\d{3}))?$").unwrap()
});

static ANDROID_REGION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([a-zA-Z]{2,3})[_-]r([A-Z]{2})$").unwrap());

/// A folder with Android resources: the network it is for, its language, and
/// other qualifiers
static ANDROID_FOLDER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^values(-mcc\d+(?:-mnc\d+)?)?",
        r"-(b\+[A-Za-z0-9+]+|[a-z]{2,3}(?:-r[A-Z]{2})?)((?:-[a-z][a-z0-9]*)*)$"
    ))
    .unwrap()
});

/// Known ISO 639-1 two-letter language codes (subset for validation).
const ISO_639_1: &[&str] = &[
    "aa", "ab", "af", "ak", "am", "an", "ar", "as", "av", "ay", "az", "ba", "be", "bg", "bh", "bi",
    "bm", "bn", "bo", "br", "bs", "ca", "ce", "ch", "co", "cr", "cs", "cu", "cv", "cy", "da", "de",
    "dv", "dz", "ee", "el", "en", "eo", "es", "et", "eu", "fa", "ff", "fi", "fj", "fo", "fr", "fy",
    "ga", "gd", "gl", "gn", "gu", "gv", "ha", "he", "hi", "ho", "hr", "ht", "hu", "hy", "hz", "ia",
    "id", "ie", "ig", "ii", "ik", "in", "io", "is", "it", "iu", "iw", "ja", "ji", "jv", "jw", "ka",
    "kg", "ki", "kj", "kk", "kl", "km", "kn", "ko", "kr", "ks", "ku", "kv", "kw", "ky", "la", "lb",
    "lg", "li", "ln", "lo", "lt", "lu", "lv", "mg", "mh", "mi", "mk", "ml", "mn", "mo", "mr", "ms",
    "mt", "my", "na", "nb", "nd", "ne", "ng", "nl", "nn", "no", "nr", "nv", "ny", "oc", "oj", "om",
    "or", "os", "pa", "pi", "pl", "ps", "pt", "qu", "rm", "rn", "ro", "ru", "rw", "sa", "sc", "sd",
    "se", "sg", "sh", "si", "sk", "sl", "sm", "sn", "so", "sq", "sr", "ss", "st", "su", "sv", "sw",
    "ta", "te", "tg", "th", "ti", "tk", "tl", "tn", "to", "tr", "ts", "tt", "tw", "ty", "ug", "uk",
    "ur", "uz", "ve", "vi", "vo", "wa", "wo", "xh", "yi", "yo", "za", "zh", "zu",
];

/// BCP 47 normalization:
/// - underscore -> hyphen
/// - language part lowercase
/// - script part titlecase (4 chars)
/// - region part uppercase (2 chars) or numeric (3 digits)
pub fn normalize(code: &str) -> String {
    let code = code.replace('_', "-");
    let parts: Vec<&str> = code.split('-').collect();
    if parts.is_empty() {
        return code;
    }

    let mut result = parts[0].to_lowercase();

    for part in &parts[1..] {
        result.push('-');
        if part.len() == 4 {
            // Script: titlecase
            let mut chars = part.chars();
            if let Some(first) = chars.next() {
                result.push(first.to_uppercase().next().unwrap_or(first));
                for c in chars {
                    result.push(c.to_lowercase().next().unwrap_or(c));
                }
            }
        } else if part.len() == 2 && part.chars().all(|c| c.is_ascii_alphabetic()) {
            // Region: uppercase
            result.push_str(&part.to_uppercase());
        } else {
            // Numeric region or other
            result.push_str(part);
        }
    }

    result
}

/// Extract locale from a directory name.
/// Strips `values-` prefix (Android) and `.lproj` suffix (iOS).
/// Android uses `r` prefix for regions (e.g., `values-pt-rBR` -> `pt-BR`).
pub fn extract_from_path(dirname: &str) -> Option<String> {
    let mut s = dirname;

    // Strip Android values- prefix
    if let Some(rest) = s.strip_prefix("values-") {
        s = rest;
    }

    // Strip iOS .lproj suffix
    if let Some(rest) = s.strip_suffix(".lproj") {
        s = rest;
    }

    // Android's other spelling: values-b+zh+Hant
    let tag = s.strip_prefix("b+").map(|tag| tag.replace('+', "-"));

    // Handle Android region prefix: pt-rBR -> pt-BR
    let s = tag.unwrap_or_else(|| strip_android_region_prefix(s));
    is_locale_code(&s).then(|| normalize(&s))
}

/// The language of an Android folder, and the group of folders that it belongs
/// to: `de` and `values*-night` for `values-de-night`.
pub fn split_android_folder(name: &str) -> Option<(String, String)> {
    let parts = ANDROID_FOLDER_RE.captures(name)?;
    let part = |i| parts.get(i).map_or("", |m| m.as_str());
    let language = extract_from_path(part(2))?;
    Some((language, format!("values{}*{}", part(1), part(3))))
}

/// Strip Android `r` region prefix: `pt-rBR` -> `pt-BR`, `zh-rTW` -> `zh-TW`
fn strip_android_region_prefix(s: &str) -> String {
    if let Some(caps) = ANDROID_REGION_RE.captures(s) {
        format!("{}-{}", &caps[1], &caps[2])
    } else {
        s.to_string()
    }
}

/// Extract locale from a filename like `en.json`, `messages_pt_BR.properties`.
/// Returns None for non-locale filenames like `translation.json`.
pub fn extract_from_filename(filename: &str) -> Option<String> {
    split_file_name(filename).map(|(_, locale, _)| locale)
}

/// Split a file name around its language: `app_de.arb` is `app`, `de`, `.arb`.
pub fn split_file_name(name: &str) -> Option<(&str, String, &str)> {
    let (stem, extension) = name.split_at(name.rfind('.').unwrap_or(name.len()));
    // The longest one that ends the name: `pt_BR` before `BR`, which is Breton.
    std::iter::once(0)
        .chain(stem.match_indices(['.', '_', '-']).map(|(i, _)| i + 1))
        .find(|start| is_locale_code(&stem[*start..]))
        .map(|start| {
            let before = &stem[..start.saturating_sub(1)];
            (before, normalize(&stem[start..]), extension)
        })
}

/// The more general forms of a locale: `zh-Hant` and `zh` for `zh-Hant-TW`.
pub fn parents(code: &str) -> impl Iterator<Item = &str> {
    code.rmatch_indices('-').map(|(i, _)| &code[..i])
}

/// Normalize both codes and compare for fuzzy equality.
pub fn fuzzy_eq(a: &str, b: &str) -> bool {
    normalize(a) == normalize(b)
}

/// Returns true if the string looks like a valid locale code.
/// Valid: known 2-3 letter language, optional 4-letter script, optional 2-letter region.
pub fn is_locale_code(s: &str) -> bool {
    if !LOCALE_RE.is_match(s) {
        return false;
    }

    // Extract the language part (before first separator)
    let normalized = s.replace('_', "-");
    let lang_part = normalized.split('-').next().unwrap_or("").to_lowercase();

    if lang_part.len() == 2 {
        // 2-letter codes: must be a known ISO 639-1 code
        ISO_639_1.contains(&lang_part.as_str())
    } else if lang_part.len() == 3 {
        // Short words look like 3-letter codes: `app_en` is not a language. So
        // the code has to be known, and a region has to be written like one.
        {
            // Known 3-letter locale codes (ISO 639-2/3 commonly used in i18n)
            const KNOWN_3_LETTER: &[&str] = &[
                "aar", "abk", "afr", "aka", "amh", "ara", "asm", "aze", "bak", "bel", "ben", "bod",
                "bos", "bre", "bul", "cat", "ces", "cmn", "cor", "cym", "dan", "deu", "div", "ell",
                "eng", "epo", "est", "eus", "fas", "fil", "fin", "fra", "fry", "gle", "glg", "grn",
                "guj", "hat", "hau", "heb", "hin", "hrv", "hun", "hye", "ibo", "ind", "isl", "ita",
                "jam", "jav", "jpn", "kan", "kat", "kaz", "khm", "kin", "kor", "kur", "lao", "lat",
                "lav", "lin", "lit", "ltz", "mal", "mar", "mkd", "mlg", "mlt", "mon", "mri", "msa",
                "mya", "nep", "nld", "nno", "nob", "nor", "nya", "oci", "ori", "orm", "pan", "pol",
                "por", "pus", "que", "roh", "ron", "run", "rus", "sin", "slk", "slv", "smo", "sna",
                "som", "sot", "spa", "sqi", "srp", "sun", "swa", "swe", "tam", "tat", "tel", "tgk",
                "tgl", "tha", "tir", "ton", "tsn", "tur", "ukr", "urd", "uzb", "vie", "wol", "xho",
                "yid", "yor", "zho", "zul",
            ];
            let qualifiers = || normalized.split('-').skip(1);
            let is_region = |q: &str| q.len() == 4 || !q.contains(|c: char| c.is_lowercase());
            let is_qualified = qualifiers().next().is_some();
            qualifiers().all(is_region)
                && (KNOWN_3_LETTER.contains(&lang_part.as_str())
                    || is_qualified && crate::cldr_plurals::lookup(&lang_part).is_some())
        }
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize() {
        assert_eq!(normalize("en"), "en");
        assert_eq!(normalize("EN"), "en");
        assert_eq!(normalize("pt_BR"), "pt-BR");
        assert_eq!(normalize("zh_Hans"), "zh-Hans");
        assert_eq!(normalize("zh_HANS"), "zh-Hans");
        assert_eq!(normalize("zh-Hant-TW"), "zh-Hant-TW");
    }

    #[test]
    fn test_extract_from_path() {
        assert_eq!(extract_from_path("en"), Some("en".to_string()));
        assert_eq!(extract_from_path("de"), Some("de".to_string()));
        assert_eq!(extract_from_path("values-en"), Some("en".to_string()));
        assert_eq!(
            extract_from_path("values-pt-rBR"),
            Some("pt-BR".to_string())
        );
        assert_eq!(extract_from_path("en.lproj"), Some("en".to_string()));
        assert_eq!(
            extract_from_path("values-b+sr+Latn"),
            Some("sr-Latn".into())
        );
        assert_eq!(extract_from_path("values-night"), None);
        let folder = |name| split_android_folder(name).map(|(l, group)| format!("{l} {group}"));
        assert_eq!(folder("values-de-land").unwrap(), "de values*-land");
        assert_eq!(
            folder("values-pt-rBR-sw600dp-v26").unwrap(),
            "pt-BR values*-sw600dp-v26"
        );
        assert_eq!(folder("values-b+zh+Hant").unwrap(), "zh-Hant values*");
        assert_eq!(folder("values-mcc310-de").unwrap(), "de values-mcc310*");
        assert_eq!(folder("values-night-v26"), None);
        assert_eq!(extract_from_path("src"), None);
        assert_eq!(extract_from_path("components"), None);
    }

    #[test]
    fn test_extract_from_filename() {
        assert_eq!(extract_from_filename("en.json"), Some("en".to_string()));
        assert_eq!(extract_from_filename("de.json"), Some("de".to_string()));
        assert_eq!(
            extract_from_filename("messages_pt_BR.properties"),
            Some("pt-BR".to_string())
        );
        assert_eq!(extract_from_filename("translation.json"), None);
        assert_eq!(extract_from_filename("index.js"), None);
        for (name, locale) in [
            ("app_en.arb", "en"),
            ("messages.de.xlf", "de"),
            ("Resources.fr-CA.resx", "fr-CA"),
            ("my-plugin-de_DE.po", "de-DE"),
            ("sms_de.json", "de"),
            ("gsw-CH.json", "gsw-CH"),
            ("es-419.json", "es-419"),
        ] {
            assert_eq!(extract_from_filename(name).as_deref(), Some(locale));
        }
        assert_eq!(extract_from_filename("sms.json"), None);
    }

    #[test]
    fn test_parents() {
        assert_eq!(parents("zh-Hant-TW").collect::<Vec<_>>(), ["zh-Hant", "zh"]);
        assert_eq!(parents("de").count(), 0);
    }

    #[test]
    fn test_fuzzy_eq() {
        assert!(fuzzy_eq("pt_BR", "pt-BR"));
        assert!(fuzzy_eq("zh_hans", "zh-Hans"));
        assert!(!fuzzy_eq("en", "de"));
    }

    #[test]
    fn test_is_locale_code() {
        assert!(is_locale_code("en"));
        assert!(is_locale_code("de"));
        assert!(is_locale_code("pt-BR"));
        assert!(is_locale_code("zh-Hans"));
        assert!(is_locale_code("zh-Hant-TW"));
        assert!(!is_locale_code("translation"));
        assert!(!is_locale_code("src"));
        assert!(!is_locale_code(""));
    }
}
