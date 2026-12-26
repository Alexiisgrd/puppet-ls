use crate::builtins;
use crate::complete::{Item, Request, complete};
use crate::index::Index;
use crate::lint::{Options, lint};
use crate::parser::parse;
use std::collections::HashSet;
use std::path::Path;

fn project() -> Index {
    let mut i = Index::default();
    i.update(
        Path::new("/p/modules/boum/manifests/explosion.pp"),
        "# Fait tout sauter.\n# @param force La puissance.\nclass boum::explosion (\n  Integer $force,\n  Boolean $bruit = true,\n) {\n}\n",
    );
    i.update(Path::new("/p/modules/boum/manifests/charge.pp"), "define boum::charge (String $poids, $meche = 1) {}\n");
    i
}

/// Completes at the position of the "|".
fn at(code: &str) -> Vec<Item> {
    let cursor = code.find('|').expect("curseur");
    let src = format!("{}{}", &code[..cursor], &code[cursor + 1..]);
    let b = builtins::load("9");
    let index = project();
    complete(&Request { src: &src, cursor, builtins: &b, index: &index })
}

fn words(code: &str) -> Vec<String> {
    at(code).into_iter().map(|i| i.word).collect()
}

fn has(code: &str, w: &str) {
    let got = words(code);
    assert!(got.iter().any(|x| x == w), "{code:?}: \"{w}\" missing from {got:?}");
}

#[test]
fn keywords_and_classes() {
    has("cl|", "class");
    let items = at("class a {\n  expl|\n}\n");
    let e = items.iter().find(|i| i.full == "boum::explosion").expect("explosion");
    assert_eq!(e.word, "explosion");
    assert_eq!(e.prefix.as_ref().map(|p| p.1.as_str()), Some("boum::"));
}

#[test]
fn class_names_by_context() {
    for code in [
        "include expl|",
        "class a {\n  include stdlib, expl|\n}",
        "require expl|",
        "contain('expl|",
        "class { 'expl|",
        "Class['expl|",
        "class b inherits expl| {}",
    ] {
        has(code, "explosion");
    }
    has("include boum::ex|", "explosion");
    has("include bo|", "boum::explosion");
    has("include |", "boum::explosion");
}

#[test]
fn attributes_and_values() {
    has("class { 'boum::explosion':\n  fo|", "force => ");
    let w = words("class { 'boum::explosion':\n  force => 1,\n  |\n}");
    assert!(w.contains(&"bruit => ".to_string()) && !w.contains(&"force => ".to_string()), "{w:?}");
    has("boum::charge { 'x':\n  po|", "poids => ");
    has("file { '/tmp/a':\n  ens|", "ensure => ");
    has("file { '/tmp/a':\n  ensure => dir|", "directory");
    has("service { 'x':\n  ensure => running,\n  subs|\n}", "subscribe => ");
}

#[test]
fn variables_and_facts() {
    has("class a ($nom) {\n  $autre = 1\n  notice($no|)\n}", "$nom");
    has("class a ($nom) {\n  notice(\"${no|\n}", "nom");
    has("$x = $facts['netw|", "networking");
    let w = words("class a { $secret = 1 }\nclass b { notice($sec|) }");
    assert!(w.is_empty(), "{w:?}");
}

#[test]
fn nothing_in_comments_or_strings() {
    assert!(words("# cl|").is_empty());
    assert!(words("notice('cl|").is_empty());
}

fn checks(src: &str) -> Vec<&'static str> {
    let b = builtins::load("8");
    let index = project();
    let off = HashSet::from(["documentation".to_string()]);
    let o = Options { builtins: &b, index: &index, path: None, disabled: &off };
    lint(src, &o).into_iter().map(|d| d.check).collect()
}

#[test]
fn valid_constructs() {
    let src = r#"class a (Optional[String[1]] $x = undef) {
  File { mode => '0644' }
  file { '/a': ensure => file, require => Class['boum::charge'], }
  File['/a'] { * => { 'owner' => 'root' }, }
  [1, 2].each |$i| { notice($i) }
  $y = $x ? {
    /^(a|b)/ => 1,
    default  => 2,
  }
  case $y { 1, 2: {} default: {} }
  Package <| tag == 'w' |> -> Service <<| |>>
  $t = @("END"/L)
    bonjour ${x} \
    | - END
  unless $x { fail 'non' }
  Service['a'] -> $x
  $z = $y ? 1 => 2
  notify { 'n': , }
  notify { "${default} ${1} ${x[0]} ${x.upcase}": }
}
"#;
    assert_eq!(parse(src).error, None);
}

#[test]
fn finds_the_problems() {
    for (src, check) in [
        ("class a {\n  file { '/a':\n", "syntax"),
        ("boum::charge { 'x': }\n", "missing-required-parameter"),
        ("boum::charge { 'x': poids => '1', taille => 2 }\n", "unknown-parameter"),
        ("file { '/a': ensur => file }\n", "unknown-parameter"),
        ("include boum::explosoin\n", "unknown-class"),
        ("$a = \"texte\"\n", "double_quoted_strings"),
        ("$a = $::osfamily\n", "legacy_facts"),
        ("$a = hiera('x')\n", "deprecated_function"),
        ("$a = 1\n$a = 2\n", "reassignment"),
        ("file { '/a': mode => 644 }\n", "unquoted_file_mode"),
        ("$a = \"${facts['os'['x']}\"\n", "syntax"),
        ("if $a = 1 { }\n", "syntax"),
        ("notify { 'a': ; message => 'x' }\n", "syntax"),
        ("$a\n$b = 1\n", "syntax"),
    ] {
        let got = checks(src);
        assert!(got.contains(&check), "{src:?} : {check} absent de {got:?}");
    }
    assert!(checks("$a = \"x\" # lint:ignore:double_quoted_strings\n").is_empty());
}

#[test]
fn partial_input_without_panic() {
    // The same stack as the program (8 MB): a test thread only has 2.
    std::thread::Builder::new().stack_size(8 << 20).spawn(partial_input).unwrap().join().unwrap();
}

fn partial_input() {
    let src = "# é\nclass a (String $x = 'é') {\n  file { \"/é/${x}\":\n    ensure => present,\n  }\n  $h = { 'k' => [1, 2] }\n  $s = @(E)\n  é\n  | E\n}\n";
    for i in (0..=src.len()).filter(|i| src.is_char_boundary(*i)) {
        checks(&src[..i]);
        let code = format!("{}|{}", &src[..i], &src[i..]);
        at(&code);
    }
    checks(&"[".repeat(100_000));
    checks(&"class a { ".repeat(20_000));
    checks(&"!".repeat(100_000));
}

/// Project written in a temporary directory, with its index.
fn disk(name: &str, files: &[(&str, &str)]) -> (std::path::PathBuf, Index) {
    let root = std::env::temp_dir().join(format!("puppet-ls-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (file, text) in files {
        let p = root.join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    let mut index = Index::default();
    index.add_root(root.clone());
    index.refresh();
    (root, index)
}

fn codes(root: &Path, index: &Index, file: &str) -> Vec<&'static str> {
    let path = root.join(file);
    let src = std::fs::read_to_string(&path).unwrap();
    let b = builtins::load("9");
    let off = HashSet::new();
    let o = Options { builtins: &b, index, path: Some(&path), disabled: &off };
    lint(&src, &o).into_iter().map(|d| d.check).collect()
}

#[test]
fn templates_files_and_data() {
    let (root, index) = disk(
        "epp",
        &[
            ("metadata.json", "{\"name\":\"a-zoo\",\"dependencies\":[]}"),
            ("templates/cage.epp", "<%- | String $animal, Boolean $open = undef | -%>\n<%= $animal %>\n"),
            ("data/common.yaml", "---\nzoo::feed::food: hay\nzoo::feed::fod: x\nzoo::feed::count: many\n"),
            ("manifests/feed.pp", "# @summary f\nclass zoo::feed (String $food, Integer $count = 1) {\n}\n"),
            (
                "manifests/init.pp",
                "# @summary z\nclass zoo {\n  include zoo::feed\n  file { '/a':\n    content => epp('zoo/cage.epp', { 'animal' => 4, 'size' => 1 }),\n  }\n  file { '/b':\n    source => 'puppet:///modules/zoo/absent',\n  }\n}\n",
            ),
        ],
    );
    let got = codes(&root, &index, "manifests/init.pp");
    for want in ["type-mismatch", "epp-unknown-parameter", "missing-file"] {
        assert!(got.contains(&want), "{want} absent de {got:?}");
    }
    assert!(!got.contains(&"missing-required-parameter"), "Hiera fournit la valeur : {got:?}");
    assert_eq!(codes(&root, &index, "templates/cage.epp"), Vec::<&str>::new());
    assert_eq!(codes(&root, &index, "data/common.yaml"), ["hiera-unknown-key", "hiera-type-mismatch"]);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn rules_with_other_names() {
    let (root, index) = disk(
        "regles",
        &[
            ("metadata.json", "{\"name\":\"a-lab\",\"dependencies\":[]}"),
            (
                "manifests/init.pp",
                "# @summary l\nclass lab {\n  $toTal = 1\n  $msg = \"n=$toTal-fin\"\n  concat { '/c': mode => '750' }\n  case $msg {\n    Linux: {}\n    default: {}\n  }\n  nosuch::thing { 'x': }\n  if defined(Class['lab::peut_etre']) { include lab::peut_etre }\n  notice($msg, $ailleurs)\n}\n",
            ),
        ],
    );
    let got = codes(&root, &index, "manifests/init.pp");
    for want in ["variable_is_lowercase", "variables_not_enclosed", "file_mode", "unquoted_string_in_case", "unknown-resource-type", "variable_scope"] {
        assert!(got.contains(&want), "{want} absent de {got:?}");
    }
    assert!(!got.contains(&"unknown-class"), "guarded by defined(): {got:?}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn renaming_follows_scopes() {
    use crate::nav::{Key, occurrences};
    let base = "# @summary b\n# @param size taille\nclass farm (\n  Integer $size = 1,\n) {\n  $x = [1].map |$size| { $size }\n  notice(\"${size}\")\n}\n";
    let child = "class farm::barn inherits farm {\n  notice($size, $farm::size)\n}\n";
    let user = "class { 'farm': size => 2 }\nnotice($farm::barn::size, 'pas $size')\n";
    let (root, index) = disk("nav", &[("manifests/init.pp", base), ("manifests/barn.pp", child), ("manifests/user.pp", user)]);
    let b = builtins::load("9");
    let key = Key::Member("farm".into(), "size".into());
    let count = |file: &str, src: &str| {
        let found = occurrences(&root.join(file), src, &index, &b);
        found.iter().filter(|o| o.key == key).inspect(|o| assert_eq!(&src[o.s..o.e], "size")).count()
    };
    // @param, declaration and "${size}"; neither the lambda nor its use.
    assert_eq!(count("manifests/init.pp", base), 3);
    assert_eq!(count("manifests/barn.pp", child), 2);
    // The attribute of class{} and the inherited variable read by the name of the child.
    assert_eq!(count("manifests/user.pp", user), 2);
    let _ = std::fs::remove_dir_all(root);
}

/// Project written on disk, asked as an editor would.
struct Disk {
    root: std::path::PathBuf,
}

impl Disk {
    fn new(name: &str, files: &[(&str, &str)]) -> Disk {
        let root = std::env::temp_dir().join(format!("puppet-ls-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (path, text) in files {
            let p = root.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        Disk { root: crate::paths::canonical(&root).unwrap() }
    }

    /// Request at the position ("¦") put in `code`, the content given to the file `file`.
    fn ask(&self, method: &str, file: &str, code: &str) -> serde_json::Value {
        let cursor = code.find('¦').expect("curseur");
        let text = format!("{}{}", &code[..cursor], &code[cursor + '¦'.len_utf8()..]);
        let path = self.root.join(file);
        let mut session = crate::server::Session::new(std::slice::from_ref(&self.root), "9");
        session.open(&path, &text);
        let head = &text[..cursor];
        let line = head.matches('\n').count();
        let character = head[head.rfind('\n').map_or(0, |p| p + 1)..].encode_utf16().count();
        let params = serde_json::json!({"textDocument": {"uri": crate::server::path_to_uri(&path)}, "position": {"line": line, "character": character}, "context": {"includeDeclaration": true}});
        session.request(method, &params).unwrap()
    }

    fn labels(&self, file: &str, code: &str) -> Vec<String> {
        let r = self.ask("textDocument/completion", file, code);
        let items = r.as_array().or_else(|| r["items"].as_array()).cloned().unwrap_or_default();
        items.iter().map(|i| i["label"].as_str().unwrap_or("").to_string()).collect()
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const INIT: &str = "class web (\n  Integer $port = 80,\n  Enum['on','off'] $mode = 'on',\n  Boolean $tls = false,\n) {\n  $docroot = '/srv'\n  file { '/x': content => template('web/site.erb') }\n  file { '/y': content => epp('web/n.epp', { 'port' => $port }) }\n}\n";

fn site(name: &str) -> Disk {
    Disk::new(
        name,
        &[
            ("metadata.json", "{\"name\": \"me-web\", \"version\": \"1.0.0\"}"),
            ("manifests/init.pp", INIT),
            ("templates/site.erb", "listen <%= @port %>\n"),
            ("templates/n.epp", "<%- | Integer $port | -%>\nlisten <%= $port %>\n"),
            ("data/common.yaml", "---\nweb::port: 8080\n"),
        ],
    )
}

#[test]
fn erb_completes_the_variables_of_the_class() {
    let d = site("erb");
    let words = d.labels("templates/site.erb", "a <%= @d¦ %>\n");
    assert!(words.iter().any(|w| w.ends_with("docroot")), "{words:?}");
    let words = d.labels("templates/site.erb", "a <%= @¦ %>\n");
    assert!(words.iter().any(|w| w.ends_with("port")) && words.iter().any(|w| w.ends_with("mode")), "{words:?}");
    let words = d.labels("templates/site.erb", "texte @¦ hors balise\n");
    assert!(words.is_empty(), "{words:?}");
}

#[test]
fn erb_goes_to_definition_and_hovers() {
    let d = site("erbdef");
    let found = d.ask("textDocument/definition", "templates/site.erb", "a <%= @doc¦root %>\n");
    assert!(found["uri"].as_str().unwrap().ends_with("manifests/init.pp"), "{found}");
    assert_eq!(found["range"]["start"]["line"], 5);
    let hover = d.ask("textDocument/hover", "templates/site.erb", "a <%= @po¦rt %>\n");
    assert!(hover.to_string().contains("Integer"), "{hover}");
}

#[test]
fn epp_completes_the_template_parameters() {
    let d = site("epp");
    let words = d.labels("templates/n.epp", "<%- | Integer $port, String $proto = 'tcp' | -%>\nx <%= $p¦ %>\n");
    assert!(words.iter().any(|w| w.ends_with("port")) && words.iter().any(|w| w.ends_with("proto")), "{words:?}");
}

#[test]
fn hiera_completes_keys_and_values() {
    let d = site("hiera");
    let words = d.labels("data/common.yaml", "---\nweb::¦\n");
    assert!(words.iter().any(|w| w.contains("mode")), "{words:?}");
    let words = d.labels("data/common.yaml", "---\nweb::mode: ¦\n");
    assert!(words.iter().any(|w| w.contains("off")), "{words:?}");
    let words = d.labels("data/common.yaml", "---\nweb::tls: ¦\n");
    assert!(words.iter().any(|w| w.contains("true")), "{words:?}");
}

#[test]
fn hiera_hovers_and_goes_to_the_parameter() {
    let d = site("hierahover");
    let hover = d.ask("textDocument/hover", "data/common.yaml", "---\nweb::po¦rt: 8080\n");
    assert!(hover.to_string().contains("Integer"), "{hover}");
    let found = d.ask("textDocument/definition", "data/common.yaml", "---\nweb::po¦rt: 8080\n");
    assert!(found["uri"].as_str().unwrap().ends_with("manifests/init.pp"), "{found}");
}

#[test]
fn renaming_a_parameter_follows_templates_and_data() {
    let d = site("rename");
    let mut project = crate::project::Project::new(std::slice::from_ref(&d.root), "9");
    let done = project.rename("web::port", "listen_port", true).unwrap();
    // Native paths: "\\" on Windows.
    let files: std::collections::BTreeSet<String> = done["edits"].as_array().unwrap().iter().map(|e| e["file"].as_str().unwrap().replace('\\', "/")).collect();
    assert_eq!(files.into_iter().collect::<Vec<_>>(), ["data/common.yaml", "manifests/init.pp", "templates/site.erb"]);
    let read = |p: &str| std::fs::read_to_string(d.root.join(p)).unwrap();
    assert!(read("templates/site.erb").contains("@listen_port"));
    assert!(read("data/common.yaml").contains("web::listen_port: 8080"));
    assert!(read("manifests/init.pp").contains("{ 'port' => $listen_port }"));
}

#[test]
fn free_epp_signature_and_case_over_several_tags() {
    let e = crate::epp::parse_epp(
        "<%- | $a = 1, String $b | -%>\n<%- case $a { -%>\n<%- 1: { -%>\nx\n<%- } -%>\n<%- default: { -%>\ny\n<%- } -%>\n<%- } -%>\n<%= $b %>;\n",
    );
    assert!(e.parsed.error.is_none(), "{:?}", e.parsed.error);
    assert!(parse("$f = |$a = 1, $b| { $a }").error.is_some());
}

#[test]
fn hiera_adds_the_quotes_yaml_needs() {
    let d = site("quotes");
    let words = d.labels("data/common.yaml", "---\nweb::mode: ¦\n");
    assert_eq!(words, ["'on'", "'off'"]);
    let words = d.labels("data/common.yaml", "---\nweb::mode: 'o¦\n");
    assert_eq!(words, ["on", "off"]);
}

#[test]
fn hiera_null_keeps_the_default_value() {
    let d = site("null");
    let data = d.root.join("data/common.yaml");
    std::fs::write(&data, "---\nweb::port:\nweb::mode: on\n").unwrap();
    let (report, _) = crate::check::lint_paths(&[data], None, &Default::default()).unwrap();
    let lines: Vec<u64> = report.iter().map(|d| d["line"].as_u64().unwrap()).collect();
    assert_eq!(lines, [3], "{report:?}");
}

#[test]
fn heredocs_in_a_row_stay_fast_and_well_paired() {
    let debut = std::time::Instant::now();
    let _ = parse(&"x@(E)".repeat(8000));
    assert!(debut.elapsed() < std::time::Duration::from_secs(5), "{:?}", debut.elapsed());
    let p = parse("$a = [@(A), @(B)]\n  one\n  | A\n  two\n  | B\n$c = @(C)\n  x\n  | C\nnotice($a, $c)\n");
    assert!(p.error.is_none(), "{:?}", p.error);
}

#[test]
fn formatting_and_code_actions_fix_the_style() {
    let d = site("fix");
    let code = "¦$a = \"x\"\n";
    let edits = d.ask("textDocument/formatting", "manifests/a.pp", code);
    assert!(edits.to_string().contains("'x'"), "{edits}");
}

#[test]
fn describe_gives_the_documentation_of_each_parameter() {
    let d = Disk::new(
        "doc",
        &[(
            "manifests/init.pp",
            "# @summary Un site.\n#\n# @param port\n#   Le port\n#   d'écoute.\n# @example\n#   include web\nclass web (Integer $port = 80) {}\n",
        )],
    );
    let mut p = crate::project::Project::new(std::slice::from_ref(&d.root), "9");
    let all = p.describe("web").unwrap();
    assert_eq!(all["doc"], "Un site.");
    assert_eq!(all["params"][0]["doc"], "Le port\nd'écoute.");
    assert_eq!(p.describe("web::port").unwrap()["type"], "Integer");
}

#[test]
fn signature_of_builtin_functions() {
    let d = site("sig");
    let help = d.ask("textDocument/signatureHelp", "manifests/a.pp", "$x = sprintf('a', ¦");
    assert_eq!(help["activeParameter"], 1, "{help}");
    assert!(help["signatures"][0]["label"].as_str().unwrap().starts_with("sprintf(String $format"), "{help}");
}

#[test]
fn a_template_parameter_is_offered_once() {
    let d = site("eppdup");
    let words = d.labels("templates/n.epp", "<%- | Integer $port | -%>\nlisten <%= $po¦ %>\n");
    assert_eq!(words.iter().filter(|w| *w == "$port").count(), 1, "{words:?}");
}

#[test]
fn folding_alignment_and_openvox_requests() {
    let d = site("parite");
    let code = "class a {\n  file { '/a':\n    ensure => present,\n    mode =>¦ '0644',\n  }\n}\n";
    let folds = d.ask("textDocument/foldingRange", "manifests/a.pp", code);
    assert!(!folds.as_array().unwrap().is_empty(), "{folds}");
    let version = d.ask("puppet/getVersion", "manifests/a.pp", code);
    assert!(version["puppetVersion"].as_str().unwrap().starts_with('9'), "{version}");
    let mut session = crate::server::Session::new(std::slice::from_ref(&d.root), "9");
    let path = d.root.join("manifests/a.pp");
    session.open(&path, &code.replace('¦', ""));
    let uri = crate::server::path_to_uri(&path);
    let edits = session
        .request("textDocument/onTypeFormatting", &serde_json::json!({"textDocument": {"uri": uri}, "position": {"line": 3, "character": 11}, "ch": ">"}))
        .unwrap();
    assert!(!edits.as_array().unwrap().is_empty(), "{edits}");
}
