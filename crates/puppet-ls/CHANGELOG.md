# Changelog of puppet-ls

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and puppet-ls follows [Semantic Versioning](https://semver.org).
The release workflow uses the section of the released version as its notes.

## [Unreleased]

## [0.4.0] - 2026-12-26

First public release.

### Added

- Language server (`puppet-ls --stdio`) for Puppet / OpenVox 8 and 9:
  diagnostics, completion (with snippets and Markdown documentation), hover,
  signature help, go to definition, references, document highlight, symbols,
  rename, formatting (also on typing `>`), folding, code actions,
  `puppet/getVersion` and `puppet/fixDiagnosticErrors`.
- `.pp`, `.epp`, ERB templates, Hiera YAML and `metadata.json`.
- Project queries in JSON for scripts and agents: `describe`, `symbols`,
  `definition`, `references`, `rename`.
- Messages in English or French, from `PUPPET_LS_LANG`, the `locale` of the
  editor, `LC_ALL`, `LC_MESSAGES` or `LANG`.

### Changed

- The linter is now a program of its own, `puppet-lint-rs`: `puppet-ls lint`
  and `puppet-ls fix` tell you so.

[Unreleased]: https://github.com/Alexiisgrd/puppet-ls/compare/puppet-ls-v0.4.0...HEAD
[0.4.0]: https://github.com/Alexiisgrd/puppet-ls/releases/tag/puppet-ls-v0.4.0
