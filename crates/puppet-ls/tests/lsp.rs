//! puppet-ls spoken to as an editor would, on its standard input and output.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdout, Command, Stdio};

struct Server {
    child: Child,
    out: BufReader<ChildStdout>,
}

impl Server {
    fn start(env: &[(&str, &str)]) -> Server {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_puppet-ls"));
        cmd.arg("--stdio").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        for var in ["PUPPET_LS_LANG", "LC_ALL", "LC_MESSAGES", "LANG"] {
            cmd.env_remove(var);
        }
        cmd.envs(env.iter().copied());
        let mut child = cmd.spawn().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Server { child, out }
    }

    fn send(&mut self, msg: Value) {
        let body = msg.to_string();
        let stdin = self.child.stdin.as_mut().unwrap();
        write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        stdin.flush().unwrap();
    }

    fn read(&mut self) -> Value {
        let mut len = 0;
        loop {
            let mut line = String::new();
            assert!(self.out.read_line(&mut line).unwrap() > 0, "the server stopped");
            let line = line.trim();
            if line.is_empty() {
                break;
            }
            if let Some(n) = line.strip_prefix("Content-Length:") {
                len = n.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; len];
        self.out.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    /// Opens a manifest with an error, and returns the message of the server.
    fn diagnostic(&mut self, locale: Option<&str>) -> String {
        let mut params = json!({"processId": null, "rootUri": null, "capabilities": {}});
        if let Some(l) = locale {
            params["locale"] = json!(l);
        }
        self.send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": params}));
        while self.read().get("id") != Some(&json!(1)) {}
        self.send(json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
        let text = "# @summary A\nclass a {\n  file { '/x':\n    modee => '0644',\n  }\n}\n";
        self.send(json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {
            "uri": puppet_analysis::paths::path_to_uri(&std::env::temp_dir().join("puppet-ls-test/a.pp")), "languageId": "puppet", "version": 1, "text": text}}}));
        loop {
            let msg = self.read();
            if msg["method"] == "textDocument/publishDiagnostics" {
                let diags = msg["params"]["diagnostics"].as_array().unwrap().clone();
                let d = diags.iter().find(|d| d["code"] == "unknown-parameter").expect("unknown-parameter");
                // The server adds the code: "message [code]".
                return d["message"].as_str().unwrap().trim_end_matches(" [unknown-parameter]").to_string();
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn messages_follow_the_locale_of_the_editor() {
    assert_eq!(Server::start(&[]).diagnostic(None), "\"modee\" is not a parameter of file");
    assert_eq!(Server::start(&[]).diagnostic(Some("fr")), "« modee » n'est pas un paramètre de file");
    assert_eq!(Server::start(&[("LANG", "fr_FR.UTF-8")]).diagnostic(None), "« modee » n'est pas un paramètre de file");
    // The locale of the editor wins over LANG; PUPPET_LS_LANG wins over both.
    assert_eq!(Server::start(&[("LANG", "fr_FR.UTF-8")]).diagnostic(Some("en-US")), "\"modee\" is not a parameter of file");
    assert_eq!(Server::start(&[("PUPPET_LS_LANG", "en")]).diagnostic(Some("fr")), "\"modee\" is not a parameter of file");
}

#[test]
fn version() {
    let out = Command::new(env!("CARGO_BIN_EXE_puppet-ls")).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), format!("puppet-ls {}", env!("CARGO_PKG_VERSION")));
}
