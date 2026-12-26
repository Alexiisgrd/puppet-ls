# Security

## Supported versions

Only the latest release of each program (`puppet-ls`, `puppet-lint-rs`)
gets fixes.

## Reporting a vulnerability

Please do not open a public issue. Use
[Report a vulnerability](https://github.com/Alexiisgrd/puppet-ls/security/advisories/new)
(GitHub private vulnerability reporting). You will get an answer within a week.

## What the programs do and do not do

- They read the files of your project, and write only when asked (`--write`,
  a rename or a fix from the editor), inside the project.
- They never run the code of your project. The only program they may start is
  `ruby -c` (a syntax check, no execution) for ERB templates, when Ruby is
  installed.
- They make no network connection.

## Releases you can trust

Every release is published by GitHub Actions from a tag signed by the author,
and carries what is needed to check it:

| What | Proves | How to check |
| --- | --- | --- |
| Signed tag (SSH key in [.github/allowed_signers](.github/allowed_signers)) | the author published this version | `git -c gpg.ssh.allowedSignersFile=.github/allowed_signers verify-tag TAG` |
| `SHA256SUMS` | the files are complete and unchanged | `shasum -a 256 --ignore-missing -c SHA256SUMS` |
| Build provenance (SLSA, Sigstore) | the archive was built by the workflow of this repository, at the commit of the tag | `gh attestation verify FILE --repo Alexiisgrd/puppet-ls` |
| SBOM (`*.cdx.json`, CycloneDX), attested | what was compiled in | `gh attestation verify FILE --repo Alexiisgrd/puppet-ls --predicate-type https://cyclonedx.org/bom` |

The workflow stops before building anything when the tag is not signed by a
key of `.github/allowed_signers`, or when its version is not the one of the
program in `Cargo.toml`. Commits of the author are signed with the same key.

Key fingerprint (SSH, Ed25519):
`SHA256:WuYDhq2CjdF/KLZ7isaiTVeacNK3XnzkUMOXsNpYWwQ`
