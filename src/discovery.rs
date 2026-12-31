//! Find the translation files of a project and pair each with its reference.
//!
//! Every file that holds translations is either compared, reported as
//! unreadable, or listed in `not_checked`. None is left out without a word.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use glob::Pattern;
use i18n_convert::detect::detect_best;
use i18n_convert::formats::{FormatEntry, FormatRegistry};
use i18n_convert::ir::{FormatExtension, FormatId, I18nResource};
use regex::Regex;

use crate::config::ResolvedConfig;
use crate::diagnostic::{CheckId, Diagnostic};
use crate::layout::Layout;
use crate::locale;
use crate::texts::{load, FileTexts};

/// Holds all parsed resources and metadata needed for validation.
pub struct ValidationContext {
    pub ref_lang: String,
    pub ref_resources: HashMap<String, I18nResource>,
    pub lang_resources: HashMap<String, HashMap<String, I18nResource>>,
    pub parse_failures: Vec<Diagnostic>,
    pub discovered_languages: Vec<String>,
    pub discovered_formats: Vec<String>,
    pub config: ResolvedConfig,
    pub layout: Layout,
    pub ref_file_names: Vec<String>,
    /// Files with translations that could not be compared, and why.
    pub not_checked: Vec<String>,
}

impl ValidationContext {
    /// How many translated files were compared with a reference.
    pub fn compared(&self) -> usize {
        self.lang_resources
            .values()
            .flat_map(|files| files.keys())
            .filter(|name| self.ref_resources.contains_key(*name))
            .count()
    }
}

// ─── Languages in paths ──────────────────────────────────────────────────────

/// A language in a path, relative to the project.
struct Reading {
    /// The path with `*` for the language: `*/app.json`, `app*.json`.
    group: String,
    locale: String,
    /// The folder that has the languages side by side.
    scope: String,
    layout: Layout,
}

/// Every language a path can stand for. `de/user_id.json` is `*/user_id.json` in
/// German or `de/user*.json` in Indonesian: the other files of the project tell.
fn readings(path: &str) -> Vec<Reading> {
    let parts: Vec<&str> = path.split('/').collect();
    let mut found: Vec<Reading> = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let is_file = i + 1 == parts.len();
        let Some((locale, star)) = locale_in(part, is_file) else {
            continue;
        };
        if let Some(same) = found
            .iter_mut()
            .find(|r| locale::fuzzy_eq(&r.locale, &locale))
        {
            // `de/app.de.json` names its language twice.
            same.group = with_part(&same.group, i, &star);
            continue;
        }
        found.push(Reading {
            group: with_part(path, i, &star),
            locale,
            scope: parts[..i].join("/"),
            layout: if is_file {
                Layout::Flat
            } else {
                Layout::Directory
            },
        });
    }
    found
}

/// The language of a folder or file name, and the name with `*` in its place.
fn locale_in(name: &str, is_file: bool) -> Option<(String, String)> {
    if is_file {
        let (before, locale, extension) = locale::split_file_name(name)?;
        // `tsconfig.es.json`, `application-it.properties`
        let is_setting = SETTINGS.contains(&before);
        return (!is_setting).then_some((locale, format!("{before}*{extension}")));
    }
    if name.starts_with("values-") {
        return locale::split_android_folder(name);
    }
    let star = if name.ends_with(".lproj") {
        "*.lproj"
    } else {
        "*"
    };
    Some((locale::extract_from_path(name)?, star.to_string()))
}

/// Files with settings. What follows their name is no language.
const SETTINGS: [&str; 6] = [
    "application",
    "bootstrap",
    "docker-compose",
    "jsconfig",
    "package",
    "tsconfig",
];

/// The group of a file in the folder for no language in particular, which
/// Android and Xcode have: `values/strings.xml`, `Base.lproj/Main.strings`.
fn default_reading(path: &str) -> Option<Reading> {
    let parts: Vec<&str> = path.split('/').collect();
    let folder = |part: &&str| ["values", "Base.lproj"].contains(part);
    let i = parts[..parts.len() - 1].iter().rposition(folder)?;
    let star = parts[i].replace("Base", "*").replace("values", "values*");
    Some(Reading {
        group: with_part(path, i, &star),
        locale: String::new(),
        scope: parts[..i].join("/"),
        layout: Layout::Directory,
    })
}

fn with_part(path: &str, index: usize, part: &str) -> String {
    let mut parts: Vec<&str> = path.split('/').collect();
    parts[index] = part;
    parts.join("/")
}

/// The file of a group that names no language: `values/strings.xml`,
/// `messages.properties`, `Base.lproj/Localizable.strings`.
fn default_path(group: &str) -> String {
    group.replace("*.lproj", "Base.lproj").replace('*', "")
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rfind('.')
        .map(|dot| name[dot..].to_lowercase())
        .unwrap_or_default()
}

// ─── Groups ──────────────────────────────────────────────────────────────────

/// What a file is within its group.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Role {
    /// It names no language, the others are translations of it.
    Template,
    Reference,
    Language(String),
    /// Only its content tells.
    Unknown,
}

/// The files that hold the same texts in different languages.
struct Group {
    scope: String,
    layout: Layout,
    format: String,
    /// The file without a language, with its path.
    template: Option<(String, I18nResource)>,
    /// The file of the reference language, with its path.
    reference: Option<(String, I18nResource)>,
    /// The source texts from all translated files.
    sources: Option<I18nResource>,
    source_locale: Option<String>,
    languages: BTreeMap<String, I18nResource>,
    /// Languages whose file could not be read.
    unreadable: BTreeSet<String>,
}

impl Group {
    fn new(scope: &str, layout: Layout) -> Self {
        Self {
            scope: scope.to_string(),
            layout,
            format: String::new(),
            template: None,
            reference: None,
            sources: None,
            source_locale: None,
            languages: BTreeMap::new(),
            unreadable: BTreeSet::new(),
        }
    }

    fn add(&mut self, path: &str, role: &Role, texts: FileTexts, ref_lang: &str) {
        let has_source = texts.source.is_some();
        if let Some(source) = texts.source {
            self.source_locale = texts.source_locale.or(self.source_locale.take());
            if *role == Role::Template {
                self.template = Some((path.to_string(), source));
                return;
            }
            match &mut self.sources {
                None => self.sources = Some(source),
                Some(sources) => {
                    for (key, entry) in source.entries {
                        sources.entries.entry(key).or_insert(entry);
                    }
                }
            }
        }
        let source_lang = self.source_locale.clone().filter(|_| has_source);
        let is_only = texts.translations.len() == 1;
        for (declared, resource) in texts.translations {
            let locale = match role {
                Role::Template => {
                    self.template = Some((path.to_string(), resource));
                    continue;
                }
                Role::Reference if is_only => ref_lang.to_string(),
                Role::Language(locale) if is_only => locale.clone(),
                _ => match declared {
                    Some(declared) => locale::normalize(&declared),
                    // A file with nothing but source texts is a template.
                    None if resource.entries.values().all(|e| e.value.is_empty()) => continue,
                    None => "und".to_string(),
                },
            };
            if locale::fuzzy_eq(&locale, source_lang.as_deref().unwrap_or(ref_lang)) {
                self.reference = Some((path.to_string(), resource));
            } else {
                self.languages.insert(locale, resource);
            }
        }
    }

    /// The texts to compare the languages with.
    fn take_reference(&mut self) -> Option<I18nResource> {
        let template = self.template.as_ref().map(|(_, r)| r.clone());
        let reference = self.reference.as_ref().map(|(_, r)| r.clone());
        let is_bilingual = self.sources.is_some()
            || template
                .as_ref()
                .is_some_and(|t| has_source_texts(t.metadata.source_format));
        if is_bilingual {
            // Keys and source texts from the template, better texts from the
            // file of the reference language.
            let mut base = template.or(self.sources.take())?;
            for (key, entry) in reference.into_iter().flat_map(|r| r.entries) {
                if let (Some(base), false) = (base.entries.get_mut(&key), entry.value.is_empty()) {
                    base.value = entry.value;
                }
            }
            return Some(base);
        }
        match (template, reference) {
            // On these platforms the file without a language fills the gaps of
            // the others.
            (Some(mut template), Some(reference))
                if matches!(
                    template.metadata.source_format,
                    FormatId::AndroidXml
                        | FormatId::JavaProperties
                        | FormatId::Resx
                        | FormatId::IosStrings
                        | FormatId::Stringsdict
                ) =>
            {
                template.entries.extend(reference.entries);
                Some(template)
            }
            (template, reference) => reference.or(template),
        }
    }

    /// The name of the group in reports.
    fn name(&self, pattern: &str) -> String {
        match (
            self.layout,
            self.reference.as_ref().or(self.template.as_ref()),
        ) {
            (Layout::Directory, _) => {
                let parts = pattern.split('/');
                let named = parts.filter(|p| !["*", "values*", "*.lproj"].contains(p));
                named.collect::<Vec<_>>().join("/")
            }
            // A template with a name of its own, such as `app.pot` for `de.po`
            (Layout::Flat, Some((path, _))) if extension(path) == extension(pattern) => {
                path.clone()
            }
            _ => pattern.to_string(),
        }
    }
}

fn has_source_texts(format: FormatId) -> bool {
    use FormatId::*;
    matches!(
        format,
        Po | Xliff1 | Xliff2 | Tmx | QtLinguist | IspringXliff | CaptivateXml | Xcstrings
    )
}

/// Whether a group is for a special case only, such as `values*-night/strings.xml`.
fn is_android_variant(pattern: &str) -> bool {
    let is_variant = |folder: &str| {
        let is_android = folder.starts_with("values") && folder.contains('*');
        is_android && folder != "values*"
    };
    pattern.split('/').any(is_variant)
}

/// Android puts all files of a folder together, so a text can be in a file of
/// another name in each language.
fn move_android_texts(groups: &mut [(String, Group, Option<I18nResource>)]) {
    let is_android = |group: &Group| group.format == "android-xml";
    let mut homes: HashMap<(String, String), usize> = HashMap::new();
    for (i, (pattern, group, reference)) in groups.iter().enumerate() {
        for key in reference.iter().flat_map(|r| r.entries.keys()) {
            if is_android(group) {
                let place = (parent(pattern).to_string(), key.clone());
                homes.entry(place).or_insert(i);
            }
        }
    }
    let mut moved = Vec::new();
    for (pattern, group, reference) in groups.iter_mut().filter(|(_, g, _)| is_android(g)) {
        let folder = parent(pattern);
        let is_at_home = |key: &String| {
            let reference = reference.as_ref();
            reference.is_some_and(|r| r.entries.contains_key(key))
        };
        for (locale, resource) in &mut group.languages {
            let metadata = resource.metadata.clone();
            resource.entries.retain(|key, entry| {
                let home = homes.get(&(folder.to_string(), key.clone()));
                let home = home.filter(|_| !is_at_home(key));
                if let Some(home) = home {
                    moved.push((*home, locale.clone(), metadata.clone(), entry.clone()));
                }
                home.is_none()
            });
        }
    }
    for (home, locale, metadata, entry) in moved {
        let languages = &mut groups[home].1.languages;
        let resource = languages.entry(locale).or_insert_with(|| I18nResource {
            metadata,
            entries: Default::default(),
        });
        resource.entries.entry(entry.key.clone()).or_insert(entry);
    }
}

// ─── Discovery ───────────────────────────────────────────────────────────────

/// Discover and parse the translation files in a folder, or a single file.
pub fn discover(
    path: &Path,
    config: &ResolvedConfig,
) -> Result<ValidationContext, Box<dyn std::error::Error>> {
    let mut discovery = Discovery {
        registry: FormatRegistry::new(),
        config,
        groups: BTreeMap::new(),
        failures: Vec::new(),
        formats: BTreeSet::new(),
        not_checked: Vec::new(),
        empty_folders: Vec::new(),
        opened: HashSet::new(),
    };
    if path.is_file() {
        discovery.add_file(path);
    } else if path.is_dir() {
        discovery.add_folder(path);
    } else {
        return Err(format!("Path does not exist: {}", path.display()).into());
    }
    Ok(discovery.finish())
}

struct Discovery<'a> {
    registry: FormatRegistry,
    config: &'a ResolvedConfig,
    groups: BTreeMap<String, Group>,
    failures: Vec<Diagnostic>,
    formats: BTreeSet<String>,
    not_checked: Vec<String>,
    /// Language folders, as scope and language, that may have no files.
    empty_folders: Vec<(String, String)>,
    /// Folders that were opened, which ends a circle of links.
    opened: HashSet<PathBuf>,
}

/// Folders that a tool fills, beside the file that belongs to it
const MADE_FOLDERS: [(&str, &[&str]); 11] = [
    ("package.json", &["build", "coverage", "dist", "out"]),
    ("composer.json", &["vendor"]),
    ("build.gradle", &["build"]),
    ("build.gradle.kts", &["build"]),
    ("pubspec.yaml", &["build"]),
    ("Cargo.toml", &["target"]),
    ("pom.xml", &["target"]),
    ("go.mod", &["vendor"]),
    ("Gemfile", &["vendor"]),
    ("pyproject.toml", &["build", "dist"]),
    ("setup.py", &["build", "dist"]),
];

fn matches(patterns: &[String], name: &str, path: &str) -> bool {
    patterns
        .iter()
        .filter_map(|p| Pattern::new(p).ok())
        .any(|p| p.matches(name) || p.matches(path))
}

/// Whether a file that cannot be read is fine nevertheless: a script such as
/// `en/index.ts` that puts the texts together with code, or a JSON file that is
/// a list, whose items have no keys.
fn is_no_data(format: &str, content: &[u8]) -> bool {
    static STRING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"'(?:[^'\\]|\\.)*'|"(?:[^"\\]|\\.)*""#).unwrap());
    static CODE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"\b(?:import|require|require_once|include|function|new)\b",
            r"|\.\.\.|->|::|`|[=:]>?\s*[\w.\\]+\("
        ))
        .unwrap()
    });
    let text = String::from_utf8_lossy(content);
    match format {
        "javascript" | "typescript" | "php-laravel" => {
            CODE.is_match(&STRING.replace_all(&text, "''"))
        }
        "json" => serde_json::from_str::<serde_json::Value>(&text).is_ok(),
        _ => false,
    }
}

/// What became of a file.
#[derive(PartialEq)]
enum Added {
    /// It is in its group, or its problem is reported.
    Yes,
    /// It has texts in one language and no other file has them, or it has none
    /// that can be told apart.
    NothingToCompare,
    /// It is no translation file, such as an Android animation.
    NoTexts,
}

/// Folders of package managers, whose texts are not those of the project
const PACKAGE_FOLDERS: [&str; 5] = [
    "bower_components",
    "node_modules",
    "Pods",
    "site-packages",
    "venv",
];

/// Where a file belongs.
struct Place {
    group: String,
    scope: String,
    layout: Layout,
    role: Role,
}

impl Place {
    fn new(reading: Reading, role: Role) -> Self {
        Self {
            group: reading.group,
            scope: reading.scope,
            layout: reading.layout,
            role,
        }
    }

    /// A file that is a group of its own.
    fn alone(path: &str, role: Role) -> Self {
        Self {
            group: path.to_string(),
            scope: parent(path).to_string(),
            layout: Layout::SingleFile,
            role,
        }
    }
}

impl Discovery<'_> {
    fn is_reference(&self, locale: &str) -> bool {
        locale::fuzzy_eq(locale, &self.config.ref_lang)
    }

    fn add_file(&mut self, path: &Path) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        // The name counts where the file does not say its language itself.
        let named = readings(&name).pop().map(|r| r.locale);
        let role = match named {
            Some(locale) if !self.is_reference(&locale) => Role::Language(locale),
            _ => Role::Unknown,
        };
        if self.add(path, &name, Place::alone(&name, role)) != Added::Yes {
            self.not_checked.push(format!(
                "{name} (one language: pass the folder with the others)"
            ));
        }
    }

    fn add_folder(&mut self, root: &Path) {
        let mut files = Vec::new();
        let mut folders = Vec::new();
        self.walk(root, "", &mut files, &mut folders);

        let layout = self.config.layout;
        let read = |path: &str| -> Vec<Reading> {
            let mut found = readings(path);
            found.retain(|r| layout.is_none_or(|l| l == r.layout));
            found
        };

        // Groups with a file in the reference language or without a language,
        // and folders that have a folder of the reference language.
        let mut known: HashSet<String> = HashSet::new();
        let mut defaults: HashMap<String, Reading> = HashMap::new();
        let mut reference_folders: HashSet<String> = HashSet::new();
        for path in &files {
            for reading in read(path) {
                if self.is_reference(&reading.locale) {
                    if reading.layout == Layout::Directory {
                        reference_folders.insert(reading.scope.clone());
                    }
                    known.insert(reading.group);
                } else {
                    let default = default_path(&reading.group);
                    if files.contains(&default) {
                        if reading.layout == Layout::Directory {
                            reference_folders.insert(reading.scope.clone());
                        }
                        known.insert(reading.group.clone());
                        defaults.insert(default, reading);
                    }
                }
            }
        }
        // The folder for no language in particular is a template for the others,
        // translated or not.
        let scopes_of_folders: HashSet<String> = files
            .iter()
            .flat_map(|path| read(path))
            .filter(|reading| reading.layout == Layout::Directory)
            .map(|reading| reading.scope)
            .collect();
        for path in &files {
            let reading = default_reading(path).filter(|r| scopes_of_folders.contains(&r.scope));
            if let Some(reading) = reading.filter(|_| layout != Some(Layout::Flat)) {
                reference_folders.insert(reading.scope.clone());
                known.insert(reading.group.clone());
                defaults.entry(path.clone()).or_insert(reading);
            }
        }
        for folder in &folders {
            for reading in read(&format!("{folder}/-")) {
                let is_last = reading.group.ends_with("*/-") || reading.group.ends_with(".lproj/-");
                if is_last && reference_folders.contains(&reading.scope) {
                    self.empty_folders.push((reading.scope, reading.locale));
                }
            }
        }

        let (templates, files): (Vec<_>, Vec<_>) = files
            .into_iter()
            .partition(|path| extension(path) == ".pot");
        let mut placed: Vec<(Role, String, Option<Place>)> = Vec::new();
        for path in files {
            let mut found = read(&path);
            let place = if let Some(i) = found.iter().position(|r| self.is_reference(&r.locale)) {
                Some(Place::new(found.swap_remove(i), Role::Reference))
            } else if let Some(i) = found.iter().position(|r| known.contains(&r.group)) {
                let reading = found.swap_remove(i);
                let role = Role::Language(reading.locale.clone());
                Some(Place::new(reading, role))
            } else if let Some(reading) = defaults.remove(&path) {
                Some(Place::new(reading, Role::Template))
            } else if let Some(i) = found
                .iter()
                .position(|r| r.layout == Layout::Directory && reference_folders.contains(&r.scope))
            {
                // A file that only a translation has
                let reading = found.swap_remove(i);
                let role = Role::Language(reading.locale.clone());
                Some(Place::new(reading, role))
            } else {
                None
            };
            let role = place.as_ref().map_or(Role::Unknown, |p| p.role.clone());
            placed.push((role, path, place));
        }
        // Templates and references first: they decide the format of a group.
        placed.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));

        let mut unnamed = Vec::new();
        for (_, path, place) in placed {
            if let Some(place) = place {
                if self.add(&root.join(&path), &path, place) == Added::NothingToCompare {
                    self.not_checked.push(format!("{path} (no texts by key)"));
                }
                continue;
            }
            // Files that hold source and translation need no other file.
            let reading = read(&path).pop();
            let named = reading.is_some();
            let place = match reading {
                Some(reading) => {
                    let role = Role::Language(reading.locale.clone());
                    Place::new(reading, role)
                }
                None => Place::alone(&path, Role::Unknown),
            };
            if !named && !self.can_hold_languages(&path) {
                unnamed.push(path);
                continue;
            }
            match self.add(&root.join(&path), &path, place) {
                Added::Yes => {}
                Added::NothingToCompare if named => {
                    let reference = &self.config.ref_lang;
                    self.not_checked
                        .push(format!("{path} (no {reference} file to compare with)"));
                }
                Added::NoTexts if named => {}
                Added::NothingToCompare => {
                    self.not_checked
                        .push(format!("{path} (no known language in it)"));
                }
                Added::NoTexts => unnamed.push(path),
            }
        }
        for path in templates {
            self.add_gettext_template(root, &path);
        }
        // `ca-valencia.json` beside `en.json` and `de.json`
        for path in unnamed {
            let siblings = self.groups.iter().filter(|(pattern, group)| {
                group.layout == Layout::Flat
                    && group.scope == parent(&path)
                    && extension(pattern) == extension(&path)
            });
            let (mut has_languages, mut has_default) = (false, false);
            for (pattern, group) in siblings {
                has_languages |= pattern
                    .rsplit('/')
                    .next()
                    .is_some_and(|n| n.starts_with('*'));
                has_default |= group.template.is_some();
            }
            let reason = match (has_languages, has_default) {
                (true, _) => "no known language in its name",
                // `Errors.resx` beside `Texts.resx` and `Texts.de.resx`
                (_, true) => "no translations",
                _ => continue,
            };
            if self.has_texts(&root.join(&path)) {
                self.not_checked.push(format!("{path} ({reason})"));
            }
        }
    }

    fn has_texts(&self, file: &Path) -> bool {
        let Ok(content) = std::fs::read(file) else {
            return false;
        };
        let format = detect_best(&self.registry, file, &content);
        let format = format.and_then(|id| self.registry.get(id));
        let resource = format.and_then(|format| format.parser.parse(&content).ok());
        resource.is_some_and(|resource| !resource.entries.is_empty())
    }

    /// `app.pot` is the template of `app-de.po`, `de/LC_MESSAGES/app.po` and,
    /// whatever its name, of `de.po`, in its own folder and below.
    fn add_gettext_template(&mut self, root: &Path, path: &str) {
        let folder = parent(path);
        let name = |path: &str| {
            let file = path.rsplit('/').next().unwrap_or(path);
            let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
            stem.replace('*', "")
        };
        let places: Vec<Place> = self
            .groups
            .iter()
            .filter(|(pattern, group)| {
                let is_below = folder.is_empty() || pattern.starts_with(&format!("{folder}/"));
                let is_named = name(pattern).is_empty() || name(pattern) == name(path);
                group.format == "po" && is_below && is_named
            })
            .map(|(pattern, group)| Place {
                group: pattern.clone(),
                scope: group.scope.clone(),
                layout: group.layout,
                role: Role::Template,
            })
            .collect();
        if places.is_empty() {
            self.add(&root.join(path), path, Place::alone(path, Role::Unknown));
        }
        for place in places {
            self.add(&root.join(path), path, place);
        }
    }

    fn walk(
        &mut self,
        folder: &Path,
        prefix: &str,
        files: &mut Vec<String>,
        folders: &mut Vec<String>,
    ) {
        let read = || -> std::io::Result<Vec<String>> {
            let entries = std::fs::read_dir(folder)?;
            let name = |entry: std::io::Result<std::fs::DirEntry>| {
                Ok(entry?.file_name().to_string_lossy().to_string())
            };
            entries.map(name).collect()
        };
        let names = match (read(), folder.canonicalize()) {
            (Ok(mut names), Ok(real)) => {
                // A link to a folder around it leads to all that is found without it.
                let around = folder
                    .parent()
                    .and_then(|around| around.canonicalize().ok());
                let is_circle = around.is_some_and(|around| around.starts_with(&real));
                if is_circle || !self.opened.insert(real) {
                    return;
                }
                // Each system lists them in another order.
                names.sort();
                names
            }
            (Err(e), _) | (_, Err(e)) => {
                let message = format!("Failed to open the folder {}: {e}", folder.display());
                let locale = self.config.ref_lang.clone();
                let failure = Diagnostic::error(CheckId::ParseErrors, locale, message);
                self.report_unreadable(prefix, failure);
                return;
            }
        };
        for name in &names {
            let path = format!("{prefix}{name}");
            if name.starts_with('.') || PACKAGE_FOLDERS.contains(&name.as_str()) {
                continue;
            }
            // A link counts for what it leads to.
            if folder.join(name).is_dir() {
                let made_by = MADE_FOLDERS.iter().find(|(tool, made)| {
                    made.contains(&name.as_str()) && names.iter().any(|n| n == tool)
                });
                if matches(&self.config.exclude, name, &path) {
                    continue;
                }
                if let Some((tool, _)) = made_by {
                    self.not_checked.push(format!("{path} (made by {tool})"));
                    continue;
                }
                self.walk(&folder.join(name), &format!("{path}/"), files, folders);
                folders.push(path);
            } else if folder.join(name).is_file() && self.is_translation_file(&path, name) {
                files.push(path);
            }
        }
    }

    fn is_translation_file(&self, path: &str, name: &str) -> bool {
        let is_known = |f: &&FormatEntry| f.extensions.contains(&extension(name).as_str());
        // Android Studio leaves these out as well.
        let is_android_constant = name.starts_with("donottranslate") && name.ends_with(".xml");
        (self.config.include.is_empty() || matches(&self.config.include, name, path))
            && !matches(&self.config.exclude, name, path)
            && !is_android_constant
            && self.registry.list().iter().any(is_known)
    }

    /// Whether a file can hold more than one language, going by its extension.
    fn can_hold_languages(&self, path: &str) -> bool {
        let extension = extension(path);
        self.registry.list().iter().any(|format| {
            format.extensions.contains(&extension.as_str())
                && (format.parser.capabilities().source_string
                    || ["csv", "excel"].contains(&format.id))
        })
    }

    /// Read a file into its group.
    fn add(&mut self, file: &Path, path: &str, place: Place) -> Added {
        // The file has to share a group with others, or bring its source along.
        let needs_languages = place.layout == Layout::SingleFile
            || !matches!(place.role, Role::Template | Role::Reference)
                && !self.groups.contains_key(&place.group);
        let known_format = self
            .groups
            .get(&place.group)
            .filter(|g| !needs_languages && !g.format.is_empty())
            .map(|g| g.format.clone());
        let fail = |discovery: &mut Self, message: String| {
            let locale = match &place.role {
                Role::Language(locale) => locale.clone(),
                _ => discovery.config.ref_lang.clone(),
            };
            let group = discovery
                .groups
                .entry(place.group.clone())
                .or_insert_with(|| Group::new(&place.scope, place.layout));
            group.unreadable.insert(locale.clone());
            let failure = Diagnostic::error(CheckId::ParseErrors, locale, message);
            discovery.report_unreadable(path, failure.with_file(path));
        };

        let content = match std::fs::read(file) {
            Ok(content) => content,
            Err(e) => {
                fail(self, format!("Failed to read {path}: {e}"));
                return Added::Yes;
            }
        };
        // One format for the whole group: Japanese has no `_one` key, which is
        // how an i18next file is told from plain JSON.
        let id = match known_format
            .or_else(|| detect_best(&self.registry, file, &content).map(str::to_string))
        {
            Some(id) => id,
            None if needs_languages => return Added::NoTexts,
            None => {
                fail(
                    self,
                    format!("Parse error in {path}: not a translation file"),
                );
                return Added::Yes;
            }
        };
        let format = self.registry.get(&id).expect("detected formats exist");
        let has_source = format.parser.capabilities().source_string;
        let reference = self.config.has_ref.then_some(self.config.ref_lang.as_str());
        let texts = match load(format, &content, path, reference) {
            Ok(texts) => texts,
            Err(e) => {
                // A table or script that is no translation file at all
                if needs_languages && !has_source {
                    return Added::NoTexts;
                }
                if is_no_data(&id, &content) {
                    return Added::NothingToCompare;
                }
                fail(self, format!("Parse error in {path}: {e}"));
                return Added::Yes;
            }
        };
        if needs_languages && !has_source {
            let languages: Vec<&String> = texts
                .translations
                .iter()
                .filter_map(|t| t.0.as_ref())
                .collect();
            let is_table = languages.len() > 1 && languages.iter().any(|l| self.is_reference(l));
            let is_extra = place.layout == Layout::Directory && place.role != Role::Unknown;
            let is_compared = is_table || is_extra && self.has_reference_folder(&place.scope);
            if !is_compared {
                if languages.len() > 1 {
                    let reference = &self.config.ref_lang;
                    self.not_checked
                        .push(format!("{path} (no {reference} column to compare with)"));
                    return Added::Yes;
                }
                let has_texts = |(_, resource): &(_, I18nResource)| {
                    // Any table has columns. This one has a column for keys.
                    let is_table = match &resource.metadata.format_ext {
                        Some(FormatExtension::Csv(ext)) => {
                            ext.key_column.as_deref().is_some_and(|c| {
                                let names = ["key", "msgid", "string_id", "identifier"];
                                names.contains(&c.to_lowercase().as_str())
                            })
                        }
                        _ => true,
                    };
                    is_table && !resource.entries.is_empty()
                };
                return match texts.translations.iter().any(has_texts) {
                    true => Added::NothingToCompare,
                    false => Added::NoTexts,
                };
            }
        }
        self.formats.insert(id.clone());
        let ref_lang = self.config.ref_lang.clone();
        let group = self
            .groups
            .entry(place.group.clone())
            .or_insert_with(|| Group::new(&place.scope, place.layout));
        group.format = id;
        group.add(path, &place.role, texts, &ref_lang);
        Added::Yes
    }

    fn report_unreadable(&mut self, path: &str, failure: Diagnostic) {
        if self.config.is_off(CheckId::ParseErrors) {
            self.not_checked.push(format!("{path} (cannot be read)"));
        } else {
            self.failures.push(failure);
        }
    }

    fn has_reference_folder(&self, scope: &str) -> bool {
        self.groups.values().any(|g| {
            g.layout == Layout::Directory
                && g.scope == scope
                && (g.reference.is_some() || g.template.is_some())
        })
    }

    fn finish(mut self) -> ValidationContext {
        let mut groups: Vec<(String, Group, Option<I18nResource>)> = Vec::new();
        for (pattern, mut group) in std::mem::take(&mut self.groups) {
            let reference = group.take_reference();
            groups.push((pattern, group, reference));
        }
        move_android_texts(&mut groups);

        // The languages of a folder are expected in all files in it. Also in a
        // folder in it, if that has translations: `models/de.yml` in Rails. With a
        // language in the file name, the other files are of the same format.
        let kind = |group: &Group| match group.layout {
            Layout::Flat => group.format.clone(),
            _ => String::new(),
        };
        let mut scopes: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
        for (pattern, group, reference) in &groups {
            let is_variant = is_android_variant(pattern);
            if group.layout != Layout::SingleFile && reference.is_some() && !is_variant {
                let languages = group.languages.keys().chain(&group.unreadable);
                let scope = scopes
                    .entry((group.scope.clone(), kind(group)))
                    .or_default();
                scope.extend(languages.cloned());
            }
        }
        for (scope, locale) in std::mem::take(&mut self.empty_folders) {
            scopes
                .entry((scope, String::new()))
                .or_default()
                .insert(locale);
        }
        let expected = |pattern: &str, group: &Group| -> BTreeSet<String> {
            if is_android_variant(pattern) {
                return BTreeSet::new();
            }
            let scope = group.scope.as_str();
            let has_translations = !group.languages.is_empty() || !group.unreadable.is_empty();
            let above = (has_translations && !scope.is_empty()).then_some(parent(scope));
            let folders = above.into_iter().chain([scope]);
            let languages =
                folders.filter_map(|folder| scopes.get(&(folder.to_string(), kind(group))));
            languages.flatten().cloned().collect()
        };

        let declared: BTreeSet<String> = groups
            .iter()
            .filter_map(|(_, group, _)| group.source_locale.as_deref())
            .map(locale::normalize)
            .collect();
        let has_own_reference = groups
            .iter()
            .any(|(_, group, reference)| reference.is_some() && group.source_locale.is_none());
        let ref_lang = match declared.first() {
            Some(locale) if declared.len() == 1 && !has_own_reference => locale.clone(),
            _ => self.config.ref_lang.clone(),
        };

        let mut ctx = ValidationContext {
            ref_lang,
            ref_resources: HashMap::new(),
            lang_resources: HashMap::new(),
            parse_failures: self.failures,
            discovered_languages: Vec::new(),
            discovered_formats: self.formats.into_iter().collect(),
            config: self.config.clone(),
            layout: self.config.layout.unwrap_or(Layout::SingleFile),
            ref_file_names: Vec::new(),
            not_checked: self.not_checked,
        };
        let mut layouts = HashSet::new();
        let mut found: BTreeSet<String> = BTreeSet::new();
        for (pattern, mut group, reference) in groups {
            let mut name = group.name(&pattern);
            if ctx.ref_resources.contains_key(&name) {
                name.clone_from(&pattern);
            }
            if let Some(reference) = &reference {
                for locale in expected(&pattern, &group) {
                    let is_reference = locale::fuzzy_eq(&locale, &ctx.ref_lang);
                    if !is_reference && !group.unreadable.contains(&locale) {
                        let nothing = || I18nResource {
                            metadata: reference.metadata.clone(),
                            entries: Default::default(),
                        };
                        group.languages.entry(locale).or_insert_with(nothing);
                    }
                }
            }
            // A file that cannot be read is there as well, and so is the one
            // that it belongs to.
            let is_broken = !group.unreadable.is_empty();
            if is_broken {
                layouts.insert(group.layout);
                let languages = group.languages.keys().chain(&group.unreadable);
                let languages = languages.filter(|l| !locale::fuzzy_eq(l, &ctx.ref_lang));
                found.extend(languages.cloned());
            }
            if group.languages.is_empty() {
                if reference.is_some_and(|r| !r.entries.is_empty()) {
                    if is_broken {
                        ctx.ref_file_names.push(name);
                    } else {
                        let only = format!("{name} (only {})", ctx.ref_lang);
                        ctx.not_checked.push(only);
                    }
                }
                continue;
            }
            // Android keeps colors and sizes in files of the same kind.
            let texts = group.languages.values().chain(&reference);
            if texts.map(|r| r.entries.len()).sum::<usize>() == 0 {
                continue;
            }
            let Some(mut reference) = reference else {
                // If it could not be read, that is reported already.
                if !is_broken {
                    let ref_lang = &ctx.ref_lang;
                    ctx.not_checked
                        .push(format!("{name} (no {ref_lang} file to compare with)"));
                }
                continue;
            };
            // What a file for the night lacks is in the one for the day.
            if is_android_variant(&pattern) {
                let translated = |key: &String| {
                    let mut languages = group.languages.values();
                    languages.any(|resource| resource.entries.contains_key(key))
                };
                reference.entries.retain(|key, _| translated(key));
            }
            layouts.insert(group.layout);
            ctx.ref_file_names.push(name.clone());
            ctx.ref_resources.insert(name.clone(), reference);
            for (locale, resource) in group.languages {
                ctx.lang_resources
                    .entry(locale)
                    .or_default()
                    .insert(name.clone(), resource);
            }
        }
        if ctx.config.layout.is_none() {
            ctx.layout = [Layout::Directory, Layout::Flat]
                .into_iter()
                .find(|layout| layouts.contains(layout))
                .unwrap_or(Layout::SingleFile);
        }
        found.extend(ctx.lang_resources.keys().cloned());
        ctx.discovered_languages = found.into_iter().collect();
        ctx.not_checked.sort();
        ctx
    }
}
