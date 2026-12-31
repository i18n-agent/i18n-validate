use std::collections::BTreeMap;
use std::sync::LazyLock;

use i18n_convert::ir::{EntryValue, FormatId, I18nEntry, MultiVariablePlural};
use regex::{Captures, Regex};

use crate::diagnostic::{CheckId, Diagnostic, Severity};
use crate::discovery::ValidationContext;
use crate::validate::Validator;

/// The placeholders of a text: what identifies each one, and how it is written.
/// `%s` and `%1$s` are the same one, `{name}` and `{{name}}` are not.
type Placeholders = BTreeMap<String, String>;

/// `{{name}}`, `{{ name }}`, `{{- name}}`, `{{.Name}}`, `{{value, number}}`
static DOUBLE_BRACE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{-?\s*([.\w][\w.\[\]-]*)\s*(?:[,|][^{}]*)?\}\}").unwrap());
/// `{name}`, `{0}`, `{}`, `{0:N2}`, `{price, number, percent}`, `%{name}`
static BRACE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(%?)\{\s*(\w[\w.\[\]]*)?\s*(?:![rsa])?(?:[,:][^{}]*)?\}").unwrap()
});
pub(crate) static ICU_ARGUMENT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\{\s*([a-zA-Z_][a-zA-Z0-9_]*)\s*,\s*(plural|select|selectordinal)\s*,").unwrap()
});
/// `%(name)s` in Python, `%<name>d` in Ruby, `$name$` in browser extensions,
/// `%#@name@` and `%arg` in the plural texts of Apple
static NAMED_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"%\([\w.]+\)[a-zA-Z]|%<\w+>[-+0-9.]*[a-zA-Z]|\$[a-zA-Z_][a-zA-Z0-9_@]*\$",
        r"|%(?:\d+\$)?(#@\w+@)|%arg\b"
    ))
    .unwrap()
});
/// `%name%` in Symfony and Nette
static PERCENT_NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"%([a-zA-Z_][a-zA-Z0-9_.-]*[a-zA-Z0-9_])%").unwrap());
/// A printf conversion. The rare ones have to end a word and a flag needs a
/// width: "100%ige" and "50%-os" are German and Hungarian, not `%i` and `%-o`.
static PRINTF_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"%(?:(\d+)\$)?(?:[+,]|[-+0#',]*[1-9]\d*)?(?:\.(?:\d+|\*))?(?:hh?|ll?|[qLztj])?",
        r"(?:([dsf@])|([iuoxXeEgGcaA])(?-u:\b))"
    ))
    .unwrap()
});
/// `%1`, `%L2` and `%n` in Qt
static QT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"%L?(\d{1,2}|n)").unwrap());
/// `:name` in Laravel, and with a colon behind it an emoji or the end of a clause
static LARAVEL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[^a-zA-Z0-9_:]):([a-zA-Z_][a-zA-Z0-9_]*)(:?)").unwrap());
/// What dates have and printf does not: `%Y`, `%-m`, `%B`
static DATE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"%-?[bBmyYHIMpP]").unwrap());

pub struct PlaceholdersValidator;

impl Validator for PlaceholdersValidator {
    fn id(&self) -> CheckId {
        CheckId::Placeholders
    }

    fn default_severity(&self) -> Severity {
        Severity::Error
    }

    fn validate(&self, ctx: &ValidationContext) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();

        for (file_name, ref_resource) in &ctx.ref_resources {
            let format = ref_resource.metadata.source_format;
            // The braces in a document are code.
            if format == FormatId::Markdown {
                continue;
            }
            for (key, ref_entry) in &ref_resource.entries {
                let reference = placeholders_of(ref_entry, format);

                for (lang, lang_files) in &ctx.lang_resources {
                    let Some(entry) = lang_files.get(file_name).and_then(|r| r.entries.get(key))
                    else {
                        continue;
                    };
                    // A text beside its source that is not translated yet
                    if entry.source.is_some() && entry.value.is_empty() {
                        continue;
                    }
                    let translation = placeholders_of(entry, format);
                    // "'{'" is how ICU writes a brace that is one.
                    let is_quoted = |entry: &I18nEntry| {
                        let mut texts = entry.value.texts().into_iter();
                        texts.any(|text| text.contains("'{'") || text.contains("'}'"))
                    };
                    let (reference, translation) = match is_quoted(ref_entry) || is_quoted(entry) {
                        true => (unquoted(ref_entry, format), unquoted(entry, format)),
                        false => (reference.clone(), translation),
                    };
                    if let Some(message) = mismatch(&reference, &translation, ref_entry, format) {
                        diagnostics.push(
                            Diagnostic::error(CheckId::Placeholders, lang, message)
                                .with_file(file_name)
                                .with_key(key)
                                .with_expected(list(reference.values()))
                                .with_found(list(translation.values())),
                        );
                    }
                }
            }
        }

        diagnostics
    }
}

/// The placeholders of an ICU message without what is in quotes
fn unquoted(entry: &I18nEntry, format: FormatId) -> Placeholders {
    static QUOTED_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"'[{}][^']*'").unwrap());
    let mut entry = entry.clone();
    for text in entry.value.texts_mut() {
        *text = QUOTED_RE.replace_all(text, "").into_owned();
    }
    placeholders_of(&entry, format)
}

/// What is wrong with the placeholders of a translation, if anything.
fn mismatch(
    reference: &Placeholders,
    translation: &Placeholders,
    ref_entry: &I18nEntry,
    format: FormatId,
) -> Option<String> {
    // Rails needs the percent sign of `%{name}`. The other way round it can be a
    // Turkish percentage: `%{share}` for `{share}%`.
    let lost_percent = |key: &str, written: &str| {
        written.starts_with("%{") && translation.get(key).is_some_and(|t| !t.starts_with("%{"))
    };
    let missing = reference
        .iter()
        .filter(|(key, written)| !translation.contains_key(*key) || lost_percent(key, written))
        .map(|(_, written)| written);
    let extra = translation
        .iter()
        .filter(|(key, _)| {
            !reference.contains_key(*key)
                || reference
                    .get(*key)
                    .is_some_and(|written| lost_percent(key, written))
        })
        .map(|(_, written)| written);
    // Outside of Laravel's own files, a colon before a word is one only if the
    // reference has such placeholders too.
    let is_laravel = format == FormatId::PhpLaravel || reference.keys().any(|k| k.starts_with(':'));
    let extra = extra.filter(|written| is_laravel || !written.starts_with(':'));
    let missing = list(missing);
    let mut extra = list(extra);
    // Where the reference is only a name, such as `home.title`, it says nothing
    // about the placeholders of the text.
    if reference.is_empty() && is_name(ref_entry) {
        extra.clear();
    }
    let parts: Vec<String> = [("missing", missing), ("extra", extra)]
        .into_iter()
        .filter(|(_, placeholders)| !placeholders.is_empty())
        .map(|(kind, placeholders)| format!("{kind}: {placeholders}"))
        .collect();
    (!parts.is_empty()).then(|| format!("Placeholder mismatch: {}", parts.join("; ")))
}

fn is_name(entry: &I18nEntry) -> bool {
    matches!(&entry.value, EntryValue::Simple(text) if text.is_empty()
        || *text == entry.key && !text.contains(char::is_whitespace))
}

fn list<'a>(placeholders: impl Iterator<Item = &'a String>) -> String {
    placeholders.cloned().collect::<Vec<_>>().join(", ")
}

/// The placeholders of all texts of an entry: its plural forms, its variables
/// and the variants for single devices.
fn placeholders_of(entry: &I18nEntry, format: FormatId) -> Placeholders {
    let variants = entry.device_variants.iter().flat_map(|v| v.values());
    let mut found = Placeholders::new();
    for value in variants.chain([&entry.value]) {
        if let EntryValue::MultiVariablePlural(plural) = value {
            found.extend(placeholders_of_variables(plural, format));
            continue;
        }
        for text in value.texts() {
            found.extend(placeholders_in(text, format));
        }
    }
    found
}

/// `%#@days@` is the number of the variable `days`, which a language without
/// plural forms can write as `%2$lld`.
fn placeholders_of_variables(plural: &MultiVariablePlural, format: FormatId) -> Placeholders {
    let mut found = Placeholders::new();
    let mut names = Vec::new();
    let mut pattern = plural.pattern.clone();
    for (name, variable) in &plural.variables {
        let conversion = variable.format_specifier.as_deref().unwrap_or("d");
        if let Some(number) = variable.arg_num {
            let argument = format!("%{number}${conversion}");
            pattern = pattern.replace(&format!("%#@{name}@"), &argument);
            names.push((argument, format!("%#@{name}@")));
        }
        pattern = pattern.replace(&format!("#@{name}@"), conversion);
        for text in variable.plural_set.texts() {
            // In its own texts the number has no position, or it is `%arg`.
            let text = PRINTF_RE.replace_all(text, |own: &Captures| match own.get(1) {
                Some(_) => own[0].to_string(),
                None => String::new(),
            });
            found.extend(placeholders_in(&text.replace("%arg", ""), format));
        }
    }
    found.extend(placeholders_in(&pattern, format));
    for written in found.values_mut() {
        if let Some((_, name)) = names.iter().find(|(argument, _)| argument == written) {
            written.clone_from(name);
        }
    }
    found
}

fn placeholders_in(text: &str, format: FormatId) -> Placeholders {
    let mut found = Placeholders::new();
    // What is recognized is taken out, so that no later pattern sees it.
    let mut rest = take_icu_arguments(text, format, &mut found);

    take(&mut rest, &DOUBLE_BRACE_RE, |placeholder, _| {
        let written = format!("{{{{{}}}}}", &placeholder[1]);
        found.insert(written.clone(), written);
        true
    });

    let mut position = 0;
    take(&mut rest, &BRACE_RE, |placeholder, _| {
        let name = placeholder.get(2).map(|name| name.as_str().to_string());
        let written = format!("{}{{{}}}", &placeholder[1], name.as_deref().unwrap_or(""));
        // `{}` takes the next value.
        let name = name.unwrap_or_else(|| {
            position += 1;
            (position - 1).to_string()
        });
        found.insert(format!("{{{name}}}"), written);
        true
    });

    take(&mut rest, &PERCENT_NAME_RE, |placeholder, after| {
        // "%dh%dm" are two conversions with a letter in between.
        let is_printf = after.starts_with(['d', 's', 'f', '@', '.', '('])
            || after.starts_with(|c: char| c.is_ascii_digit())
            || PRINTF_RE
                .find(&placeholder[0])
                .is_some_and(|m| m.end() + 1 == placeholder[0].len());
        if !is_printf {
            found.insert(placeholder[0].to_string(), placeholder[0].to_string());
        }
        !is_printf
    });

    // `%%` is a percent sign.
    rest = rest.replace("%%", "  ");

    take(&mut rest, &NAMED_RE, |placeholder, _| {
        let written = placeholder[0].to_string();
        let name = placeholder
            .get(1)
            .map_or(written.clone(), |n| format!("%{}", n.as_str()));
        found.insert(name, written);
        true
    });

    if format == FormatId::QtLinguist {
        take(&mut rest, &QT_RE, |placeholder, _| {
            found.insert(format!("%{}", &placeholder[1]), placeholder[0].to_string());
            true
        });
    }

    // A pattern for dates such as "%d. %B %Y" is different in every language.
    let is_date = DATE_RE.is_match(&rest);
    let mut position = 0;
    take(&mut rest, &PRINTF_RE, |placeholder, _| {
        if is_date {
            return true;
        }
        let number = match placeholder.get(1) {
            Some(number) => number.as_str().to_string(),
            None => {
                position += 1;
                position.to_string()
            }
        };
        let conversion = placeholder.get(2).or(placeholder.get(3));
        let kind = match conversion.expect("one of the two").as_str() {
            "i" | "u" => "d",
            "e" | "E" | "g" | "G" => "f",
            kind => kind,
        };
        found.insert(format!("%{number}${kind}"), placeholder[0].to_string());
        true
    });

    // :name - only if the text doesn't look like it has other placeholder styles
    if found.is_empty() {
        for placeholder in LARAVEL_RE.captures_iter(&rest) {
            // ":D" and ":tada:"
            let is_emoji = placeholder[1].len() == 1 || !placeholder[2].is_empty();
            if is_emoji && format != FormatId::PhpLaravel {
                continue;
            }
            let written = format!(":{}", &placeholder[1]);
            // `:Name` is `:name` with a capital letter.
            found.insert(written.to_lowercase(), written);
        }
    }

    found
}

/// Take the matches of a pattern out of the text. `each` gets a match with the
/// text after it and can leave it in.
fn take(rest: &mut String, pattern: &Regex, mut each: impl FnMut(&Captures, &str) -> bool) {
    let mut left = String::with_capacity(rest.len());
    let mut end = 0;
    for captures in pattern.captures_iter(rest) {
        let whole = captures.get(0).expect("whole match");
        if each(&captures, &rest[whole.end()..]) {
            left.push_str(&rest[end..whole.start()]);
            left.push(' ');
            end = whole.end();
        }
    }
    left.push_str(&rest[end..]);
    *rest = left;
}

/// Take out the ICU plural and select arguments with their messages. The braces
/// around a case hold text: `one {credit}` must yield only `count`, not `credit`.
fn take_icu_arguments(text: &str, format: FormatId, found: &mut Placeholders) -> String {
    let mut rest = String::with_capacity(text.len());
    let mut end = 0;

    while let Some(captures) = ICU_ARGUMENT_RE.captures(&text[end..]) {
        let header = captures.get(0).expect("whole match");
        let start = end + header.start();
        let Some(close) = find_matching_brace(text, start) else {
            break;
        };
        let written = format!("{{{}}}", &captures[1]);
        found.insert(written.clone(), written);
        extract_icu_case_placeholders(&text[end + header.end()..close], format, found);
        rest.push_str(&text[end..start]);
        rest.push(' ');
        end = close + 1;
    }

    rest.push_str(&text[end..]);
    rest
}

fn extract_icu_case_placeholders(body: &str, format: FormatId, found: &mut Placeholders) {
    let mut cursor = 0;

    while cursor < body.len() {
        let Some(relative_open) = body[cursor..].find('{') else {
            break;
        };
        let open = cursor + relative_open;
        let Some(close) = find_matching_brace(body, open) else {
            break;
        };

        found.extend(placeholders_in(&body[open + 1..close], format));
        cursor = close + 1;
    }
}

pub(crate) fn find_matching_brace(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;

    for (offset, byte) in text.as_bytes()[open..].iter().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(open + offset);
                }
            }
            _ => {}
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<String> {
        placeholders_in(text, FormatId::JsonStructured)
            .into_values()
            .collect()
    }

    /// The message about a translation of a text, or "" if nothing is wrong.
    fn compare(reference: &str, translation: &str) -> String {
        let ref_entry = I18nEntry {
            value: EntryValue::Simple(reference.into()),
            ..Default::default()
        };
        let json = FormatId::JsonStructured;
        let read = |text| placeholders_in(text, json);
        mismatch(&read(reference), &read(translation), &ref_entry, json)
            .map(|m| m.replace("Placeholder mismatch: ", ""))
            .unwrap_or_default()
    }

    #[test]
    fn icu_case_text_is_not_a_placeholder() {
        assert_eq!(
            found("{count, plural, one {credit} other {credits}}"),
            ["{count}"]
        );
        assert_eq!(
            found("{count, plural, one {кредит} few {кредити} other {кредитів}}"),
            ["{count}"]
        );
    }

    #[test]
    fn icu_case_keeps_real_nested_placeholders() {
        assert_eq!(
            found("{count, plural, one {One file for {name}} other {# files for {name}}}"),
            ["{count}", "{name}"]
        );
    }

    #[test]
    fn time_patterns_are_not_laravel_placeholders() {
        assert!(found("MMM d, yyyy 'at' h:mm a").is_empty());
        assert_eq!(found("Hello :name"), [":name"]);
        assert!(found("Call FString::Format").is_empty());
    }

    #[test]
    fn finds_the_placeholders_of_every_format() {
        for (text, placeholders) in [
            ("Open %@", vec!["%@"]),
            ("%1$@ of %2$lld", vec!["%1$@", "%2$lld"]),
            (
                "%#@files@ in %2$#@folders@",
                vec!["%#@files@", "%2$#@folders@"],
            ),
            ("%arg files", vec!["%arg"]),
            (
                "%s has %d of %.2f, %05d%%",
                vec!["%s", "%d", "%.2f", "%05d"],
            ),
            ("%ds ago", vec!["%d"]),
            ("%dh%dm, %dx%d", vec!["%d", "%d", "%d", "%d"]),
            ("Hello %(name)s", vec!["%(name)s"]),
            (
                "Hello {0}, {1:N2} {2,number,integer}",
                vec!["{0}", "{1}", "{2}"],
            ),
            ("{} of {}", vec!["{}", "{}"]),
            (
                "{user.name} { x } {price, number, ::currency/EUR}",
                vec!["{price}", "{user.name}", "{x}"],
            ),
            (
                "{{name}} {{ count }} {{.Total}} {{value, number}}",
                vec!["{{.Total}}", "{{count}}", "{{name}}", "{{value}}"],
            ),
            ("Hello %{name}", vec!["%{name}"]),
            ("%status% of %user.name%", vec!["%status%", "%user.name%"]),
            ("%@年%lld月至%lld月、%i件", vec!["%@", "%lld", "%lld", "%i"]),
            ("Start ${applicationName}", vec!["{applicationName}"]),
        ] {
            assert_eq!(found(text), placeholders, "{text}");
        }
        let qt = placeholders_in("%1 of %L2 for %n", FormatId::QtLinguist);
        assert_eq!(qt.into_values().collect::<Vec<_>>(), ["%1", "%L2", "%n"]);
    }

    #[test]
    fn a_percent_sign_in_a_text_is_not_a_placeholder() {
        for text in [
            "50% off",
            "100% sicher, 100%ige Garantie",
            "50%-os kedvezmény, 100%-ban",
            "%50 indirim, %20'si",
            "20 %",
            "100%% cotton",
            "20% bis 30% mehr",
            "10%off",
        ] {
            assert!(found(text).is_empty(), "{text}: {:?}", found(text));
        }
    }

    #[test]
    fn the_order_can_change_and_nothing_else() {
        for (reference, translation, problem) in [
            ("%@ of %@", "%2$@: %1$@", ""),
            ("%d of %s", "%s: %d", "missing: %d, %s; extra: %s, %d"),
            ("%s and %s", "%s", "missing: %s"),
            ("%d files", "%s Dateien", "missing: %d; extra: %s"),
            ("%i files", "%d Dateien", ""),
            ("%.1f km", "%.2f km", ""),
            ("{{name}}", "{name}", "missing: {{name}}; extra: {name}"),
            ("%{name}", "{name}", "missing: %{name}; extra: {name}"),
            ("{share}% off", "%{share} indirim", ""),
            ("Only ${price}", "Nur {price} $", ""),
            (":name", ":Name", ""),
            ("Done", "Fertig %s", "extra: %s"),
        ] {
            assert_eq!(
                compare(reference, translation),
                problem,
                "{reference} / {translation}"
            );
        }
    }
}
