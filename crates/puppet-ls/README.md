# puppet-ls

Language server (LSP) for Puppet / OpenVox 8 and 9, written in Rust: one small
binary, no Ruby, no agent, nothing of your project is run.

```sh
puppet-ls --stdio                  # for your editor
puppet-ls describe apache::vhost   # project queries in JSON
puppet-ls --help
```

Releases: tags `puppet-ls-vX.Y.Z`, notes in [CHANGELOG.md](CHANGELOG.md).
Installation, editor setup and release verification: see the
[README of the repository](../../README.md).

The linter on the command line is a separate program:
[puppet-lint-rs](../puppet-lint-rs).
