use i18n_convert::ir::{EntryValue, FormatId};

use crate::cldr_plurals::{self, PluralCategory};
use crate::diagnostic::{CheckId, Diagnostic, Severity};
use crate::discovery::ValidationContext;
use crate::validate::Validator;

pub struct PluralStructureValidator;

impl Validator for PluralStructureValidator {
    fn id(&self) -> CheckId {
        CheckId::PluralStructure
    }

    fn default_severity(&self) -> Severity {
        Severity::Error
    }

    fn validate(&self, ctx: &ValidationContext) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();

        for (file_name, ref_resource) in &ctx.ref_resources {
            for (key, ref_entry) in &ref_resource.entries {
                let ref_plural = match &ref_entry.value {
                    EntryValue::Plural(p) => p,
                    _ => continue,
                };

                for (lang, lang_files) in &ctx.lang_resources {
                    // Japanese has no form for one thing, so it is not missing.
                    let forms_of_lang = cldr_plurals::lookup(lang);
                    if let Some(lang_resource) = lang_files.get(file_name) {
                        if let Some(lang_entry) = lang_resource.entries.get(key) {
                            match &lang_entry.value {
                                // Not translated, which the check for empty values tells
                                value @ EntryValue::Plural(_) if value.is_empty() => {}
                                EntryValue::Plural(lang_plural) => {
                                    // Check that `other` is non-empty
                                    if lang_plural.other.is_empty() {
                                        diagnostics.push(
                                            Diagnostic::error(
                                                CheckId::PluralStructure,
                                                lang,
                                                "Plural form \"other\" is empty (required)",
                                            )
                                            .with_file(file_name)
                                            .with_key(key),
                                        );
                                    }

                                    // Check for missing plural forms that exist in reference
                                    let missing_forms: Vec<&str> = [
                                        (PluralCategory::One, &ref_plural.one, &lang_plural.one),
                                        (PluralCategory::Zero, &ref_plural.zero, &lang_plural.zero),
                                        (PluralCategory::Two, &ref_plural.two, &lang_plural.two),
                                        (PluralCategory::Few, &ref_plural.few, &lang_plural.few),
                                        (PluralCategory::Many, &ref_plural.many, &lang_plural.many),
                                    ]
                                    .into_iter()
                                    .filter(|(form, reference, translation)| {
                                        reference.is_some()
                                            && translation.is_none()
                                            && forms_of_lang.is_none_or(|f| f.contains(form))
                                    })
                                    .map(|(form, _, _)| form.as_str())
                                    .collect();

                                    if !missing_forms.is_empty() {
                                        diagnostics.push(
                                            Diagnostic::error(
                                                CheckId::PluralStructure,
                                                lang,
                                                format!(
                                                    "Missing plural forms: {}",
                                                    missing_forms.join(", ")
                                                ),
                                            )
                                            .with_file(file_name)
                                            .with_key(key),
                                        );
                                    }
                                }
                                EntryValue::MultiVariablePlural(_) => {}
                                // With a single form there is nothing to choose,
                                // unless plurals are a kind of their own.
                                _ if forms_of_lang.is_some_and(|f| f.len() == 1)
                                    && !matches!(
                                        lang_resource.metadata.source_format,
                                        FormatId::AndroidXml | FormatId::Stringsdict
                                    ) => {}
                                _ => {
                                    // Reference is plural but translation is not
                                    diagnostics.push(
                                        Diagnostic::error(
                                            CheckId::PluralStructure,
                                            lang,
                                            "Expected plural value but found non-plural",
                                        )
                                        .with_file(file_name)
                                        .with_key(key),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }

        diagnostics
    }
}
