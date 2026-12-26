# puppet-ls et puppet-lint-rs

**Un serveur de langage et un linter pour Puppet / OpenVox 8 et 9, écrits en Rust.**

[English version](README.md)

| Programme | Ce que c'est | Étiquettes de version |
| --- | --- | --- |
| [**puppet-ls**](crates/puppet-ls) | Serveur de langage (LSP) : complétion, survol, aller à la définition, références, renommage, diagnostics, formatage, actions de code, pour tout éditeur | `puppet-ls-vX.Y.Z` |
| [**puppet-lint-rs**](crates/puppet-lint-rs) | Linter et correcteur en ligne de commande : terminal, hook Git ou CI, sortie texte ou JSON | `puppet-lint-rs-vX.Y.Z` |

Les deux programmes sont indépendants : chacun a sa version, ses releases, et
s'installe seul. Ils partagent la même analyse du langage Puppet (la
bibliothèque `puppet-analysis` de ce dépôt) : l'éditeur et la CI disent la même
chose.

## Pourquoi Rust

- **Un seul petit binaire, rien autour** : ni Ruby, ni agent Puppet ou OpenVox,
  ni gems, ni JVM. Placez-le dans votre `PATH`, c'est tout.
- **Rapide** : un dépôt de contrôle entier est indexé en un instant, et les
  diagnostics suivent la frappe.
- **Sûr** : rien de votre projet n'est jamais exécuté. Ruby est facultatif et
  ne sert qu'à `ruby -c` (vérification de syntaxe, sans exécution) pour les
  gabarits ERB.
- **Robuste** : un fichier inattendu ne fait jamais tomber le serveur (code sûr
  en mémoire, chaque fichier analysé à part).

## Ce qui est vérifié

- la **syntaxe** et les règles du validateur OpenVox ;
- **ce que le compilateur refuserait** : classe, type, fonction, variable ou
  paramètre inconnus, paramètre obligatoire absent, types incompatibles,
  déclarations en double, réaffectations... ;
- les **gabarits EPP et ERB**, les **données Hiera**, `metadata.json`, les
  fichiers `puppet:///` absents ;
- le **style** : les règles courantes de puppet-lint, sous les mêmes noms
  (`# lint:ignore:...` et `.puppet-lint.rc` restent valables) ;
- le passage **d'OpenVox 8 à 9**.

La liste complète des règles et des fichiers pris en charge est dans le
[README anglais](README.md#what-is-checked).

## Ce qu'il faut

**Pour l'utiliser :** rien. Les binaires Linux sont statiques ; ceux de macOS
et Windows n'utilisent que les bibliothèques du système. Ruby est facultatif.

**Pour le compiler :** [Rust](https://rustup.rs) **1.88 ou plus récent**
(édition 2024) avec Cargo. Ni compilateur C ni bibliothèque système : les 4
dépendances sont en pur Rust et figées dans `Cargo.lock`.

## Installation

### Binaires des releases (recommandé)

Binaires pour Linux x86_64 et ARM64 (statiques), macOS Apple Silicon et Intel,
Windows x86_64, sur la page des
[releases](https://github.com/Alexiisgrd/puppet-ls/releases) :

```sh
NAME=puppet-ls                  # ou puppet-lint-rs
VERSION=0.4.0
TARGET=aarch64-apple-darwin     # voir le README anglais pour les autres
BASE=https://github.com/Alexiisgrd/puppet-ls/releases/download/$NAME-v$VERSION
curl -LO "$BASE/$NAME-$VERSION-$TARGET.tar.gz"
curl -LO "$BASE/SHA256SUMS"
shasum -a 256 --ignore-missing -c SHA256SUMS
tar xzf "$NAME-$VERSION-$TARGET.tar.gz"
mkdir -p ~/.local/bin
install -m 755 "$NAME-$VERSION-$TARGET/$NAME" ~/.local/bin/
```

### Avec Cargo

```sh
cargo install --locked --git https://github.com/Alexiisgrd/puppet-ls --tag puppet-ls-v0.4.0 puppet-ls
cargo install --locked --git https://github.com/Alexiisgrd/puppet-ls --tag puppet-lint-rs-v0.4.0 puppet-lint-rs
```

Les programmes vont dans `~/.cargo/bin` : ce dossier doit être dans le `PATH`
(`export PATH="$HOME/.cargo/bin:$PATH"` dans `~/.zshrc` ou `~/.bashrc`).

## Utilisation

**Dans un éditeur** : `puppet-ls --stdio`. Avec Vim 8 / 9 et
[vim-lspkit](https://github.com/Alexiisgrd/vim-lspkit), il n'y a rien à
configurer. Neovim, Emacs et les autres : voir le [README anglais](README.md#in-an-editor)
et [EXTENSION.md](EXTENSION.md).

**En ligne de commande** :

```sh
puppet-lint-rs manifests/
puppet-lint-rs --format json manifests/
puppet-lint-rs --fix manifests/            # montre les corrections (diff)
puppet-lint-rs --fix --write manifests/    # les applique
```

Code de sortie 1 s'il y a des erreurs : utilisable en CI ou en hook Git.

**Langue** : les messages sont en français quand le système est en français,
sinon en anglais. Le premier réglage present l'emporte : `PUPPET_LS_LANG`
(`en` ou `fr`), la `locale` envoyée par l'éditeur, `LC_ALL`, `LC_MESSAGES`,
`LANG`.

## Vérifier une release

Chaque release se vérifie, pour savoir qu'elle a été publiée par son auteur et
construite à partir de ce dépôt, sans modification :

1. **Étiquette signée** avec la clé SSH de l'auteur (`Verified` sur GitHub),
   clé publiée dans [.github/allowed_signers](.github/allowed_signers) :

   ```sh
   git -c gpg.ssh.allowedSignersFile=.github/allowed_signers verify-tag puppet-ls-v0.4.0
   ```

   La publication refuse une étiquette que cette clé n'a pas signée.
2. **Sommes de contrôle** : `shasum -a 256 --ignore-missing -c SHA256SUMS`.
3. **Provenance de construction** ([SLSA](https://slsa.dev), signée avec
   [Sigstore](https://www.sigstore.dev)) : l'archive a été construite par GitHub
   Actions à partir de ce dépôt, au commit de l'étiquette :

   ```sh
   gh attestation verify puppet-ls-0.4.0-aarch64-apple-darwin.tar.gz --repo Alexiisgrd/puppet-ls
   ```
4. **SBOM** (`*.cdx.json`, CycloneDX) : la liste des dépendances compilées,
   attestée de la même façon.

Voir aussi [SECURITY.md](SECURITY.md).

## Licence

MIT, voir [LICENSE](LICENSE).
