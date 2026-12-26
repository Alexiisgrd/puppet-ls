use puppet_analysis::builtins;
use puppet_analysis::check::{self, LintConfig};
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "puppet-lint-rs : linter et correcteur pour Puppet / OpenVox

  puppet-lint-rs [options] CHEMIN...       .pp, .epp, .erb, YAML Hiera, metadata.json
  puppet-lint-rs --fix [--write] CHEMIN... corrections sûres (diff sans --write)

Options :
  --openvox 8|9          version visée (défaut : 9) ; --target est équivalent
  --root DOSSIER         projet ou modules à indexer (répétable)
  --format text|json     sortie
  --errors-only          n'affiche que les erreurs
  --NOM-check            active une règle optionnelle
  --no-NOM-check         désactive une règle
  --stdin-filename F -   lit le contenu de F sur l'entrée standard

Code de sortie : 0 sans erreur, 1 avec des erreurs (ou un signalement en JSON),
2 si la commande est fausse.";

#[derive(Default)]
struct Args {
    cfg: LintConfig,
    words: Vec<String>,
    errors_only: bool,
    json: bool,
    fix: bool,
    write: bool,
    stdin_name: Option<String>,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut out = Args::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |what: &str| it.next().cloned().ok_or(format!("{a} attend {what}"));
        match a.as_str() {
            "--openvox" | "--target" => out.cfg.version = value("8 ou 9")?,
            "--root" => out.cfg.roots.push(PathBuf::from(value("un dossier")?)),
            "--format" => out.json = value("text ou json")? == "json",
            "--stdin-filename" => out.stdin_name = Some(value("un nom de fichier")?),
            "--errors-only" => out.errors_only = true,
            "--fix" => out.fix = true,
            "--write" => out.write = true,
            s if s.starts_with("--no-") && s.ends_with("-check") => {
                out.cfg.disabled.insert(s[5..s.len() - 6].to_string());
            }
            s if s.starts_with("--") && s.ends_with("-check") => {
                out.cfg.disabled.remove(&s[2..s.len() - 6]);
            }
            s if s.starts_with('-') && s != "-" => return Err(format!("option inconnue : {s}")),
            s => out.words.push(s.to_string()),
        }
    }
    Ok(out)
}

fn stdin() -> Result<String, String> {
    let mut bytes = Vec::new();
    std::io::stdin().take(5_000_000).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|_| "l'entrée standard n'est pas en UTF-8".into())
}

/// Entrées d'une commande : des chemins, ou « - » nommé par --stdin-filename.
fn inputs(a: &Args) -> Result<(Vec<PathBuf>, Option<String>), String> {
    if a.words.iter().any(|w| w == "-") {
        let name = a.stdin_name.clone().unwrap_or_else(|| "stdin.pp".into());
        return Ok((vec![PathBuf::from(name)], Some(stdin()?)));
    }
    if a.words.is_empty() {
        return Err("aucun fichier à analyser".into());
    }
    Ok((a.words.iter().map(PathBuf::from).collect(), None))
}

fn run_lint(a: Args) -> Result<ExitCode, String> {
    let mut cfg = LintConfig { version: a.cfg.version.clone(), roots: a.cfg.roots.clone(), disabled: a.cfg.disabled.clone() };
    cfg.roots.push(std::env::current_dir().map_err(|e| e.to_string())?);
    let (paths, text) = inputs(&a)?;
    let (mut report, files) = check::lint_paths(&paths, text.as_deref(), &cfg)?;
    if a.errors_only {
        report.retain(|d| d["severity"] == "error");
    }
    let errors = report.iter().filter(|d| d["severity"] == "error").count();
    if a.json {
        let failed = !report.is_empty();
        println!("{}", Value::Array(report));
        return Ok(ExitCode::from(u8::from(failed)));
    }
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    for d in &report {
        println!("{}:{}:{}: {}: [{}] {}", s(&d["file"]), d["line"], d["column"], s(&d["severity"]), s(&d["code"]), s(&d["message"]));
    }
    eprintln!("{files} fichier(s), {} signalement(s) dont {errors} erreur(s) (OpenVox {})", report.len(), builtins::load(&cfg.version).version);
    Ok(ExitCode::from(u8::from(errors > 0)))
}

fn run_fix(mut a: Args) -> Result<ExitCode, String> {
    let (paths, text) = inputs(&a)?;
    // Depuis un éditeur, le dossier courant est quelconque : seul le projet du fichier compte.
    if text.is_none() {
        a.cfg.roots.push(std::env::current_dir().map_err(|e| e.to_string())?);
    }
    let index = check::index_for(&paths, &a.cfg);
    if let Some(text) = text {
        // Pour les éditeurs : le texte corrigé sort sur la sortie standard.
        let (_, new, _) = check::fix_path(&paths[0], Some(&text), &a.cfg, &index, false)?;
        print!("{new}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut files = Vec::new();
    for p in paths {
        check::collect(p, &mut files, 0);
    }
    let mut total = 0;
    for f in files.iter().filter(|f| f.extension().is_some_and(|x| x == "pp")) {
        let (old, new, n) = check::fix_path(f, None, &a.cfg, &index, a.write)?;
        if n > 0 && !a.write {
            print!("{}", check::diff(&f.display().to_string(), &old, &new));
        }
        total += n;
    }
    eprintln!("{total} correction(s) {}", if a.write { "appliquée(s)" } else { "possible(s) ; --write pour les appliquer" });
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("--version" | "-V") => {
            println!("puppet-lint-rs {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        Some("--help" | "-h") | None => {
            println!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        _ => parse_args(&args).and_then(|a| if a.fix { run_fix(a) } else { run_lint(a) }),
    };
    result.unwrap_or_else(|e| {
        eprintln!("puppet-lint-rs : {e}");
        ExitCode::from(2)
    })
}
