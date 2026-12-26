# puppet-lint-rs

Linter and fixer for Puppet / OpenVox 8 and 9, written in Rust: one small
binary, no Ruby, no agent, nothing of your project is run. The style rules of
puppet-lint keep their names, with what the compiler would refuse on top.

```sh
puppet-lint-rs manifests/
puppet-lint-rs --format json --errors-only .
puppet-lint-rs --fix --write manifests/
puppet-lint-rs --help
```

Releases: tags `puppet-lint-rs-vX.Y.Z`, notes in [CHANGELOG.md](CHANGELOG.md).
Installation and release verification: see the
[README of the repository](../../README.md).

The language server for editors is a separate program:
[puppet-ls](../puppet-ls).
