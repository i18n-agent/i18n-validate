use std::path::Path;
use std::process;

use i18n_validate::diagnostic::Severity;
use i18n_validate::{cli, config, discovery, report, validate};

fn main() {
    let args = cli::parse();
    match run(&args) {
        Ok(has_errors) => {
            if has_errors {
                process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("Error: {e}");
            process::exit(2);
        }
    }
}

fn run(args: &cli::Args) -> Result<bool, Box<dyn std::error::Error>> {
    let config = config::resolve(args)?;
    let path = Path::new(&args.path);
    let ctx = discovery::discover(path, &config)?;
    let diagnostics = validate::run_all(&ctx);
    // A project in which nothing was compared has not passed.
    if ctx.compared() == 0 && !diagnostics.iter().any(|d| d.severity == Severity::Error) {
        return Err(nothing_checked(&ctx, path).into());
    }
    let has_errors = report::render(&diagnostics, &ctx, &config, args)?;
    Ok(has_errors)
}

fn nothing_checked(ctx: &discovery::ValidationContext, path: &Path) -> String {
    if ctx.not_checked.is_empty() {
        return format!(
            "Nothing was checked: no translation files found in {}",
            path.display()
        );
    }
    format!(
        "Nothing was checked: {}. The reference language is {}, name another one with --ref",
        ctx.not_checked.join(", "),
        ctx.ref_lang
    )
}
