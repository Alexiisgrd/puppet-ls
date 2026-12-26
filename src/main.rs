mod agent;
mod builtins;
mod complete;
mod data;
mod docs;
mod epp;
mod erb;
mod fix;
mod index;
mod lexer;
mod lint;
mod nav;
mod parser;
mod sem;
mod server;
mod style;
mod types;
#[cfg(test)]
mod tests;

use agent::{LintConfig, Project};
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "puppet-ls : linter, serveur de langage et outils pour Puppet / OpenVox

Éditeur :
  puppet-ls [--stdio]                      serveur LSP

Vérifier et corriger :
  puppet-ls lint [options] CHEMIN...       .pp, .epp, .erb, YAML Hiera, metadata.json
  puppet-ls fix [--write] CHEMIN...        corrections sûres (diff sans --write)

Interroger le projet (réponses en JSON) :
  puppet-ls describe NOM                   paramètres, types et documentation
  puppet-ls symbols [TEXTE]                classes, defines, fonctions, types
  puppet-ls definition CIBLE
  puppet-ls references CIBLE
  puppet-ls rename CIBLE NOUVEAU [--write]

CIBLE : un nom (classe, classe::param, fonction) ou fichier:ligne:colonne.

Options :
  --openvox 8|9          version visée (défaut : 9) ; --target est équivalent
  --root DOSSIER         projet ou modules à indexer (répétable)
  --format text|json     sortie de lint
  --errors-only          n'affiche que les erreurs
  --NOM-check            active une règle optionnelle
  --no-NOM-check         désactive une règle
  --stdin-filename F -   lit le contenu de F sur l'entrée standard";

#[derive(Default)]
struct Args {
    cfg: LintConfig,
    words: Vec<String>,
    errors_only: bool,
    json: bool,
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
    let (mut report, files) = agent::lint_paths(&paths, text.as_deref(), &cfg)?;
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
    let index = agent::index_for(&paths, &a.cfg);
    if let Some(text) = text {
        // Utilisé par « :ALEFix » : le texte corrigé sort sur la sortie standard.
        let (_, new, _) = agent::fix_path(&paths[0], Some(&text), &a.cfg, &index, false)?;
        print!("{new}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut files = Vec::new();
    for p in paths {
        agent::collect(p, &mut files, 0);
    }
    let mut total = 0;
    for f in files.iter().filter(|f| f.extension().is_some_and(|x| x == "pp")) {
        let (old, new, n) = agent::fix_path(f, None, &a.cfg, &index, a.write)?;
        if n > 0 && !a.write {
            print!("{}", agent::diff(&f.display().to_string(), &old, &new));
        }
        total += n;
    }
    eprintln!("{total} correction(s) {}", if a.write { "appliquée(s)" } else { "possible(s) ; --write pour les appliquer" });
    Ok(ExitCode::SUCCESS)
}

fn roots(a: &Args) -> Result<Vec<PathBuf>, String> {
    if !a.cfg.roots.is_empty() {
        return Ok(a.cfg.roots.clone());
    }
    let here = std::env::current_dir().map_err(|e| e.to_string())?;
    Ok(vec![agent::project_root(&here.join("_")).unwrap_or(here)])
}

fn run_query(command: &str, a: Args) -> Result<ExitCode, String> {
    let mut project = Project::new(&roots(&a)?, &a.cfg.version);
    let word = |i: usize| a.words.get(i).map(String::as_str).ok_or("argument manquant (voir --help)");
    let value = match command {
        "describe" => project.describe(word(0)?)?,
        "symbols" => project.symbols(a.words.first().map_or("", String::as_str)),
        "definition" => project.definition(word(0)?)?,
        "references" => project.references(word(0)?)?,
        _ => project.rename(word(0)?, word(1)?, a.write)?,
    };
    println!("{}", serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?);
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or(&[]);
    let result = match args.first().map(String::as_str) {
        Some("lint") => parse_args(rest).and_then(run_lint),
        Some("fix") => parse_args(rest).and_then(run_fix),
        Some(c @ ("describe" | "symbols" | "definition" | "references" | "rename")) => parse_args(rest).and_then(|a| run_query(c, a)),
        Some("--version" | "-V") => {
            println!("puppet-ls {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        Some("--help" | "-h") => {
            println!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        None | Some("--stdio") => server::run().map(|_| ExitCode::SUCCESS).map_err(|e| e.to_string()),
        Some(a) => Err(format!("commande inconnue : {a}\n{HELP}")),
    };
    result.unwrap_or_else(|e| {
        eprintln!("puppet-ls : {e}");
        ExitCode::from(2)
    })
}
