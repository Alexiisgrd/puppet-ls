# puppet-ls and puppet-lint-rs for agents

This file tells an AI agent how to write reliable Puppet / OpenVox code with
`puppet-ls` and `puppet-lint-rs`. Copy it into your Puppet repository, or point
to it from your `AGENTS.md` / `CLAUDE.md`. Nothing runs the code of the project.

## Method

1. Before writing a declaration: `puppet-ls describe NAME` (parameters, types,
   default values, required parameters). Past 40 parameters the list is short:
   `describe class::parameter` gives the documentation of one of them. Never
   guess a parameter.
2. To find a class or a define: `puppet-ls symbols TEXT`.
3. Before changing an interface: `puppet-ls references class::parameter`
   (manifests, templates and Hiera data).
4. To rename: `puppet-ls rename` rather than a text replacement. Read the
   preview, then add `--write`.
5. After each change: `puppet-lint-rs --format json --errors-only PATH`.
6. For the style: `puppet-lint-rs --fix PATH`, then `--write`.

Run the commands at the root of the repository, or add `--root DIR`.
Add `--openvox 8` to target OpenVox 8 (9 by default).

## Commands

```sh
puppet-lint-rs --format json manifests/
puppet-lint-rs --format json --stdin-filename manifests/init.pp - < draft.pp
puppet-lint-rs --fix --write manifests/
puppet-ls describe apache::vhost
puppet-ls describe apache::vhost::docroot       # full documentation of one parameter
puppet-ls describe file
puppet-ls symbols vhost
puppet-ls definition apache::vhost
puppet-ls definition manifests/init.pp:12:8      # line and column from 1
puppet-ls references apache::vhost::port
puppet-ls rename apache::vhost::port listen_port
puppet-ls rename apache::vhost::port listen_port --write
```

Each finding of `puppet-lint-rs --format json` has `file`, `line`, `column`,
`end_line`, `end_column`, `code`, `severity` (`error`, `warning`, `info`,
`hint`), `message` and `fixable`. Messages are in English (set
`PUPPET_LS_LANG=en` to be sure of it on a French system).

Exit codes: 0 nothing to report; 1 errors (in JSON: at least one finding);
2 wrong command.

A lint without errors does not prove that the catalog compiles: keep your
tests (`rspec-puppet`, `--noop`).
