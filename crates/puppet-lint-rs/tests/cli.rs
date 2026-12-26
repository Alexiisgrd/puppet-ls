//! The command line of puppet-lint-rs, run as a user would.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const MANIFEST: &str = "# @summary A shop\nclass shop {\n  file { '/etc/shop.conf':\n    ensure => file,\n    modee  => '0644',\n  }\n}\n";

/// A Puppet project in a temporary directory.
fn project(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("puppet-lint-rs-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("shop/manifests")).unwrap();
    std::fs::write(
        root.join("shop/metadata.json"),
        r#"{"name": "me-shop", "version": "1.0.0", "author": "me", "license": "MIT", "summary": "s", "source": "s", "dependencies": []}"#,
    )
    .unwrap();
    std::fs::write(root.join("shop/manifests/init.pp"), MANIFEST).unwrap();
    root
}

/// The linter with a clean environment for the language, and `env` added.
fn lint(root: &PathBuf, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_puppet-lint-rs"));
    cmd.args(args).current_dir(root);
    for var in ["PUPPET_LS_LANG", "LC_ALL", "LC_MESSAGES", "LANG"] {
        cmd.env_remove(var);
    }
    cmd.envs(env.iter().copied());
    cmd.output().unwrap()
}

/// Standard output and error, with "/" in the paths on Windows too.
fn text(out: &Output) -> String {
    (String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)).replace('\\', "/")
}

#[test]
fn english_by_default() {
    let root = project("en");
    let out = lint(&root, &["shop/manifests/init.pp"], &[]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let t = text(&out);
    assert!(t.contains("shop/manifests/init.pp:5:5: error: [unknown-parameter] \"modee\" is not a parameter of file"), "{t}");
    assert!(t.contains("1 file(s), 1 finding(s), 1 error(s)"), "{t}");
}

#[test]
fn french_from_the_environment() {
    let root = project("fr");
    for env in [[("PUPPET_LS_LANG", "fr")], [("LANG", "fr_FR.UTF-8")]] {
        let t = text(&lint(&root, &["shop/manifests/init.pp"], &env));
        assert!(t.contains("« modee » n'est pas un paramètre de file"), "{env:?}: {t}");
        assert!(t.contains("1 fichier(s), 1 signalement(s) dont 1 erreur(s)"), "{env:?}: {t}");
    }
    // PUPPET_LS_LANG wins over LANG.
    let t = text(&lint(&root, &["shop/manifests/init.pp"], &[("LANG", "fr_FR.UTF-8"), ("PUPPET_LS_LANG", "en")]));
    assert!(t.contains("is not a parameter of file"), "{t}");
}

#[test]
fn json_from_the_standard_input() {
    let root = project("json");
    let mut child = Command::new(env!("CARGO_BIN_EXE_puppet-lint-rs"))
        .args(["--format", "json", "--stdin-filename", "shop/manifests/init.pp", "-"])
        .current_dir(&root)
        .env("PUPPET_LS_LANG", "en")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(MANIFEST.replace("modee  =>", "mode   =>").as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    // The buffer, not the file on disk, is checked: nothing to say.
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "[]");
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn fix_shows_a_diff_then_writes() {
    let root = project("fix");
    std::fs::write(root.join("shop/manifests/init.pp"), "# @summary A shop\nclass shop {\n  $a = \"x\"\n  notice($a)\n}\n").unwrap();
    let out = lint(&root, &["--fix", "shop/manifests/init.pp"], &[]);
    assert!(text(&out).contains("+  $a = 'x'"), "{}", text(&out));
    assert!(std::fs::read_to_string(root.join("shop/manifests/init.pp")).unwrap().contains("\"x\""));
    lint(&root, &["--fix", "--write", "shop/manifests/init.pp"], &[]);
    assert!(std::fs::read_to_string(root.join("shop/manifests/init.pp")).unwrap().contains("'x'"));
}

#[test]
fn version_help_and_wrong_options() {
    let root = project("misc");
    let out = lint(&root, &["--version"], &[]);
    assert_eq!(text(&out).trim(), format!("puppet-lint-rs {}", env!("CARGO_PKG_VERSION")));
    assert!(text(&lint(&root, &["--help"], &[])).contains("linter and fixer for Puppet"));
    let out = lint(&root, &["--nope"], &[]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out).contains("unknown option: --nope"), "{}", text(&out));
}
