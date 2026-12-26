# Releasing

The two programs are released apart, each from its own tag:

| Program | Version in | Changelog | Tag |
| --- | --- | --- | --- |
| puppet-ls | `crates/puppet-ls/Cargo.toml` | `crates/puppet-ls/CHANGELOG.md` | `puppet-ls-vX.Y.Z` |
| puppet-lint-rs | `crates/puppet-lint-rs/Cargo.toml` | `crates/puppet-lint-rs/CHANGELOG.md` | `puppet-lint-rs-vX.Y.Z` |

A change in `crates/puppet-analysis` usually means a release of both.

## Once: the signing key

Commits and tags are signed with SSH (`gpg.format ssh`). The public key is in
`.github/allowed_signers`, and must also be a **signing key** of the GitHub
account, so that GitHub shows `Verified` (GitHub refuses RSA keys under 3072
bits; this one is Ed25519, `~/.ssh/id_ed25519_signing`):

```sh
gh auth refresh -h github.com -s admin:ssh_signing_key
gh ssh-key add ~/.ssh/id_ed25519_signing.pub --type signing --title "git signing (ed25519)"
```

Repository settings worth turning on:

- **Releases > Immutable releases**: a published release cannot be changed.
- **Rules > Rulesets** on tags `puppet-ls-v*` and `puppet-lint-rs-v*`: no update
  nor deletion, and only you can create them.
- **Rules > Rulesets** on `main`: require signed commits and the CI checks.
- **Security > Private vulnerability reporting** (see SECURITY.md).

## Each release

1. Set the version in the `Cargo.toml` of the program, and move the
   `[Unreleased]` notes of its `CHANGELOG.md` to a `## [X.Y.Z] - YYYY-MM-DD`
   section (the release notes are taken from it). Update the links at the end.
2. Check:

   ```sh
   cargo test --locked --workspace
   cargo clippy --locked --all-targets -- -D warnings
   cargo fmt --check
   ```

3. Commit (signed) and push to `main`; wait for the CI to pass.
4. Tag (signed, annotated) and push the tag:

   ```sh
   git tag -s puppet-ls-v0.4.1 -m "puppet-ls 0.4.1"
   git verify-tag puppet-ls-v0.4.1
   git push origin puppet-ls-v0.4.1
   ```

The `Release` workflow then:

1. refuses the tag unless it is annotated, signed by a key of
   `.github/allowed_signers` (as found on `main`), on `main`, and of the version
   written in `Cargo.toml`;
2. tests and builds the program for Linux (x86_64, ARM64, static musl), macOS
   (Apple Silicon, Intel) and Windows (x86_64);
3. attests the build provenance of each archive (SLSA, Sigstore);
4. writes the SBOM (CycloneDX) and attests it for each archive;
5. writes `SHA256SUMS`, attests it, and publishes the GitHub release with the
   notes of the changelog.

A version with a suffix (`0.5.0-rc.1`) is published as a pre-release.
