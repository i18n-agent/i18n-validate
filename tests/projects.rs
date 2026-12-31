//! Whole projects, laid out the way each platform does it. A correct project
//! passes, a mistake is found, and what cannot be compared never "passes".

use std::path::Path;
use std::process::Command;

use i18n_convert::formats::FormatRegistry;
use i18n_convert::ir::{EntryValue, FormatId, I18nEntry, I18nResource, ResourceMetadata};
use serde_json::{json, Value};

type Texts = Vec<(&'static str, &'static str)>;

const ENGLISH: [(&str, &str); 3] = [
    ("bye", "Bye"),
    ("greeting", "Hello {name}"),
    ("title", "Welcome"),
];
const GERMAN: [(&str, &str); 3] = [
    ("bye", "Tschüss"),
    ("greeting", "Hallo {name}"),
    ("title", "Willkommen"),
];
const FRENCH: [(&str, &str); 3] = [
    ("bye", "Au revoir"),
    ("greeting", "Bonjour {name}"),
    ("title", "Bienvenue"),
];
/// `bye` is not translated and `greeting` has lost its placeholder.
const BROKEN_GERMAN: [(&str, &str); 2] = [("greeting", "Hallo"), ("title", "Willkommen")];

struct Project(tempfile::TempDir);

impl Project {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.0.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    /// Texts in one language, in any format.
    fn write_as(&self, format: &str, path: &str, locale: &str, texts: &Texts) {
        self.write_resource(format, path, resource(locale, texts, false));
    }

    /// English source texts with their translation, as XLIFF, PO and Qt have it.
    fn write_bilingual(&self, format: &str, path: &str, locale: &str, texts: &Texts) {
        self.write_resource(format, path, resource(locale, texts, true));
    }

    fn write_resource(&self, format: &str, path: &str, resource: I18nResource) {
        let registry = FormatRegistry::new();
        let bytes = registry.get(format).unwrap().writer.write(&resource);
        self.write(path, bytes.unwrap());
    }

    fn run(&self, path: &str, args: &[&str]) -> Report {
        run(&self.0.path().join(path), args)
    }

    fn check(&self) -> Report {
        self.run("", &[])
    }
}

fn resource(locale: &str, texts: &Texts, bilingual: bool) -> I18nResource {
    let entry = |key: &str, text: &str, source: Option<&str>| I18nEntry {
        key: key.to_string(),
        value: EntryValue::Simple(text.to_string()),
        source: source.map(String::from),
        ..Default::default()
    };
    let entries: Vec<I18nEntry> = if bilingual {
        let translated = |key| texts.iter().find(|(k, _)| *k == key).map_or("", |t| t.1);
        ENGLISH
            .iter()
            .map(|(key, source)| entry(key, translated(*key), Some(source)))
            .collect()
    } else {
        texts.iter().map(|(k, t)| entry(k, t, None)).collect()
    };
    I18nResource {
        metadata: ResourceMetadata {
            source_format: FormatId::JsonStructured,
            locale: Some(locale.to_string()),
            source_locale: bilingual.then(|| "en".to_string()),
            ..Default::default()
        },
        entries: entries.into_iter().map(|e| (e.key.clone(), e)).collect(),
    }
}

struct Report {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(path: &Path, args: &[&str]) -> Report {
    let output = Command::new(env!("CARGO_BIN_EXE_i18n-validate"))
        .arg(path)
        .args(args)
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    Report {
        code: output.status.code().unwrap(),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

impl Project {
    /// The problems found, as `check language key`, sorted.
    fn problems(&self) -> Vec<String> {
        problems(&self.run("", &["--format", "json"]))
    }

    fn json(&self, args: &[&str]) -> Value {
        let args = [&["--format", "json"], args].concat();
        let report = self.run("", &args);
        serde_json::from_str(&report.stdout)
            .unwrap_or_else(|_| panic!("exit {}: {}", report.code, report.stderr))
    }
}

fn problems(report: &Report) -> Vec<String> {
    let parsed: Value = serde_json::from_str(&report.stdout)
        .unwrap_or_else(|_| panic!("exit {}: {}", report.code, report.stderr));
    let mut found: Vec<String> = parsed["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            let text = |field: &str| d[field].as_str().unwrap_or("-").to_string();
            format!("{} {} {}", text("check"), text("language"), text("key"))
        })
        .collect();
    found.sort();
    found
}

/// How a project of a format is laid out: a name, and where the texts of a
/// language go (`None` for a file that does not exist there).
struct Layout {
    format: &'static str,
    path: fn(&str) -> Option<String>,
    bilingual: bool,
}

fn layouts() -> Vec<Layout> {
    let one = |format, path| Layout {
        format,
        path,
        bilingual: false,
    };
    let two = |format, path| Layout {
        format,
        path,
        bilingual: true,
    };
    vec![
        one("json", |l| Some(format!("{l}.json"))),
        one("json", |l| Some(format!("{l}/app.json"))),
        one("i18next", |l| Some(format!("{l}/admin/users.json"))),
        one("i18next", |l| Some(format!("common/{l}.json"))),
        one("yaml-rails", |l| Some(format!("{l}.yml"))),
        one("yaml-rails", |l| Some(format!("devise.{l}.yml"))),
        one("yaml-plain", |l| Some(format!("{l}/app.yaml"))),
        one("toml", |l| Some(format!("active.{l}.toml"))),
        one("ini", |l| Some(format!("{l}/app.ini"))),
        one("json5", |l| Some(format!("{l}.json5"))),
        one("hjson", |l| Some(format!("{l}.hjson"))),
        one("javascript", |l| Some(format!("{l}.js"))),
        one("typescript", |l| Some(format!("{l}/app.ts"))),
        one("neon", |l| Some(format!("messages.{l}.neon"))),
        one("php-laravel", |l| Some(format!("lang/{l}/messages.php"))),
        one("arb", |l| Some(format!("app_{l}.arb"))),
        one("csv", |l| Some(format!("{l}.csv"))),
        one("excel", |l| Some(format!("{l}.xlsx"))),
        one("ios-strings", |l| {
            Some(format!("App/{l}.lproj/App.strings"))
        }),
        one("ios-plist", |l| Some(format!("{l}.lproj/App.plist"))),
        one("srt", |l| Some(format!("film.{l}.srt"))),
        one("markdown", |l| Some(format!("{l}/guide.md"))),
        one("plain-text", |l| Some(format!("{l}/app.txt"))),
        // The reference language is the one without a name.
        one("android-xml", |l| match l {
            "en" => Some("res/values/strings.xml".into()),
            l => Some(format!("res/values-{l}/strings.xml")),
        }),
        one("java-properties", |l| match l {
            "en" => Some("messages.properties".into()),
            l => Some(format!("messages_{l}_{}.properties", l.to_uppercase())),
        }),
        one("resx", |l| match l {
            "en" => Some("Resources.resx".into()),
            l => Some(format!("Resources.{l}.resx")),
        }),
        // Source and translation in one file. Most have no file for English.
        two("po", |l| (l != "en").then(|| format!("{l}.po"))),
        two("po", |l| {
            (l != "en").then(|| format!("locale/{l}/LC_MESSAGES/django.po"))
        }),
        two("po", |l| Some(format!("plugin-{l}.po"))),
        two("xliff", |l| match l {
            "en" => Some("messages.xlf".into()),
            l => Some(format!("messages.{l}.xlf")),
        }),
        two("xliff", |l| (l != "en").then(|| format!("{l}.xliff"))),
        two("xliff2", |l| (l != "en").then(|| format!("{l}/app.xlf"))),
        two("qt", |l| (l != "en").then(|| format!("app_{l}.ts"))),
        two("tmx", |l| (l != "en").then(|| format!("{l}.tmx"))),
        two("ispring-xliff", |l| {
            (l != "en").then(|| format!("course_{l}.xliff"))
        }),
        two("captivate-xml", |l| {
            (l != "en").then(|| format!("{l}/course.xml"))
        }),
    ]
}

fn project(layout: &Layout, german: &Texts) -> Project {
    let project = Project::new();
    for (locale, texts) in [
        ("en", &ENGLISH.to_vec()),
        ("de", german),
        ("fr", &FRENCH.to_vec()),
    ] {
        let Some(path) = (layout.path)(locale) else {
            continue;
        };
        if !layout.bilingual {
            project.write_as(layout.format, &path, locale, texts);
        } else if locale == "en" {
            // The template: source texts without a translation
            let mut template = resource("en", &Vec::new(), true);
            template.metadata.locale = None;
            project.write_resource(layout.format, &path, template);
        } else {
            project.write_bilingual(layout.format, &path, locale, texts);
        }
    }
    project
}

#[test]
fn every_format_is_checked_in_its_usual_layouts() {
    let mut failures = Vec::new();
    let mut formats: Vec<&str> = Vec::new();
    for layout in layouts() {
        let name = format!("{} {}", layout.format, (layout.path)("de").unwrap());
        formats.push(layout.format);

        let correct = project(&layout, &GERMAN.to_vec());
        let report = correct.run("", &["--strict", "--format", "json"]);
        let languages = serde_json::from_str::<Value>(&report.stdout)
            .map(|r| r["languages"].to_string())
            .unwrap_or_default();
        if report.code != 0 || !languages.contains("de") || !languages.contains("fr") {
            failures.push(format!(
                "{name}: a correct project gave exit {}, languages {languages}, {}{:?}",
                report.code,
                report.stderr,
                (report.code != 2).then(|| problems(&report))
            ));
        }

        let broken = project(&layout, &BROKEN_GERMAN.to_vec());
        let report = broken.run("", &["--strict", "--format", "json"]);
        let found = if report.code == 2 {
            vec![report.stderr.clone()]
        } else {
            problems(&report)
        };
        // Where the file has the source texts, an untranslated text is empty.
        let untranslated = match layout.bilingual {
            true => "empty-values de",
            false => "missing-keys de",
        };
        let has = |problem: &str| found.iter().any(|f| f.starts_with(problem));
        // Braces in a document are code.
        let expected = has(untranslated)
            && match layout.format {
                "markdown" => found.len() == 1,
                _ => found.len() == 2 && has("placeholders de"),
            };
        if report.code != 1 || !expected {
            failures.push(format!("{name}: a broken project gave {found:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} problems:\n{}",
        failures.len(),
        failures.join("\n")
    );

    // Formats that have a test of their own below
    formats.extend(["xcstrings", "stringsdict"]);
    for format in FormatRegistry::new().list() {
        assert!(formats.contains(&format.id), "{} is not tested", format.id);
    }
}

// ─── String Catalogs and other files with several languages ──────────────────

fn unit(text: &str) -> Value {
    json!({"stringUnit": {"state": "translated", "value": text}})
}

fn catalog(strings: Value) -> String {
    json!({"sourceLanguage": "en", "version": "1.0", "strings": strings}).to_string()
}

#[test]
fn a_catalog_with_texts_as_keys_is_compared_with_its_keys() {
    let content = catalog(json!({
        "Cancel": {},
        "Open %@": {"localizations": {"de": unit("Öffnen")}},
        "%lld of %@": {"localizations": {"de": unit("%2$@: %1$lld")}},
        "ACME": {"shouldTranslate": false}
    }));
    let project = Project::new();
    project.write("Localizable.xcstrings", &content);
    let expected = ["missing-keys de Cancel", "placeholders de Open %@"];
    assert_eq!(project.problems(), expected);
    let file = project.run("Localizable.xcstrings", &["--format", "json"]);
    assert_eq!(problems(&file), expected, "given as a file");
    assert_eq!(file.code, 1);
}

#[test]
fn a_catalog_beside_language_folders_is_checked_too() {
    let project = Project::new();
    for locale in ["en", "de", "fr"] {
        project.write(
            &format!("{locale}.lproj/InfoPlist.strings"),
            "\"CFBundleName\" = \"App\";\n",
        );
    }
    let title = json!({"en": unit("Title"), "de": unit("Titel")});
    project.write(
        "Localizable.xcstrings",
        catalog(json!({"title": {"localizations": title}})),
    );
    let found = project.problems();
    assert!(
        found.contains(&"missing-keys fr title".to_string()),
        "{found:?}"
    );
}

#[test]
fn plurals_of_a_catalog_are_checked_in_every_variation() {
    let plural = |forms: &[(&str, &str)]| {
        let forms: serde_json::Map<String, Value> = forms
            .iter()
            .map(|(name, text)| (name.to_string(), unit(text)))
            .collect();
        json!({"variations": {"plural": forms}})
    };
    let english = plural(&[("one", "%lld file"), ("other", "%lld files")]);
    let english_variable = plural(&[("one", "%arg file"), ("other", "%arg files")]);
    let substitutions = |forms: Value| {
        json!({
            "stringUnit": {"state": "translated", "value": "%#@files@"},
            "substitutions": {"files": {
                "argNum": 1, "formatSpecifier": "lld", "variations": forms["variations"]
            }}
        })
    };
    let project = Project::new();
    project.write(
        "Localizable.xcstrings",
        catalog(json!({
            "plain": {"localizations": {"en": english, "ru": plural(&[("one", "%lld файл"), ("other", "%lld файла")])}},
            "variable": {"localizations": {
                "en": substitutions(english_variable),
                "ru": substitutions(plural(&[("one", "%arg файл"), ("other", "%arg файла")]))
            }},
            "right": {"localizations": {"en": english, "ru": plural(&[
                ("one", "%lld файл"), ("few", "%lld файла"), ("many", "%lld файлов"), ("other", "%lld файла")
            ])}}
        })),
    );
    let found = project.problems();
    assert_eq!(
        found,
        [
            "plural-requirements ru plain",
            "plural-requirements ru variable"
        ]
    );
}

#[test]
fn a_table_with_a_column_per_language_is_checked_in_all_of_them() {
    let project = Project::new();
    project.write(
        "texts.csv",
        "key,en,de,fr\nbye,Bye,Tschüss,\ngreeting,Hello {name},Hallo,Bonjour {name}\n",
    );
    let expected = ["empty-values fr bye", "placeholders de greeting"];
    assert_eq!(project.problems(), expected);
    let file = project.run("texts.csv", &["--format", "json"]);
    assert_eq!(problems(&file), expected, "given as a file");
}

// ─── What a project can look like ────────────────────────────────────────────

#[test]
fn files_beside_and_below_the_main_ones_are_checked() {
    // Rails keeps the texts of models in a folder of their own.
    let project = Project::new();
    for (path, content) in [
        ("en.yml", "en:\n  title: Title\n"),
        ("de.yml", "de:\n  title: Titel\n"),
        ("fr.yml", "fr:\n  title: Titre\n"),
        ("models/en.yml", "en:\n  book: Book\n"),
        ("models/de.yml", "de:\n  pen: Stift\n"),
    ] {
        project.write(path, content);
    }
    assert_eq!(
        project.problems(),
        [
            "extra-keys de pen",
            "missing-keys de book",
            "missing-keys fr book"
        ]
    );
}

#[test]
fn a_folder_further_down_has_languages_of_its_own() {
    let project = Project::new();
    for locale in ["en", "de", "fr"] {
        project.write(&format!("{locale}.json"), r#"{"title": "Title x"}"#);
    }
    project.write("tests/locales/en.json", r#"{"a": "Text a"}"#);
    project.write("tests/locales/de.json", r#"{"a": "Text b"}"#);
    // An example in English only
    project.write("example/en.json", r#"{"a": "Text a"}"#);
    // Not our files
    for folder in ["node_modules/x", "venv/lib/site-packages/x", "Pods/x"] {
        project.write(&format!("{folder}/en.json"), r#"{"a": "Text a"}"#);
        project.write(&format!("{folder}/de.json"), "{}");
    }
    let report = project.json(&[]);
    let errors = problems(&project.run("", &["--format", "json"]));
    assert!(
        errors.iter().all(|e| e.starts_with("untranslated")),
        "{errors:?}"
    );
    assert_eq!(report["not_checked"], json!(["example/en.json (only en)"]));
}

#[test]
fn languages_of_a_package_are_not_asked_of_the_app() {
    // Laravel copies the texts of a package, in all its languages, to lang/vendor.
    let project = Project::new();
    let php = |text: &str| format!("<?php\nreturn ['title' => '{text}'];\n");
    for (locale, text) in [("en", "Title"), ("de", "Titel")] {
        project.write(&format!("{locale}/app.php"), php(text));
        project.write(&format!("vendor/media/{locale}/media.php"), php(text));
    }
    project.write("vendor/media/fr/media.php", php("Titre"));
    // Laravel's JSON files use the English text as the key and have no en.json.
    project.write("de.json", r#"{"Save": "Speichern"}"#);

    let report = project.json(&[]);
    assert_eq!(report["diagnostics"], json!([]));
    assert_eq!(report["languages"], json!(["de", "fr"]));
    let not_checked = report["not_checked"].to_string();
    assert!(not_checked.contains("de.json"), "{not_checked}");
    let terminal = project.check();
    assert!(terminal.stdout.contains("de.json"), "{}", terminal.stdout);
}

#[test]
fn a_language_without_any_file_is_missing_everything() {
    let project = Project::new();
    project.write("en/app.json", r#"{"title": "Title"}"#);
    project.write("de/app.json", r#"{"title": "Titel"}"#);
    std::fs::create_dir(project.0.path().join("fr")).unwrap();
    assert_eq!(project.problems(), ["missing-keys fr title"]);
}

#[test]
fn a_default_file_and_its_override_are_one_reference() {
    // An empty messages_en.properties stops Java from using the server's language.
    let project = Project::new();
    project.write("messages.properties", "title=Title\nbye=Bye\n");
    project.write("messages_en.properties", "");
    project.write("messages_de.properties", "title=Titel\n");
    assert_eq!(project.problems(), ["missing-keys de bye"]);
}

#[test]
fn texts_that_are_not_translated_are_not_missing() {
    let project = Project::new();
    project.write(
        "values/strings.xml",
        "<resources><string name=\"id\" translatable=\"false\">x1</string><string name=\"a\">Aaa</string></resources>",
    );
    project.write(
        "values-b+zh+Hant/strings.xml",
        "<resources><string name=\"a\">Bbb</string></resources>",
    );
    let report = project.json(&[]);
    assert_eq!(report["diagnostics"], json!([]));
    assert_eq!(report["languages"], json!(["zh-Hant"]));
}

#[test]
fn a_gettext_template_is_the_reference() {
    let entry = |id: &str, text: &str| format!("msgid \"{id}\"\nmsgstr \"{text}\"\n\n");
    let header = |l: &str| format!("msgid \"\"\nmsgstr \"\"\n\"Language: {l}\\n\"\n\n");
    let project = Project::new();
    project.write(
        "po/app.pot",
        header("") + &entry("Open", "") + &entry("Close", ""),
    );
    // Obsolete texts are kept in the file and are no longer part of the app.
    project.write(
        "po/de.po",
        header("de") + &entry("Open", "Öffnen") + "#~ msgid \"Old\"\n#~ msgstr \"Alt\"\n",
    );
    assert_eq!(project.problems(), ["missing-keys de Close"]);
}

#[test]
fn a_po_file_that_does_not_name_its_language_is_checked() {
    let content = "msgid \"%s files\"\nmsgstr \"Dateien\"\n";
    let project = Project::new();
    project.write("fr.po", content);
    project.write("app.po", content);
    for (file, language) in [("fr.po", "fr"), ("app.po", "und")] {
        let report = project.run(file, &["--format", "json"]);
        assert_eq!(
            problems(&report),
            [format!("placeholders {language} %s files")]
        );
    }
}

#[test]
fn an_xliff_without_a_target_language_is_checked() {
    let xliff = r#"<xliff version="1.2" xmlns="urn:oasis:names:tc:xliff:document:1.2"><file original="a" source-language="en" datatype="plaintext"><body><trans-unit id="a"><source>%s files</source><target>Dateien</target></trans-unit></body></file></xliff>"#;
    let project = Project::new();
    project.write("app.xliff", xliff);
    let report = project.run("app.xliff", &["--format", "json"]);
    assert_eq!(problems(&report), ["placeholders und a"]);
}

#[test]
fn a_region_only_needs_what_differs_where_the_platform_falls_back() {
    let strings = |entries: &[&str]| {
        let entries: String = entries
            .iter()
            .map(|e| format!("<string name=\"{e}\">Text {e}</string>"))
            .collect();
        format!("<resources>{entries}</resources>")
    };
    let project = Project::new();
    project.write("values/strings.xml", strings(&["one", "two", "three"]));
    project.write("values-en-rGB/strings.xml", strings(&["one"]));
    project.write(
        "values-pt/strings.xml",
        strings(&["one", "two"]).replace("Text", "Texto"),
    );
    project.write(
        "values-pt-rBR/strings.xml",
        strings(&["one"]).replace("Text", "Textos"),
    );
    // Neither Portuguese has it, and British English takes the American text.
    assert_eq!(
        project.problems(),
        ["missing-keys pt three", "missing-keys pt-BR three"]
    );

    // Apple shows the key instead.
    let project = Project::new();
    project.write("en.lproj/L.strings", "\"a\" = \"Aaa\";");
    project.write("de.lproj/L.strings", "\"a\" = \"Bbb\";");
    project.write("de-AT.lproj/L.strings", "");
    assert_eq!(project.problems(), ["missing-keys de-AT a"]);
}

#[test]
fn files_that_only_look_like_a_language_are_left_alone() {
    let project = Project::new();
    project.write(
        "values/strings.xml",
        "<resources><string name=\"a\">Aaa</string></resources>",
    );
    project.write(
        "values-de/strings.xml",
        "<resources><string name=\"a\">Bbb</string></resources>",
    );
    project.write("anim/fade_in.xml", "<alpha/>");
    project.write("sign_in.json", r#"{"a": "b"}"#);
    let report = project.json(&[]);
    assert_eq!(report["diagnostics"], json!([]));
    assert_eq!(
        report["not_checked"],
        json!(["sign_in.json (no en file to compare with)"])
    );
}

#[test]
fn an_empty_text_that_is_empty_everywhere_is_fine() {
    let project = Project::new();
    project.write("en.json", r#"{"suffix": "", "title": "Title"}"#);
    project.write("de.json", r#"{"suffix": "", "title": ""}"#);
    assert_eq!(project.problems(), ["empty-values de title"]);
}

#[test]
fn a_default_file_gives_its_name_to_the_report() {
    let project = Project::new();
    project.write("messages.properties", "a=Aaa\n");
    project.write("messages_de.properties", "");
    assert_eq!(
        project.json(&[])["diagnostics"][0]["file"],
        "messages.properties"
    );
}

// ─── Placeholders ────────────────────────────────────────────────────────────

#[test]
fn a_plural_variable_is_the_same_as_its_plain_argument() {
    // English needs plural forms for the number, Chinese does not.
    let project = Project::new();
    project.write(
        "Localizable.xcstrings",
        catalog(json!({"filed": {"localizations": {
            "en": {
                "stringUnit": {"state": "translated", "value": "Filed %1$@, %#@days@ after the trade."},
                "substitutions": {"days": {"argNum": 2, "formatSpecifier": "lld", "variations": {"plural": {
                    "one": unit("%arg day"), "other": unit("%arg days")
                }}}}
            },
            "zh-Hant": unit("於 %1$@ 申報，交易後 %2$lld 天。"),
            "ja": unit("%1$@に提出。")
        }}})),
    );
    assert_eq!(project.problems(), ["placeholders ja filed"]);
}

#[test]
fn date_patterns_and_words_are_not_placeholders() {
    let project = Project::new();
    project.write(
        "en.yml",
        "en:\n  long: \"%A, %B %d, %Y\"\n  short: \"%b %e\"\n  ask: \"Questions:question:\"\n  smile: \"Great :D\"\n  tool: Tool\n",
    );
    project.write(
        "ja.yml",
        "ja:\n  long: \"%Y年%-m月%-d日(%a)\"\n  short: \"%m月%d日\"\n  ask: \"質問 :question:\"\n  smile: \"最高\"\n  tool: \"<b>x</b>:lla\"\n",
    );
    assert!(project.problems().is_empty(), "{:?}", project.problems());

    // In Laravel it is one.
    let project = Project::new();
    project.write("en/a.php", "<?php\nreturn ['a' => 'Done'];\n");
    project.write("de/a.php", "<?php\nreturn ['a' => 'Fertig :name'];\n");
    assert_eq!(project.problems(), ["placeholders de a"]);
}

// ─── Plural forms ────────────────────────────────────────────────────────────

#[test]
fn languages_with_fewer_or_more_forms_than_english_pass() {
    let project = Project::new();
    project.write(
        "en.json",
        r#"{"n_one": "{{count}} item", "n_other": "{{count}} items"}"#,
    );
    project.write("ja.json", r#"{"n_other": "{{count}} 個"}"#);
    project.write(
        "pl.json",
        r#"{"n_one": "{{count}} a", "n_few": "{{count}} b", "n_many": "{{count}} c", "n_other": "{{count}} d"}"#,
    );
    assert!(project.problems().is_empty(), "{:?}", project.problems());

    // With one form there is nothing to choose, so a plain text does.
    project.write("ja.json", r#"{"n": "{{count}} 個"}"#);
    assert!(project.problems().is_empty(), "{:?}", project.problems());
    project.write("pl.json", r#"{"n": "{{count}} a"}"#);
    assert_eq!(project.problems(), ["plural-structure pl n"]);
}

#[test]
fn a_plain_text_is_no_plural_on_android() {
    // getQuantityString() does not find a <string>.
    let project = Project::new();
    project.write(
        "values/strings.xml",
        "<resources><plurals name=\"n\"><item quantity=\"one\">%d a</item><item quantity=\"other\">%d b</item></plurals></resources>",
    );
    project.write(
        "values-ja/strings.xml",
        "<resources><string name=\"n\">%d c</string></resources>",
    );
    assert_eq!(project.problems(), ["plural-structure ja n"]);
}

#[test]
fn the_form_for_millions_is_optional() {
    let project = Project::new();
    project.write("en.json", r#"{"n_one": "a", "n_other": "b"}"#);
    project.write(
        "fr.json",
        r#"{"n_one": "c", "n_many": "d", "n_other": "e"}"#,
    );
    project.write("es.json", r#"{"n_one": "c", "n_other": "e"}"#);
    assert!(project.problems().is_empty(), "{:?}", project.problems());
}

#[test]
fn numbered_forms_are_checked_by_the_rules_of_their_format() {
    let po = |language: &str, forms: &[&str]| {
        let mut file = format!(
            "msgid \"\"\nmsgstr \"\"\n\"Language: {language}\\n\"\n\nmsgid \"One file\"\nmsgid_plural \"%d files\"\n"
        );
        for (i, form) in forms.iter().enumerate() {
            file.push_str(&format!("msgstr[{i}] \"{form}\"\n"));
        }
        file
    };
    let project = Project::new();
    // Whole numbers never use the fourth Czech form, so gettext does not have it.
    project.write(
        "cs.po",
        po("cs", &["Jeden soubor", "%d soubory", "%d souborů"]),
    );
    project.write("ja.po", po("ja", &["%d 個のファイル"]));
    assert!(project.problems().is_empty(), "{:?}", project.problems());

    project.write("pl.po", po("pl", &["Jeden plik", "%d pliki", ""]));
    project.write("ru.po", po("ru", &["", "", ""]));
    assert_eq!(
        project.problems(),
        [
            "empty-values ru One file",
            "plural-requirements pl One file"
        ]
    );

    let qt = Project::new();
    qt.write("app_he.ts", r#"<!DOCTYPE TS><TS version="2.1" language="he"><context><name>A</name><message numerus="yes"><source>%n file(s)</source><translation><numerusform>a %n</numerusform><numerusform>b %n</numerusform></translation></message></context></TS>"#);
    assert!(qt.problems().is_empty(), "{:?}", qt.problems());
}

// ─── Nothing to compare ──────────────────────────────────────────────────────

#[test]
fn nothing_compared_is_not_a_pass() {
    const TITLE: &str = r#"{"title": "Title"}"#;
    type Case = (
        &'static [(&'static str, &'static str)],
        &'static str,
        &'static str,
    );
    let cases: [Case; 6] = [
        // Only the reference language
        (&[("en.json", TITLE)], "", "en.json"),
        (&[("en.json", TITLE)], "en.json", "folder"),
        // The reference language is another one
        (&[("de.json", TITLE), ("en-US.json", TITLE)], "", "--ref"),
        (&[("texts.csv", "key,de,fr\na,b,c\n")], "texts.csv", "--ref"),
        (
            &[(
                "Localizable.xcstrings",
                r#"{"sourceLanguage":"en","version":"1.0","strings":{"Hi":{}}}"#,
            )],
            "",
            "Localizable.xcstrings",
        ),
        (&[("notes.doc", "x")], "", "no translation files"),
    ];
    for (files, path, hint) in cases {
        let project = Project::new();
        for (name, content) in files {
            project.write(name, content);
        }
        for args in [&["--format", "json"][..], &[], &["--quiet"]] {
            let report = project.run(path, args);
            assert_eq!(report.code, 2, "{files:?}: {}", report.stdout);
            assert!(report.stdout.is_empty(), "{files:?}: {}", report.stdout);
            assert!(report.stderr.contains(hint), "{files:?}: {}", report.stderr);
        }
    }
}

#[test]
fn an_expected_language_without_files_is_an_error_of_its_own() {
    let project = Project::new();
    project.write("en.json", r#"{"title": "Title"}"#);
    let report = project.run("", &["--expect", "de", "--format", "json"]);
    assert_eq!(report.code, 1);
    assert_eq!(problems(&report), ["missing-languages de -"]);
}

#[test]
fn a_file_that_cannot_be_read_is_an_error() {
    let project = Project::new();
    project.write("en.json", r#"{"title": "Title"}"#);
    project.write("de.json", "{");
    project.write("Localizable.xcstrings", "{");
    let found = project.problems();
    assert_eq!(found, ["parse-errors de -", "parse-errors en -"]);
}

#[test]
fn the_layout_option_limits_what_is_read() {
    let project = Project::new();
    project.write("en/app.json", r#"{"a": "Aaa"}"#);
    project.write("de/app.json", r#"{"b": "Bbb"}"#);
    project.write("en.json", r#"{"c": "Ccc"}"#);
    project.write("de.json", r#"{"d": "Ddd"}"#);
    let found = |args: &[&str]| project.json(args)["diagnostics"].as_array().unwrap().len();
    assert_eq!(found(&[]), 4);
    assert_eq!(found(&["--layout", "directory"]), 2);
    assert_eq!(found(&["--layout", "flat"]), 2);
    assert_eq!(
        found(&["--exclude", "de/**"]),
        3,
        "a excluded file is not there"
    );
}

// ─── What must not pass ──────────────────────────────────────────────────────

impl Project {
    fn not_checked(&self) -> String {
        self.json(&[])["not_checked"].to_string()
    }
}

const ANDROID_A: &str = "<resources><string name=\"a\">Text %1$s</string></resources>";
const ANDROID_DE: &str = "<resources><string name=\"a\">Wort %1$s</string></resources>";

#[test]
fn a_broken_file_does_not_disappear() {
    let project = Project::new();
    project.write("web/en.json", "\"a\": \"Text\"}");
    project.write("web/de.json", "\"a\": \"Wort\"}");
    assert_eq!(
        project.problems(),
        ["parse-errors de -", "parse-errors en -"]
    );
    project.write("web/en.json", "");
    project.write("web/de.json", r#"{"a": "Wort"}"#);
    assert_eq!(project.problems(), ["parse-errors en -"]);
    // Windows programs put a mark at the start.
    project.write("web/en.json", "\u{feff}{\"a\": \"Text %s\", \"b\": \"B\"}");
    project.write("web/de.json", "\u{feff}{\"a\": \"Wort\"}");
    assert_eq!(
        project.problems(),
        ["missing-keys de b", "placeholders de a"]
    );
}

#[test]
fn a_broken_file_does_not_hide_the_one_beside_it() {
    let (good, broken) = (r#"{"a": "x"}"#, r#"{"a": "x",}"#);
    for (english, french) in [(good, broken), (broken, good)] {
        let project = Project::new();
        project.write("en.json", english);
        project.write("fr.json", french);
        let report = project.run("", &["--expect", "fr", "--format", "json"]);
        let report: Value = serde_json::from_str(&report.stdout).unwrap();
        assert_eq!(report["layout"], "flat");
        assert_eq!(report["languages"], json!(["fr"]));
        let problems = report["diagnostics"].as_array().unwrap();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0]["check"], "parse-errors");
    }
}

#[test]
fn a_broken_file_is_listed_where_its_error_is_not_wanted() {
    let project = Project::new();
    project.write("en/app.json", r#"{"a": "x",}"#);
    project.write("fr/app.json", r#"{"b": "y"}"#);
    let report = project.run("", &["--skip", "parse-errors"]);
    assert_eq!(report.code, 2);
    let line = "en/app.json (cannot be read)";
    assert!(report.stderr.contains(line), "{}", report.stderr);
    project.write("en/legal.json", r#"{"a": "x"}"#);
    project.write("fr/legal.json", r#"{"a": "y"}"#);
    let report = project.run("", &["--skip", "parse-errors"]);
    assert_eq!(report.code, 0);
    assert!(report.stdout.contains(line), "{}", report.stdout);
}

#[test]
fn strict_reports_call_a_warning_a_failure() {
    let project = Project::new();
    project.write("en.json", r#"{"a": "Save now"}"#);
    project.write("fr.json", r#"{"a": "Save now"}"#);
    let report = project.check();
    assert_eq!(report.code, 0);
    assert!(report.stdout.contains("v Validation passed"));
    let report = project.run("", &["--strict"]);
    assert_eq!(report.code, 1);
    assert!(report.stdout.contains("x Validation failed"));
    let report = project.run("", &["--strict", "--format", "junit"]);
    assert!(
        report.stdout.contains("failures=\"1\""),
        "{}",
        report.stdout
    );
    assert!(report.stdout.contains("<failure"), "{}", report.stdout);
}

#[test]
fn default_files_that_nobody_translated_are_not_forgotten() {
    let project = Project::new();
    project.write("res/values/strings.xml", ANDROID_A);
    project.write("res/values/plurals.xml", "<resources><plurals name=\"n\"><item quantity=\"one\">x</item><item quantity=\"other\">y</item></plurals></resources>");
    project.write("res/values-de/strings.xml", ANDROID_DE);
    // Icons and sizes have no texts.
    project.write(
        "res/values/colors.xml",
        "<resources><color name=\"c\">#fff</color></resources>",
    );
    assert_eq!(project.problems(), ["missing-keys de n"]);

    let project = Project::new();
    project.write("en.lproj/L.strings", "\"a\" = \"Text\";");
    project.write("de.lproj/L.strings", "\"a\" = \"Wort\";");
    project.write("Base.lproj/Main.strings", "\"b\" = \"Button\";");
    assert_eq!(project.problems(), ["missing-keys de b"]);

    // A form of Windows Forms has such a file whether it is translated or not.
    let project = Project::new();
    project.write_as("resx", "Texts.resx", "en", &ENGLISH.to_vec());
    project.write_as("resx", "Texts.de.resx", "de", &GERMAN.to_vec());
    project.write_as("resx", "Errors.resx", "en", &ENGLISH.to_vec());
    project.write("store.csv", "key,English,German\na,Text,Wort\n");
    assert!(project.problems().is_empty());
    let not_checked = project.not_checked();
    assert!(
        not_checked.contains("Errors.resx") && not_checked.contains("store.csv"),
        "{not_checked}"
    );
}

#[test]
fn an_android_text_can_be_in_any_file_of_its_folder() {
    let plural = "<plurals name=\"n\"><item quantity=\"one\">x</item><item quantity=\"other\">y</item></plurals>";
    let project = Project::new();
    project.write("res/values/strings.xml", ANDROID_A);
    project.write(
        "res/values/plurals.xml",
        format!("<resources>{plural}</resources>"),
    );
    project.write(
        "res/values-de/all.xml",
        ANDROID_DE.replace(
            "</resources>",
            &format!("{}</resources>", plural.replace('x', "z")),
        ),
    );
    assert_eq!(project.problems(), Vec::<String>::new());
}

#[test]
fn qualifiers_of_android_are_no_regions() {
    let project = Project::new();
    let lost = ANDROID_DE.replace(" %1$s", "");
    for (folder, content) in [
        ("values", ANDROID_A),
        ("values-night", ANDROID_A),
        ("values-car", ANDROID_A),
        ("values-de", ANDROID_DE),
        ("values-de-night", &lost),
        ("values-de-rAT-land", &lost),
    ] {
        project.write(&format!("res/{folder}/strings.xml"), content);
    }
    assert_eq!(project.problems(), ["placeholders de a"]);
    let report = project.json(&[]);
    assert_eq!(report["languages"], json!(["de"]));
    assert!(report["not_checked"].to_string().contains("values*-land"));
}

#[cfg(unix)]
#[test]
fn a_linked_folder_is_checked() {
    let project = Project::new();
    project.write("shared/de/app.json", r#"{"a": "Wort"}"#);
    project.write("locales/en/app.json", r#"{"a": "Text", "b": "B"}"#);
    let root = project.0.path();
    std::os::unix::fs::symlink(root.join("shared/de"), root.join("locales/de")).unwrap();
    // A link in a circle ends, wherever the system lists it.
    for name in ["a-loop", "loop"] {
        std::os::unix::fs::symlink(root, root.join("locales").join(name)).unwrap();
    }
    let report = project.run("locales", &["--format", "json"]);
    assert_eq!(problems(&report), ["missing-keys de b"]);
}

#[test]
fn lists_are_compared() {
    let project = Project::new();
    project.write(
        "en.json",
        r#"{"steps": ["Go %d", "Stop"], "menu": [{"title": "Home"}]}"#,
    );
    project.write("de.json", r#"{"steps": ["Los"], "menu": [{}]}"#);
    assert_eq!(
        project.problems(),
        [
            "missing-keys de menu[0].title",
            "missing-keys de steps[1]",
            "placeholders de steps"
        ]
    );
}

// ─── What must not fail ──────────────────────────────────────────────────────

#[test]
fn what_a_build_or_a_package_manager_made_is_listed() {
    let project = Project::new();
    project.write("app/build.gradle.kts", "");
    project.write("app/src/main/res/values/strings.xml", ANDROID_A);
    project.write("app/src/main/res/values-de/strings.xml", ANDROID_DE);
    project.write("app/build/res/values/strings.xml", ANDROID_A);
    project.write("app/build/res/values-de/strings.xml", "<resources/>");
    project.write("composer.json", "{}");
    project.write("vendor/x/lang/en.php", "<?php\nreturn ['a' => 'A'];");
    project.write("vendor/x/lang/de.php", "<?php\nreturn new X;");
    assert_eq!(project.problems(), Vec::<String>::new());
    let not_checked = project.not_checked();
    assert!(
        not_checked.contains("app/build") && not_checked.contains("vendor"),
        "{not_checked}"
    );
    // A folder of texts can have such a name.
    let project = Project::new();
    project.write("build/en.json", r#"{"a": "Text", "b": "B"}"#);
    project.write("build/de.json", r#"{"a": "Wort"}"#);
    assert_eq!(project.problems(), ["missing-keys de b"]);
    // Until it is excluded
    let report = project.run("", &["--exclude", "build"]);
    assert_eq!(report.code, 2, "{}", report.stdout);
}

#[test]
fn files_that_are_no_translations_are_left_alone() {
    let project = Project::new();
    for (path, content) in [
        ("locales/en.json", r#"{"a": "Text"}"#),
        ("locales/de.json", r#"{"a": "Wort"}"#),
        (
            "src/utils/is.ts",
            "export const is = (x: unknown) => typeof x;",
        ),
        ("src/io/reader.ts", "export class Reader {}"),
        ("tsconfig.json", r#"{"compilerOptions": {"target": "es5"}}"#),
        ("tsconfig.es.json", r#"{"extends": "./tsconfig.json"}"#),
        ("application.properties", "server.port=80\n"),
        ("application-it.properties", "db.url=x\n"),
        // A faithful translation, whose headings are translated too
        ("README.md", "# Title\n\nText\n\n## Use\n\nMore\n"),
        ("README.ja.md", "# 題名\n\n文章\n\n## 使い方\n\n続き\n"),
    ] {
        project.write(path, content);
    }
    assert_eq!(project.problems(), Vec::<String>::new());
    assert_eq!(project.json(&[])["languages"], json!(["de", "ja"]));
}

#[test]
fn a_file_that_only_translations_have_is_listed() {
    // The English texts are in Info.plist and in the storyboard.
    let project = Project::new();
    project.write("en.lproj/L.strings", "\"a\" = \"Text\";");
    project.write("de.lproj/L.strings", "\"a\" = \"Wort\";");
    project.write("de.lproj/InfoPlist.strings", "\"CFBundleName\" = \"Uhr\";");
    assert_eq!(project.problems(), Vec::<String>::new());
    assert!(project.not_checked().contains("InfoPlist.strings"));
}

#[test]
fn plural_forms_in_a_group_are_plural_forms() {
    // go-i18n, Hugo and Shopify
    let project = Project::new();
    let forms = |forms: &[&str]| {
        let forms = forms
            .iter()
            .map(|f| format!("{f} = \"{{{{.Count}}}} {f}x\"\n"));
        format!("[files]\n{}", forms.collect::<String>())
    };
    project.write("active.en.toml", forms(&["one", "other"]));
    project.write("active.pl.toml", forms(&["one", "few", "many", "other"]));
    project.write("active.ja.toml", forms(&["other"]));
    assert!(
        project
            .problems()
            .iter()
            .all(|p| p.starts_with("untranslated")),
        "{:?}",
        project.problems()
    );
    project.write("active.pl.toml", forms(&["one", "other"]));
    assert!(project
        .problems()
        .contains(&"plural-requirements pl files".to_string()));
}

#[test]
fn a_browser_extension_only_translates_its_messages() {
    let project = Project::new();
    project.write("_locales/en/messages.json", r#"{"greet": {"message": "Hello $user$", "description": "Greeting", "placeholders": {"user": {"content": "$1", "example": "Ann"}}}}"#);
    project.write(
        "_locales/de/messages.json",
        r#"{"greet": {"message": "Hallo $user$", "placeholders": {"user": {"content": "$1"}}}}"#,
    );
    assert_eq!(project.problems(), Vec::<String>::new());
    project.write(
        "_locales/de/messages.json",
        r#"{"greet": {"message": "Hallo", "placeholders": {"user": {"content": "$1"}}}}"#,
    );
    assert_eq!(project.problems(), ["placeholders de greet"]);
}

#[test]
fn what_a_platform_does_not_translate_is_not_missing() {
    let project = Project::new();
    project.write("res/values/strings.xml", r#"<resources xmlns:tools="http://schemas.android.com/tools"><string name="a">Text</string><string name="b" tools:ignore="MissingTranslation">B</string></resources>"#);
    project.write(
        "res/values/donottranslate.xml",
        ANDROID_A.replace("\"a\"", "\"c\""),
    );
    project.write(
        "res/values-de/strings.xml",
        r#"<resources><string name="a">Wort</string></resources>"#,
    );
    assert_eq!(project.problems(), Vec::<String>::new());

    // British English takes the rest from English, as gen-l10n does.
    let project = Project::new();
    project.write(
        "app_en.arb",
        r#"{"@@locale": "en", "color": "Color", "ok": "Fine"}"#,
    );
    project.write(
        "app_en_GB.arb",
        r#"{"@@locale": "en_GB", "color": "Colour"}"#,
    );
    assert_eq!(project.problems(), Vec::<String>::new());
}

// ─── Plural forms in messages ────────────────────────────────────────────────

#[test]
fn plural_messages_need_the_forms_of_their_language() {
    let project = Project::new();
    project.write("en.json", r##"{"n": "{count, plural, =0 {none} one {# file} other {# files}}", "o": "{n, selectordinal, one {#st} other {#th}}"}"##);
    project.write(
        "ja.json",
        r##"{"n": "{count, plural, other {# 個}}", "o": "{n, selectordinal, other {第#}}"}"##,
    );
    project.write("pl.json", r##"{"n": "{count, plural, =0 {brak} one {# plik} other {# pliku}}", "o": "{n, selectordinal, other {#.}}"}"##);
    assert_eq!(project.problems(), ["plural-requirements pl n"]);

    // Laravel takes the forms by their position.
    let project = Project::new();
    let php = |n: &str| format!("<?php\nreturn ['n' => '{n}', 'm' => '{{0}} x|[1,*] y {n}'];\n");
    project.write("en/a.php", php("a file|:count files"));
    project.write("ja/a.php", php(":count 個"));
    project.write("pl/a.php", php("plik|:count pliki"));
    assert_eq!(project.problems(), ["plural-requirements pl n"]);
}

// ─── Placeholders, reports and settings ──────────────────────────────────────

#[test]
fn more_placeholders_of_java_and_ruby_are_known() {
    let project = Project::new();
    project.write(
        "en.json",
        r#"{"java": "%,d files", "ruby": "%<count>d files", "ruby2": "%<price>.2f"}"#,
    );
    project.write(
        "de.json",
        r#"{"java": "Dateien", "ruby": "Dateien", "ruby2": "Preis"}"#,
    );
    assert_eq!(
        project.problems(),
        [
            "placeholders de java",
            "placeholders de ruby",
            "placeholders de ruby2"
        ]
    );
}

#[test]
fn a_named_reference_counts_for_catalogs_too() {
    let project = Project::new();
    let texts = json!({"en": unit("Hi %@"), "de": unit("Hallo"), "fr": unit("Salut")});
    project.write(
        "L.xcstrings",
        catalog(json!({"hi": {"localizations": texts}})),
    );
    assert_eq!(
        project.problems(),
        ["placeholders de hi", "placeholders fr hi"]
    );
    let report = project.run("", &["--ref", "de", "--format", "json"]);
    assert_eq!(problems(&report), ["placeholders en hi"]);
}

#[test]
fn a_fuzzy_translation_is_not_used_by_gettext() {
    let project = Project::new();
    project.write(
        "de.po",
        "#, fuzzy\nmsgid \"Open\"\nmsgstr \"Öffnen\"\n\nmsgid \"Close\"\nmsgstr \"Zu\"\n",
    );
    assert_eq!(project.problems(), ["untranslated de Open"]);
}

#[test]
fn every_report_names_what_was_not_checked() {
    let project = Project::new();
    project.write("en.json", r#"{"a": "Text"}"#);
    project.write("de.json", r#"{"a": "Wort"}"#);
    project.write("x/fr.json", r#"{"a": "Mot"}"#);
    for format in ["terminal", "json", "junit"] {
        let report = project.run("", &["--format", format]);
        assert_eq!(report.code, 0);
        assert!(
            report.stdout.contains("x/fr.json"),
            "{format}: {}",
            report.stdout
        );
    }
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_opened_is_an_error() {
    use std::os::unix::fs::PermissionsExt;
    let project = Project::new();
    project.write("en.json", r#"{"a": "Text"}"#);
    project.write("de.json", r#"{"a": "Wort"}"#);
    project.write("data/x.json", "{}");
    let folder = project.0.path().join("data");
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o000)).unwrap();
    let report = project.run("", &["--format", "json"]);
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(problems(&report), ["parse-errors en -"]);
    assert!(report.stdout.contains("data"), "{}", report.stdout);
}

#[test]
fn a_message_can_name_the_number_instead_of_the_form() {
    // `=1` is the same as `one` where that is only for 1.
    let project = Project::new();
    project.write(
        "en.json",
        r##"{"n": "{count, plural, =1 {# file} other {# files}}"}"##,
    );
    project.write(
        "de.json",
        r##"{"n": "{count, plural, =1 {# Datei} other {# Dateien}}"}"##,
    );
    assert_eq!(project.problems(), Vec::<String>::new());
    project.write(
        "ru.json",
        r##"{"n": "{count, plural, =1 {# файл} other {# файла}}"}"##,
    );
    assert_eq!(project.problems(), ["plural-requirements ru n"]);
}

#[test]
fn references_to_other_texts_need_no_translation() {
    let project = Project::new();
    project.write("res/values/strings.xml", r#"<resources><string name="a">Text</string><string name="b">@string/a</string><string-array name="c"><item>@string/a</item></string-array></resources>"#);
    project.write(
        "res/values-de/strings.xml",
        r#"<resources><string name="a">Wort</string></resources>"#,
    );
    assert_eq!(project.problems(), Vec::<String>::new());
}

#[test]
fn drawings_are_not_listed() {
    let project = Project::new();
    project.write("res/values/strings.xml", ANDROID_A);
    project.write("res/values-de/strings.xml", ANDROID_DE);
    for name in ["fade.xml", "fade_in.xml", "button.xml"] {
        project.write(&format!("res/drawable/{name}"), "<shape/>");
    }
    project.write(
        "src/keys.ts",
        "export const po = `msgid \"a\"\nmsgstr \"b\"`;",
    );
    assert_eq!(project.not_checked(), "[]");
}

#[test]
fn code_in_a_document_is_no_placeholder() {
    let project = Project::new();
    project.write(
        "en/guide.md",
        "# Use\n\n```js\nfetch(url, {headers})\n```\n",
    );
    project.write("de/guide.md", "# Nutzung\n\nSiehe unten.\n");
    assert_eq!(project.problems(), Vec::<String>::new());
}

#[test]
fn a_script_that_puts_its_texts_together_is_listed() {
    let project = Project::new();
    project.write(
        "locales/en/index.ts",
        "import a from './a';\nexport default { a };\n",
    );
    project.write(
        "locales/de/index.ts",
        "import a from './a';\nexport default { a };\n",
    );
    project.write("locales/en/a.json", r#"{"t": "Text"}"#);
    project.write("locales/de/a.json", r#"{"t": "Wort"}"#);
    assert_eq!(project.problems(), Vec::<String>::new());
    assert!(project.not_checked().contains("index.ts"));
    // One that is only broken is an error.
    project.write(
        "locales/en/index.ts",
        "export default { a: 'x', b: 'y' };\n",
    );
    project.write("locales/de/index.ts", "export default { a: 'x' b: 'y' };\n");
    assert_eq!(project.problems(), ["parse-errors de -"]);
}

#[test]
fn a_noun_that_never_changes_needs_one_form() {
    // "1 dosya, 5 dosya"
    let project = Project::new();
    project.write(
        "en.json",
        r##"{"n": "{count, plural, one {# file} other {# files}}"}"##,
    );
    project.write("tr.json", r##"{"n": "{count, plural, other {# dosya}}"}"##);
    assert_eq!(project.problems(), Vec::<String>::new());
    project.write(
        "de.json",
        r##"{"n": "{count, plural, other {# Dateien}}"}"##,
    );
    assert_eq!(project.problems(), ["plural-requirements de n"]);
}

#[test]
fn a_message_needs_the_forms_of_whole_numbers() {
    // Czech has "many" for 1.5 files, which no count is.
    let project = Project::new();
    project.write(
        "en.json",
        r##"{"n": "{count, plural, one {# file} other {# files}}"}"##,
    );
    project.write(
        "cs.json",
        r##"{"n": "{count, plural, one {# soubor} few {# soubory} other {# souborů}}"}"##,
    );
    assert_eq!(project.problems(), Vec::<String>::new());
    project.write(
        "cs.json",
        r##"{"n": "{count, plural, one {# soubor} other {# souborů}}"}"##,
    );
    assert_eq!(project.problems(), ["plural-requirements cs n"]);
}

#[test]
fn quoted_braces_of_icu_are_no_placeholders() {
    let project = Project::new();
    project.write(
        "en.json",
        r#"{"a": "in values-'{'locale'}'/ of {app}", "b": "Delete '{name}'?"}"#,
    );
    project.write(
        "de.json",
        r#"{"a": "unter values-'{locale}'/ von {app}", "b": "Löschen?"}"#,
    );
    assert_eq!(project.problems(), ["placeholders de b"]);
}
