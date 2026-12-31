use i18n_convert::ir::{EntryValue, FormatExtension, FormatId, I18nEntry, I18nResource};

use crate::diagnostic::{CheckId, Diagnostic, Severity};
use crate::discovery::ValidationContext;
use crate::locale;
use crate::validate::Validator;

pub struct MissingKeysValidator;

impl Validator for MissingKeysValidator {
    fn id(&self) -> CheckId {
        CheckId::MissingKeys
    }

    fn default_severity(&self) -> Severity {
        Severity::Error
    }

    fn validate(&self, ctx: &ValidationContext) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();

        for (file_name, ref_resource) in &ctx.ref_resources {
            for (lang, lang_files) in &ctx.lang_resources {
                // A file that a language should have and does not is there
                // without entries. Other files are none of its business.
                let Some(lang_resource) = lang_files.get(file_name) else {
                    continue;
                };
                for (ref_key, ref_entry) in &ref_resource.entries {
                    if ref_entry.translatable == Some(false)
                        || ref_entry.only_refers()
                        || is_left_out(ref_resource, ref_entry)
                        || is_inherited(ctx, file_name, lang, ref_key)
                    {
                        continue;
                    }
                    let missing = match lang_resource.entries.get(ref_key) {
                        None => vec![ref_key.clone()],
                        Some(entry) => match (&ref_entry.value, &entry.value) {
                            (EntryValue::Array(all), EntryValue::Array(texts))
                                if !texts.is_empty() =>
                            {
                                let items = texts.len()..all.len();
                                items.map(|i| format!("{ref_key}[{i}]")).collect()
                            }
                            _ => continue,
                        },
                    };
                    for key in missing {
                        let message = format!("Key \"{key}\" missing in translation");
                        diagnostics.push(
                            Diagnostic::error(CheckId::MissingKeys, lang, message)
                                .with_file(file_name)
                                .with_key(&key),
                        );
                    }
                }
            }
        }

        diagnostics
    }
}

/// Whether the project tells Android Studio not to ask for this translation.
fn is_left_out(resource: &I18nResource, entry: &I18nEntry) -> bool {
    let own = match &entry.format_ext {
        Some(FormatExtension::AndroidXml(ext)) => ext.tools_ignore.as_ref(),
        _ => None,
    };
    let of_file = resource.metadata.properties.get("tools:ignore");
    let mut checks = own.into_iter().chain(of_file);
    checks.any(|checks| checks.contains("MissingTranslation"))
}

/// On these platforms `pt-BR` takes what it lacks from `pt`, and British English
/// from the reference. Elsewhere the app shows the key.
fn is_inherited(ctx: &ValidationContext, file_name: &str, lang: &str, key: &str) -> bool {
    let falls_back = matches!(
        ctx.ref_resources[file_name].metadata.source_format,
        FormatId::AndroidXml | FormatId::JavaProperties | FormatId::Resx | FormatId::Arb
    );
    falls_back
        && locale::parents(lang).any(|parent| {
            let files = ctx.lang_resources.get(parent);
            locale::fuzzy_eq(parent, &ctx.ref_lang)
                || files
                    .and_then(|f| f.get(file_name))
                    .is_some_and(|r| r.entries.contains_key(key))
        })
}
