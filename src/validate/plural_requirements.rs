use i18n_convert::formats::{numbered_plural_forms, plural_form};
use i18n_convert::ir::{EntryValue, FormatId, PluralSet};

use crate::cldr_plurals::{self, PluralCategory};
use crate::diagnostic::{CheckId, Diagnostic, Severity};
use crate::discovery::ValidationContext;
use crate::validate::placeholders::{find_matching_brace, ICU_ARGUMENT_RE};
use crate::validate::Validator;

/// Validates that plural entries contain the correct CLDR-required categories
/// for each target language.
///
/// - Missing required categories → Error
/// - Extra (unnecessary) categories → Warning
pub struct PluralRequirementsValidator;

impl Validator for PluralRequirementsValidator {
    fn id(&self) -> CheckId {
        CheckId::PluralRequirements
    }

    fn default_severity(&self) -> Severity {
        Severity::Error
    }

    fn validate(&self, ctx: &ValidationContext) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();

        let reference = ctx.ref_resources.iter().map(|(f, r)| (&ctx.ref_lang, f, r));
        let translations = ctx
            .lang_resources
            .iter()
            .flat_map(|(lang, files)| files.iter().map(move |(f, r)| (lang, f, r)));

        for (lang, file_name, resource) in reference.chain(translations) {
            let format = resource.metadata.source_format;
            let Some(required) = required_forms(format, lang) else {
                continue; // Unknown language, skip
            };
            for (key, entry) in &resource.entries {
                let plurals: Vec<&PluralSet> = match &entry.value {
                    EntryValue::Plural(plural) => vec![plural],
                    EntryValue::MultiVariablePlural(text) => {
                        text.variables.values().map(|v| &v.plural_set).collect()
                    }
                    _ => Vec::new(),
                };
                for plural in plurals {
                    check_plural(plural, &required, lang, file_name, key, &mut diagnostics);
                }
                for text in entry.value.texts() {
                    let problem = match format {
                        FormatId::PhpLaravel => lost_choices(text, lang),
                        _ => lost_icu_forms(text, lang),
                    };
                    if let Some(problem) = problem {
                        diagnostics.push(
                            Diagnostic::error(CheckId::PluralRequirements, lang, problem)
                                .with_file(file_name)
                                .with_key(key),
                        );
                    }
                }
            }
        }

        diagnostics
    }
}

/// Languages in which a noun stays the same after any number: "1 dosya, 5 dosya"
const SAME_AFTER_NUMBERS: [&str; 11] = [
    "az", "fa", "hu", "ka", "kk", "ky", "mn", "tk", "tr", "ug", "uz",
];

/// The forms that are missing in a message such as
/// `{count, plural, one {# file} other {# files}}`. A message without a form
/// uses `other` for it.
fn lost_icu_forms(text: &str, lang: &str) -> Option<String> {
    // A count is a whole number, and `other` is there for all of them.
    let mut required: Vec<&str> = (0..=200).map_while(|n| plural_form(lang, n)).collect();
    required.push("other");
    required.sort_unstable();
    required.dedup();
    if SAME_AFTER_NUMBERS.contains(&lang.split('-').next()?) {
        return None;
    }
    let mut missing: Vec<&str> = Vec::new();
    for argument in ICU_ARGUMENT_RE.captures_iter(text) {
        let whole = argument.get(0).expect("whole match");
        if &argument[2] != "plural" {
            continue;
        }
        let end = find_matching_brace(text, whole.start())?;
        // Each message follows its selector: ` one {...} other {...}`
        let mut selectors = Vec::new();
        let mut position = whole.end();
        while let Some(open) = text[position..end].find('{').map(|i| position + i) {
            selectors.extend(text[position..open].split_whitespace().last());
            position = find_matching_brace(text, open)? + 1;
        }
        // `=1` stands for `one` where that is only for 1.
        let numbers = selectors
            .iter()
            .filter_map(|s| s.strip_prefix('=')?.parse().ok());
        let numbers: Vec<u64> = numbers.collect();
        let is_covered = |form: &str| {
            let mut of_form = (0..=200)
                .filter(|n| plural_form(lang, *n) == Some(form))
                .peekable();
            of_form.peek().is_some() && of_form.all(|n| numbers.contains(&n))
        };
        let names = required.iter().copied();
        missing.extend(names.filter(|name| !selectors.contains(name) && !is_covered(name)));
    }
    let missing: Vec<&str> = cldr_plurals::ALL_SIX
        .iter()
        .map(|form| form.as_str())
        .filter(|name| missing.contains(name))
        .collect();
    let list = missing.join(", ");
    (!missing.is_empty()).then(|| format!("Missing CLDR-required plural forms: {list}"))
}

/// Laravel takes `one|few|many` by position, and the first text if there are not
/// enough. These are the languages for which it counts like gettext.
const LARAVEL_LIKE_GETTEXT: [&str; 21] = [
    "ar", "be", "bs", "cs", "de", "en", "es", "fr", "hr", "it", "lt", "lv", "mt", "nl", "pl", "pt",
    "ro", "ru", "sk", "sl", "uk",
];

fn lost_choices(text: &str, lang: &str) -> Option<String> {
    let language = lang.split('-').next()?;
    let choices: Vec<&str> = text.split('|').collect();
    // `{0} none|[1,19] some` says itself what each text is for.
    let has_numbers = choices
        .iter()
        .any(|c| c.trim_start().starts_with(['{', '[']));
    if choices.len() < 2 || has_numbers || !LARAVEL_LIKE_GETTEXT.contains(&language) {
        return None;
    }
    let needed = numbered_plural_forms(FormatId::Po, language)?.len();
    let found = choices.len();
    (found < needed).then(|| format!("Missing plural forms: {found} of {needed}, separated by |"))
}

/// The forms a language needs. gettext and Qt only have forms for whole numbers,
/// and Qt has fewer than CLDR for some languages.
fn required_forms(format: FormatId, lang: &str) -> Option<Vec<PluralCategory>> {
    let Some(names) = numbered_plural_forms(format, lang) else {
        return cldr_plurals::lookup(lang).map(<[_]>::to_vec);
    };
    let all = cldr_plurals::ALL_SIX.iter();
    Some(
        all.filter(|c| names.contains(&c.as_str()))
            .copied()
            .collect(),
    )
}

/// Check a single plural entry against CLDR requirements for its language.
fn check_plural(
    plural: &PluralSet,
    required: &[PluralCategory],
    language: &str,
    file_name: &str,
    key: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let present = present_categories(plural);
    // Not translated, which the check for empty values tells
    if present.is_empty() {
        return;
    }

    // Missing required categories → Error
    let missing: Vec<_> = required
        .iter()
        .filter(|cat| !present.contains(cat))
        .collect();

    if !missing.is_empty() {
        let missing_str: Vec<_> = missing.iter().map(|c| c.as_str()).collect();
        let required_str: Vec<_> = required.iter().map(|c| c.as_str()).collect();
        let present_str: Vec<_> = present.iter().map(|c| c.as_str()).collect();
        diagnostics.push(
            Diagnostic::error(
                CheckId::PluralRequirements,
                language,
                format!(
                    "Missing CLDR-required plural forms: {}",
                    missing_str.join(", ")
                ),
            )
            .with_file(file_name)
            .with_key(key)
            .with_expected(required_str.join(", "))
            .with_found(present_str.join(", ")),
        );
    }

    // Extra categories (present but not required) → Warning
    // Every format needs `other`, also where the language does not. A form of the
    // language that gettext or Qt does not tell apart is a copy of another one.
    let in_language = cldr_plurals::lookup(language).unwrap_or(required);
    let extra: Vec<_> = present
        .iter()
        .filter(|cat| !required.contains(cat) && !in_language.contains(cat))
        .filter(|cat| **cat != PluralCategory::Other && !cldr_plurals::is_optional(language, **cat))
        .collect();

    if !extra.is_empty() {
        let extra_str: Vec<_> = extra.iter().map(|c| c.as_str()).collect();
        let required_str: Vec<_> = required.iter().map(|c| c.as_str()).collect();
        let present_str: Vec<_> = present.iter().map(|c| c.as_str()).collect();
        diagnostics.push(
            Diagnostic::warning(
                CheckId::PluralRequirements,
                language,
                format!(
                    "Unnecessary plural forms for this language: {}",
                    extra_str.join(", ")
                ),
            )
            .with_file(file_name)
            .with_key(key)
            .with_expected(required_str.join(", "))
            .with_found(present_str.join(", ")),
        );
    }
}

/// Collect which plural categories have a text.
fn present_categories(plural: &PluralSet) -> Vec<PluralCategory> {
    let forms = [
        plural.zero.as_ref(),
        plural.one.as_ref(),
        plural.two.as_ref(),
        plural.few.as_ref(),
        plural.many.as_ref(),
        Some(&plural.other),
    ];
    cldr_plurals::ALL_SIX
        .iter()
        .zip(forms)
        .filter(|(_, text)| text.is_some_and(|t| !t.is_empty()))
        .map(|(category, _)| *category)
        .collect()
}
