use crate::diagnostic::{CheckId, Diagnostic, Severity};
use crate::discovery::ValidationContext;
use crate::validate::Validator;

pub struct ExtraKeysValidator;

impl Validator for ExtraKeysValidator {
    fn id(&self) -> CheckId {
        CheckId::ExtraKeys
    }

    fn default_severity(&self) -> Severity {
        Severity::Error
    }

    fn validate(&self, ctx: &ValidationContext) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();

        for (lang, lang_files) in &ctx.lang_resources {
            for (file_name, lang_resource) in lang_files {
                let ref_resource = ctx.ref_resources.get(file_name);

                for lang_key in lang_resource.entries.keys() {
                    // Without a reference, the whole file is only in the translation.
                    if !ref_resource.is_some_and(|r| r.entries.contains_key(lang_key)) {
                        diagnostics.push(
                            Diagnostic::error(
                                CheckId::ExtraKeys,
                                lang,
                                format!(
                                    "Key \"{lang_key}\" exists in translation but not in reference"
                                ),
                            )
                            .with_file(file_name)
                            .with_key(lang_key),
                        );
                    }
                }
            }
        }

        diagnostics
    }
}
