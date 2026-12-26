# puppet-ls and puppet-lint-rs

**A language server and a linter for Puppet / OpenVox 8 and 9, written in Rust.**

[Français](README.fr.md)

| Program | What it is | Release tags |
| --- | --- | --- |
| [**puppet-ls**](crates/puppet-ls) | Language server (LSP): completion, hover, go to definition, references, rename, diagnostics, formatting, code actions, for any editor | `puppet-ls-vX.Y.Z` |
| [**puppet-lint-rs**](crates/puppet-lint-rs) | Linter and fixer on the command line: in a terminal, a Git hook or CI, text or JSON output | `puppet-lint-rs-vX.Y.Z` |

The two programs are independent: each has its own version and its own
releases, and installs alone. They share the same analysis of the Puppet
language (the `puppet-analysis` library of this repository), so the editor and
the CI say the same thing.

## Why Rust

- **One small binary, nothing around it**: no Ruby, no Puppet or OpenVox
  agent, no gems, no JVM. Put it in your `PATH` and it works.
- **Fast**: a whole control repository is indexed in a moment, and the
  diagnostics follow your typing.
- **Safe**: nothing of your project is ever run. Ruby is optional and only used
  as `ruby -c` (a syntax check, no execution) for ERB templates.
- **Robust**: a file the parser does not expect never takes the server down
  (memory-safe code, and each file is analysed apart).

## Files handled

| File | Diagnostics | Completion | Definition, hover, rename | Fixes |
| --- | --- | --- | --- | --- |
| `.pp` | yes | yes | yes | yes |
| `.epp` | yes | yes (in the tags) | yes | no |
| `templates/*.erb` | yes | `@variable`, `scope['` | yes | no |
| Hiera YAML (`data/`, `hieradata/`, `hiera.yaml`) | yes | keys and values | yes | no |
| `metadata.json` | yes | no | no | no |

Other YAML, JSON or ERB files are left alone.

## What is checked

- **syntax**, and the rules of the OpenVox validator (`syntax`, `reserved-name`,
  `illegal-definition`...);
- **what the compiler would refuse**: `unknown-class`, `unknown-resource-type`,
  `unknown-function`, `unknown-variable`, `unknown-parameter`,
  `missing-required-parameter`, `type-mismatch`, `argument-mismatch`,
  `duplicate-declaration`, `duplicate-definition`, `reassignment`,
  `evaluation-error`...;
- **EPP templates** (syntax, variables, parameters given to `epp()`) and **ERB
  templates** (Ruby syntax, `@variable` unknown to the calling class, legacy
  facts);
- **Hiera data** (YAML, duplicate keys, keys and types of class parameters),
  `metadata.json`, missing `puppet:///` files;
- **style**: the usual rules of puppet-lint, under the same names, so
  `# lint:ignore:...` comments and `.puppet-lint.rc` files keep working;
- **OpenVox 8 to 9**: `regsubst-encoding`, `removed-fact`.

A missing class or function is an error only when all the modules declared
(`Puppetfile`, `metadata.json`) are present; otherwise it is a suggestion.

## Requirements

**To run:** nothing. The Linux binaries are static; the macOS and Windows ones
only use the system libraries. Ruby is optional (syntax of ERB templates).

**To build from source:**

- [Rust](https://rustup.rs) **1.88 or later** (edition 2024) with Cargo;
- no C compiler and no system library: the 4 dependencies are pure Rust
  (`lsp-server`, `serde`, `serde_json`, `yaml-rust2`), pinned in `Cargo.lock`.

## Installation

### Release binaries (recommended)

Each release has binaries for:

| System | Target |
| --- | --- |
| Linux x86_64 (static) | `x86_64-unknown-linux-musl` |
| Linux ARM64 (static) | `aarch64-unknown-linux-musl` |
| macOS Apple Silicon | `aarch64-apple-darwin` |
| macOS Intel | `x86_64-apple-darwin` |
| Windows x86_64 | `x86_64-pc-windows-msvc` (`.zip`) |

Download the archive from the
[releases](https://github.com/Alexiisgrd/puppet-ls/releases), check it (see
[Verifying a release](#verifying-a-release)), then put the program in your
`PATH`:

```sh
NAME=puppet-ls                  # or puppet-lint-rs
VERSION=0.4.0
TARGET=aarch64-apple-darwin     # see the table above
BASE=https://github.com/Alexiisgrd/puppet-ls/releases/download/$NAME-v$VERSION
curl -LO "$BASE/$NAME-$VERSION-$TARGET.tar.gz"
curl -LO "$BASE/SHA256SUMS"
shasum -a 256 --ignore-missing -c SHA256SUMS
tar xzf "$NAME-$VERSION-$TARGET.tar.gz"
mkdir -p ~/.local/bin
install -m 755 "$NAME-$VERSION-$TARGET/$NAME" ~/.local/bin/
```

### With Cargo

```sh
cargo install --locked --git https://github.com/Alexiisgrd/puppet-ls --tag puppet-ls-v0.4.0 puppet-ls
cargo install --locked --git https://github.com/Alexiisgrd/puppet-ls --tag puppet-lint-rs-v0.4.0 puppet-lint-rs
```

The programs go to `~/.cargo/bin`: make sure it is in your `PATH`
(`export PATH="$HOME/.cargo/bin:$PATH"` in `~/.zshrc` or `~/.bashrc`).

### From source

```sh
git clone https://github.com/Alexiisgrd/puppet-ls
cd puppet-ls
cargo install --locked --path crates/puppet-ls
cargo install --locked --path crates/puppet-lint-rs
```

## Usage

### In an editor

The server speaks LSP on its standard input and output: `puppet-ls --stdio`.
Start one server per project root (the directory holding `environment.conf`,
`Puppetfile` or `metadata.json`).

**Vim 8 / 9** with [vim-lspkit](https://github.com/Alexiisgrd/vim-lspkit):
nothing to configure. puppet-ls and puppet-lint-rs are found in the `PATH` and
used for Puppet files.

**Neovim 0.11+**:

```lua
vim.lsp.config('puppet_ls', {
  cmd = { 'puppet-ls', '--stdio' },
  filetypes = { 'puppet', 'epuppet' },
  root_markers = { 'environment.conf', 'Puppetfile', 'metadata.json' },
})
vim.lsp.enable('puppet_ls')
```

**Emacs** (eglot):

```elisp
(add-to-list 'eglot-server-programs '(puppet-mode . ("puppet-ls" "--stdio")))
```

Any other LSP client works the same way. [EXTENSION.md](EXTENSION.md) gives
every detail for writing an editor extension (options, completion items,
requests).

### On the command line

```sh
puppet-lint-rs manifests/
puppet-lint-rs --openvox 8 --errors-only --no-documentation-check .
puppet-lint-rs --format json manifests/
puppet-lint-rs --fix manifests/            # shows the fixes as a diff
puppet-lint-rs --fix --write manifests/    # applies them
```

The exit code is 1 when there are errors: usable in CI or in a Git hook. Only
fixes that do not change the behaviour are made (quotes, spaces, `=>`
alignment, trailing commas, comments, legacy facts...); a fix that would bring
an error is dropped.

Rules off by default: `80chars`, `quoted_booleans`,
`class_inherits_from_params_class`, `code_on_top_scope`. `--80chars-check`
turns one on.

puppet-ls also answers questions about the project in JSON, for scripts and
AI agents (see [AGENTS.md](AGENTS.md)):

```sh
puppet-ls describe apache::vhost        # parameters, types, documentation
puppet-ls symbols vhost
puppet-ls references apache::vhost::port
puppet-ls rename apache::vhost::port listen_port --write
```

### Language

Messages are in English, or in French when the system is in French. The first
one set wins: `PUPPET_LS_LANG` (`en` or `fr`), the `locale` sent by the editor
(language server only), `LC_ALL`, `LC_MESSAGES`, `LANG`.

## Verifying a release

Every release can be checked, so you know it was published by its author and
built from this repository, untouched:

1. **Signed tag**: release tags are signed with the SSH key of the author, and
   GitHub shows them as `Verified`. The key is in
   [.github/allowed_signers](.github/allowed_signers):

   ```sh
   git clone https://github.com/Alexiisgrd/puppet-ls && cd puppet-ls
   git -c gpg.ssh.allowedSignersFile=.github/allowed_signers verify-tag puppet-ls-v0.4.0
   ```

   The release workflow refuses to publish a tag that this key did not sign.

2. **Checksums**: `SHA256SUMS` lists the SHA-256 of every file of the release:

   ```sh
   shasum -a 256 --ignore-missing -c SHA256SUMS
   ```

3. **Build provenance** ([SLSA](https://slsa.dev), signed with
   [Sigstore](https://www.sigstore.dev)): each archive was built by GitHub
   Actions from this repository, at the commit of the tag. Check it with the
   [GitHub CLI](https://cli.github.com):

   ```sh
   gh attestation verify puppet-ls-0.4.0-aarch64-apple-darwin.tar.gz --repo Alexiisgrd/puppet-ls
   ```

4. **SBOM**: `NAME-VERSION.cdx.json` lists every dependency compiled in
   (CycloneDX), and is attested the same way:

   ```sh
   gh attestation verify puppet-ls-0.4.0-aarch64-apple-darwin.tar.gz --repo Alexiisgrd/puppet-ls \
     --predicate-type https://cyclonedx.org/bom
   ```

More in [SECURITY.md](SECURITY.md).

## Compared with the official server (openvox-editor-services)

Present: completion, hover, definition, symbols, signature help, formatting
(also when typing `>`), folding, code actions, `puppet/getVersion`,
`puppet/fixDiagnosticErrors`.

Missing, because puppet-ls never runs OpenVox nor the code of the project:
`puppet/getFacts`, `puppet/getResource`, `puppet/compileNodeGraph`,
`puppetfile/getDependencies`. No TCP mode either, nor `completionItem/resolve`
(the documentation is sent at once).

## How it was tested

- The test bench it was written against: 260/260 files (OpenVox 8 and 9), 35/35
  LSP scenarios. It helped write the rules, so it is not an independent measure.
- No false syntax error on 817 files of public modules.
- Against `puppet parser validate` (Puppet 8.4.0, not OpenVox itself) on
  manifests broken on purpose: no false alarm, about 2 to 3 % of the errors
  missed.
- `--fix` on public manifests: the same Puppet syntax tree before and after.
- Broken files of every kind sent to the linter, the fixer and the server: no
  crash.

## Limits

- The catalog is not compiled: some errors can be missed. Keep your tests
  (`rspec-puppet`, `--noop`).
- ERB: variables are checked only when the calling class is found
  (`template('module/file.erb')` written in full). The Ruby code itself is not
  analysed beyond its syntax.
- Hiera: only top-level `class::parameter` keys are linked to the code.
- `--fix` handles `.pp` files only and is not a full formatter.
- Types of the modules shipped with the agent (`cron`, `mount`, `host`...) are
  completed only when their directory is in the module path (`modulePath`
  option of the server).

## Development

```sh
cargo test                                   # in English, see .cargo/config.toml
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

| Path | Role |
| --- | --- |
| `crates/puppet-analysis` | lexer, parser, semantic checks, lint rules, fixes, OpenVox data, messages |
| `crates/puppet-ls` | LSP server, completion, navigation, project queries |
| `crates/puppet-lint-rs` | command line of the linter |
| `tools/extract.rb` | rebuilds `crates/puppet-analysis/data/openvox*.json` from the OpenVox sources |

```sh
ruby -EUTF-8:UTF-8 tools/extract.rb /path/to/openvox > crates/puppet-analysis/data/openvox9.json
```

Publishing a version is described in [RELEASING.md](RELEASING.md).

## License

MIT, see [LICENSE](LICENSE).
