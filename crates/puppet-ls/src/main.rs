mod complete;
mod docs;
mod nav;
mod project;
mod server;
#[cfg(test)]
mod tests;

// The analysis modules, at the root of the crate like the modules above.
pub use puppet_analysis::{builtins, check, data, epp, erb, fix, index, lexer, lint, parser, sem, style, types};

use project::Project;
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "puppet-ls : serveur de langage et outils pour Puppet / OpenVox

Éditeur :
  puppet-ls [--stdio]                      serveur LSP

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

Le linter est un programme à part : puppet-lint-rs.";

#[derive(Default)]
struct Args {
    version: Option<String>,
    roots: Vec<PathBuf>,
    words: Vec<String>,
    write: bool,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut out = Args::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |what: &str| it.next().cloned().ok_or(format!("{a} attend {what}"));
        match a.as_str() {
            "--openvox" | "--target" => out.version = Some(value("8 ou 9")?),
            "--root" => out.roots.push(PathBuf::from(value("un dossier")?)),
            "--write" => out.write = true,
            s if s.starts_with('-') => return Err(format!("option inconnue : {s}")),
            s => out.words.push(s.to_string()),
        }
    }
    Ok(out)
}

fn roots(a: &Args) -> Result<Vec<PathBuf>, String> {
    if !a.roots.is_empty() {
        return Ok(a.roots.clone());
    }
    let here = std::env::current_dir().map_err(|e| e.to_string())?;
    Ok(vec![check::project_root(&here.join("_")).unwrap_or(here)])
}

fn run_query(command: &str, a: Args) -> Result<ExitCode, String> {
    let version = a.version.clone().unwrap_or_else(|| "9".into());
    let mut project = Project::new(&roots(&a)?, &version);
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
        Some("lint" | "fix") => Err("le linter est maintenant un programme à part : puppet-lint-rs".into()),
        Some(a) => Err(format!("commande inconnue : {a}\n{HELP}")),
    };
    result.unwrap_or_else(|e| {
        eprintln!("puppet-ls : {e}");
        ExitCode::from(2)
    })
}
