//! The texts of one file, in all languages that it has, the way the checks need
//! them: what a format or a platform does in a way of its own is evened out here.

use std::collections::{HashMap, HashSet};

use crate::locale;
use i18n_convert::formats::{FormatEntry, ParseError};
use i18n_convert::ir::{
    EntryValue, FormatExtension, FormatId, I18nEntry, I18nResource, PluralSet, ResourceMetadata,
};

pub struct FileTexts {
    /// The source texts, in formats that keep them beside the translation.
    pub source: Option<I18nResource>,
    pub source_locale: Option<String>,
    /// Each with the language the file names for it.
    pub translations: Vec<(Option<String>, I18nResource)>,
}

/// Read a file. `reference` is the language that the user named for it.
pub fn load(
    format: &FormatEntry,
    content: &[u8],
    path: &str,
    reference: Option<&str>,
) -> Result<FileTexts, ParseError> {
    let even_out = |mut resource: I18nResource| {
        // Texts that gettext and Qt keep although the app no longer has them
        resource.entries.retain(|_, entry| !entry.obsolete);
        if path.split('/').any(|folder| folder == "_locales") {
            only_messages(&mut resource);
        }
        if resource.metadata.source_format == FormatId::Markdown {
            number_sections(&mut resource);
        }
        group_plural_forms(&mut resource);
        resource
    };
    let mut first = even_out(format.parser.parse(content)?);
    let source_locale = first.metadata.source_locale.clone();
    let own = first.metadata.locale.clone().filter(|l| !l.is_empty());
    let is_catalog = first.metadata.source_format == FormatId::Xcstrings;

    // Another language of a catalog can be the reference as well.
    let other = reference.and_then(|reference| {
        let mut others = first.metadata.other_locales.iter();
        others
            .find(|locale| locale::fuzzy_eq(locale, reference))
            .cloned()
    });
    let mut locales = first.metadata.other_locales.clone();
    if let (true, Some(other)) = (is_catalog, &other) {
        locales.retain(|locale| locale != other);
        locales.extend(source_locale.clone());
        first = even_out(format.parser.parse_locale(content, other)?);
        first.entries.retain(|_, entry| !is_absent(entry));
    }

    let mut translations = Vec::new();
    for locale in locales {
        let mut resource = even_out(format.parser.parse_locale(content, &locale)?);
        resource.entries.retain(|_, entry| !is_absent(entry));
        translations.push((Some(locale), resource));
    }
    // A catalog is read in its source language, any other file in its own.
    if is_catalog {
        return Ok(FileTexts {
            source: Some(first),
            source_locale: other.or(source_locale),
            translations,
        });
    }
    let source = format
        .parser
        .capabilities()
        .source_string
        .then(|| source_texts(&first));
    translations.insert(0, (own, first));
    Ok(FileTexts {
        source,
        source_locale,
        translations,
    })
}

/// A catalog entry without a text in the language that was read.
fn is_absent(entry: &I18nEntry) -> bool {
    matches!(&entry.format_ext, Some(FormatExtension::Xcstrings(ext)) if ext.absent)
        && entry.translatable != Some(false)
}

/// The source texts of a file that has them beside the translations.
fn source_texts(resource: &I18nResource) -> I18nResource {
    let entry = |entry: &I18nEntry| {
        let source = entry.source.clone().unwrap_or_default();
        let value = match entry.properties.get("msgid_plural") {
            Some(plural) => EntryValue::Array(vec![source, plural.clone()]),
            None => EntryValue::Simple(source),
        };
        I18nEntry {
            key: entry.key.clone(),
            value,
            translatable: entry.translatable,
            ..Default::default()
        }
    };
    I18nResource {
        metadata: ResourceMetadata {
            source_format: resource.metadata.source_format,
            ..Default::default()
        },
        entries: resource
            .entries
            .iter()
            .map(|(key, e)| (key.clone(), entry(e)))
            .collect(),
    }
}

/// Browser extensions keep notes for translators beside each `message`.
fn only_messages(resource: &mut I18nResource) {
    let entries = std::mem::take(&mut resource.entries).into_iter();
    resource.entries = entries
        .filter_map(|(key, mut entry)| {
            entry.key = key.strip_suffix(".message")?.to_string();
            Some((entry.key.clone(), entry))
        })
        .collect();
}

/// The converter names a section of a document after its heading, which is
/// another one in every language. Its position is the same.
fn number_sections(resource: &mut I18nResource) {
    let entries = std::mem::take(&mut resource.entries)
        .into_values()
        .enumerate();
    resource.entries = entries
        .map(|(i, mut entry)| {
            entry.key = format!("section {}", i + 1);
            (entry.key.clone(), entry)
        })
        .collect();
}

const PLURAL_FORMS: [&str; 6] = ["zero", "one", "two", "few", "many", "other"];

/// go-i18n, Hugo and Shopify write a plural as a group: `files.one`, `files.other`.
fn group_plural_forms(resource: &mut I18nResource) {
    let mut forms: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut other_groups: HashSet<&str> = HashSet::new();
    for (key, entry) in &resource.entries {
        for (dot, _) in key.match_indices('.') {
            let (group, name) = (&key[..dot], &key[dot + 1..]);
            let is_text = matches!(entry.value, EntryValue::Simple(_));
            if is_text && PLURAL_FORMS.contains(&name) {
                forms.entry(group).or_default().push(name);
            } else {
                other_groups.insert(group);
            }
        }
    }
    let plurals: HashSet<String> = forms
        .into_iter()
        .filter(|(group, names)| names.contains(&"other") && !other_groups.contains(group))
        .map(|(group, _)| group.to_string())
        .collect();
    if plurals.is_empty() {
        return;
    }
    let all = std::mem::take(&mut resource.entries);
    let entries = &mut resource.entries;
    for (key, entry) in all {
        let form = key
            .rsplit_once('.')
            .filter(|(group, _)| plurals.contains(*group));
        let (Some((group, name)), EntryValue::Simple(text)) = (form, &entry.value) else {
            entries.insert(key, entry);
            continue;
        };
        let plural = entries
            .entry(group.to_string())
            .or_insert_with(|| I18nEntry {
                key: group.to_string(),
                value: EntryValue::Plural(PluralSet::default()),
                ..Default::default()
            });
        if let EntryValue::Plural(set) = &mut plural.value {
            let text = text.clone();
            match name {
                "zero" => set.zero = Some(text),
                "one" => set.one = Some(text),
                "two" => set.two = Some(text),
                "few" => set.few = Some(text),
                "many" => set.many = Some(text),
                _ => set.other = text,
            }
        }
    }
}
