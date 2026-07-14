use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::diagnostic::{CheckId, Diagnostic, Severity};
use crate::discovery::ValidationContext;
use crate::validate::Validator;

// Pre-compiled placeholder regex patterns
static SIMPLE_BRACE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{([a-zA-Z_][a-zA-Z0-9_]*)\}").unwrap());
static ICU_ARGUMENT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\{([a-zA-Z_][a-zA-Z0-9_]*)\s*,\s*(plural|select|selectordinal)\s*,").unwrap()
});
static HBS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{([a-zA-Z_][a-zA-Z0-9_]*)\}\}").unwrap());
static PRINTF_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"%(\d+\$)?[sdfo]").unwrap());
static RUBY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"%\{([a-zA-Z_][a-zA-Z0-9_]*)\}").unwrap());
static LARAVEL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[^a-zA-Z0-9_]):([a-zA-Z_][a-zA-Z0-9_]*)").unwrap());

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
            for (key, ref_entry) in &ref_resource.entries {
                // Get reference placeholders
                let ref_placeholders = extract_placeholder_names(ref_entry);
                if ref_placeholders.is_empty() {
                    continue;
                }

                for (lang, lang_files) in &ctx.lang_resources {
                    if let Some(lang_resource) = lang_files.get(file_name) {
                        if let Some(lang_entry) = lang_resource.entries.get(key) {
                            let lang_placeholders = extract_placeholder_names(lang_entry);

                            // Check for missing placeholders
                            let missing: Vec<&String> = ref_placeholders
                                .iter()
                                .filter(|p| !lang_placeholders.contains(*p))
                                .collect();

                            // Check for extra placeholders
                            let extra: Vec<&String> = lang_placeholders
                                .iter()
                                .filter(|p| !ref_placeholders.contains(*p))
                                .collect();

                            if !missing.is_empty() || !extra.is_empty() {
                                let mut parts = Vec::new();
                                if !missing.is_empty() {
                                    parts.push(format!(
                                        "missing: {}",
                                        missing
                                            .iter()
                                            .map(|p| format!("{{{p}}}"))
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    ));
                                }
                                if !extra.is_empty() {
                                    parts.push(format!(
                                        "extra: {}",
                                        extra
                                            .iter()
                                            .map(|p| format!("{{{p}}}"))
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    ));
                                }

                                diagnostics.push(
                                    Diagnostic::error(
                                        CheckId::Placeholders,
                                        lang,
                                        format!("Placeholder mismatch: {}", parts.join("; ")),
                                    )
                                    .with_file(file_name)
                                    .with_key(key)
                                    .with_expected(format_set(&ref_placeholders))
                                    .with_found(format_set(&lang_placeholders)),
                                );
                            }
                        }
                    }
                }
            }
        }

        diagnostics
    }
}

fn extract_placeholder_names(entry: &i18n_convert::ir::I18nEntry) -> HashSet<String> {
    // First try IR-provided placeholders
    if !entry.placeholders.is_empty() {
        return entry.placeholders.iter().map(|p| p.name.clone()).collect();
    }

    // Fall back to regex extraction from the value text
    let text = extract_text_from_value(&entry.value);
    extract_placeholders_from_text(&text)
}

fn extract_text_from_value(value: &i18n_convert::ir::EntryValue) -> String {
    match value {
        i18n_convert::ir::EntryValue::Simple(s) => s.clone(),
        i18n_convert::ir::EntryValue::Plural(p) => {
            // Combine all plural forms
            let mut parts = vec![p.other.clone()];
            if let Some(ref v) = p.one {
                parts.push(v.clone());
            }
            if let Some(ref v) = p.zero {
                parts.push(v.clone());
            }
            if let Some(ref v) = p.two {
                parts.push(v.clone());
            }
            if let Some(ref v) = p.few {
                parts.push(v.clone());
            }
            if let Some(ref v) = p.many {
                parts.push(v.clone());
            }
            parts.join(" ")
        }
        i18n_convert::ir::EntryValue::Array(arr) => arr.join(" "),
        i18n_convert::ir::EntryValue::Select(sel) => {
            sel.cases.values().cloned().collect::<Vec<_>>().join(" ")
        }
        i18n_convert::ir::EntryValue::MultiVariablePlural(mvp) => mvp.pattern.clone(),
    }
}

fn extract_placeholders_from_text(text: &str) -> HashSet<String> {
    let mut result = HashSet::new();

    // Extract ICU argument variables and recursively inspect the message inside
    // each case. The case braces themselves contain translatable text, not
    // placeholders: `one {credit}` must yield only `count`, not `credit`.
    let icu_spans = extract_icu_arguments(text, &mut result);

    // {name} - simple ICU style. Ignore matches inside a plural/select argument,
    // where braces also delimit case messages.
    for cap in SIMPLE_BRACE_RE.captures_iter(text) {
        let Some(full_match) = cap.get(0) else {
            continue;
        };
        if !position_is_in_spans(full_match.start(), &icu_spans) {
            result.insert(cap[1].to_string());
        }
    }

    // {{name}} - Handlebars / i18next style
    for cap in HBS_RE.captures_iter(text) {
        result.insert(cap[1].to_string());
    }

    // %s, %d - printf positional
    for cap in PRINTF_RE.captures_iter(text) {
        result.insert(cap[0].to_string());
    }

    // %{name} - Ruby style
    for cap in RUBY_RE.captures_iter(text) {
        result.insert(cap[1].to_string());
    }

    // :name - Laravel style
    // Only use laravel style if the text doesn't look like it has other placeholder styles
    if result.is_empty() {
        for cap in LARAVEL_RE.captures_iter(text) {
            result.insert(cap[1].to_string());
        }
    }

    result
}

fn extract_icu_arguments(text: &str, result: &mut HashSet<String>) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut search_start = 0;

    while search_start < text.len() {
        let Some(captures) = ICU_ARGUMENT_RE.captures(&text[search_start..]) else {
            break;
        };
        let full_match = captures.get(0).expect("ICU regex always has a full match");
        let argument_start = search_start + full_match.start();
        let header_end = search_start + full_match.end();

        let Some(argument_end) = find_matching_brace(text, argument_start) else {
            search_start = argument_start + 1;
            continue;
        };

        result.insert(captures[1].to_string());
        extract_icu_case_placeholders(&text[header_end..argument_end], result);
        spans.push((argument_start, argument_end + 1));
        search_start = argument_end + 1;
    }

    spans
}

fn extract_icu_case_placeholders(body: &str, result: &mut HashSet<String>) {
    let mut cursor = 0;

    while cursor < body.len() {
        let Some(relative_open) = body[cursor..].find('{') else {
            break;
        };
        let open = cursor + relative_open;
        let Some(close) = find_matching_brace(body, open) else {
            break;
        };

        result.extend(extract_placeholders_from_text(&body[open + 1..close]));
        cursor = close + 1;
    }
}

fn find_matching_brace(text: &str, open: usize) -> Option<usize> {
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

fn position_is_in_spans(position: usize, spans: &[(usize, usize)]) -> bool {
    spans
        .iter()
        .any(|(start, end)| position >= *start && position < *end)
}

fn format_set(set: &HashSet<String>) -> String {
    let mut items: Vec<&String> = set.iter().collect();
    items.sort();
    items
        .iter()
        .map(|s| format!("{{{s}}}"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::extract_placeholders_from_text;
    use std::collections::HashSet;

    fn names(items: &[&str]) -> HashSet<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    #[test]
    fn icu_case_text_is_not_a_placeholder() {
        assert_eq!(
            extract_placeholders_from_text("{count, plural, one {credit} other {credits}}"),
            names(&["count"])
        );
        assert_eq!(
            extract_placeholders_from_text(
                "{count, plural, one {кредит} few {кредити} other {кредитів}}"
            ),
            names(&["count"])
        );
    }

    #[test]
    fn icu_case_keeps_real_nested_placeholders() {
        assert_eq!(
            extract_placeholders_from_text(
                "{count, plural, one {One file for {name}} other {# files for {name}}}"
            ),
            names(&["count", "name"])
        );
    }

    #[test]
    fn time_patterns_are_not_laravel_placeholders() {
        assert!(extract_placeholders_from_text("MMM d, yyyy 'at' h:mm a").is_empty());
        assert_eq!(
            extract_placeholders_from_text("Hello :name"),
            names(&["name"])
        );
    }
}
