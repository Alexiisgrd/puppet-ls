# Changelog of puppet-lint-rs

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and puppet-lint-rs follows [Semantic Versioning](https://semver.org).
The release workflow uses the section of the released version as its notes.

## [Unreleased]

## [0.4.0] - 2026-12-26

First public release, with the same version as the analysis it comes from
(formerly `puppet-ls lint` and `puppet-ls fix`).

### Added

- Linter for Puppet / OpenVox 8 and 9: syntax, what the compiler would refuse
  (unknown classes, types, functions, variables and parameters, type
  mismatches, duplicates...), EPP and ERB templates, Hiera data,
  `metadata.json`, and the style rules of puppet-lint under the same names.
- `--format text|json`, `--errors-only`, `--NAME-check` / `--no-NAME-check`,
  `# lint:ignore:...` comments and `.puppet-lint.rc` files.
- `--stdin-filename F -` to check the buffer of an editor.
- `--fix` shows the safe fixes as a diff, `--fix --write` applies them.
- Exit codes: 0 without errors, 1 with errors (or any finding in JSON), 2 for a
  wrong command.
- Messages in English or French, from `PUPPET_LS_LANG`, `LC_ALL`,
  `LC_MESSAGES` or `LANG`.

[Unreleased]: https://github.com/Alexiisgrd/puppet-ls/compare/puppet-lint-rs-v0.4.0...HEAD
[0.4.0]: https://github.com/Alexiisgrd/puppet-ls/releases/tag/puppet-lint-rs-v0.4.0
