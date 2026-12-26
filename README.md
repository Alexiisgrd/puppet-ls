# puppet-ls

Serveur de langage (LSP) et linter pour Puppet / OpenVox 8 et 9, écrit en Rust,
avec des commandes JSON pour les agents (voir `AGENTS.md`).
L'extension Vim est fournie à part (`puppet-ls-vim.zip`). Pour écrire une autre
extension, voir `EXTENSION.md`. Il n'a pas besoin d'un agent OpenVox. Ruby est facultatif : s'il
est présent, il sert à vérifier la syntaxe des gabarits ERB (`ruby -c`, sans exécution).

## Installation

Il faut Rust (https://rustup.rs).

```sh
unzip puppet-ls.zip
cargo install --path puppet-ls      # installe ~/.cargo/bin/puppet-ls
```

Le serveur parle LSP sur son entrée et sa sortie standard : `puppet-ls --stdio`.
Pour Vim, installez ensuite `puppet-ls-vim.zip`.

## Fichiers pris en charge

| Fichier | Diagnostics | Complétion | Définition, survol, renommage | Correction |
|---|---|---|---|---|
| `.pp` | oui | oui | oui | oui |
| `.epp` | oui | oui (dans les balises) | oui | non |
| `templates/*.erb` | oui | `@variable`, `scope['` | oui | non |
| YAML Hiera (`data/`, `hieradata/`, `hiera.yaml`) | oui | clés et valeurs | oui | non |
| `metadata.json` | oui | non | non | non |

Les autres fichiers YAML, JSON ou ERB sont ignorés.

## Corriger le style

Dans Vim : `:PuppetFix`.

```sh
puppet-ls fix manifests/            # montre les différences sans rien écrire
puppet-ls fix --write manifests/    # applique
```

Seules les corrections sans effet sur le comportement sont faites : guillemets,
espaces, alignement des `=>`, virgules finales, commentaires, anciens faits, etc.
Une correction qui introduirait une erreur est abandonnée.

## Ce que fait la complétion

| Vous tapez | Proposition |
|---|---|
| `cl` | `class` |
| `expl` | `boum::explosion` (classe du projet, préfixe ajouté à la validation) |
| `include expl`, `contain`, `require`, `inherits`, `Class['`, `class { '` | classes du projet |
| dans `class { 'x': }` ou `mon::define { 't': }` | ses paramètres, puis les métaparamètres |
| dans `file { ... }` | attributs, puis valeurs (`ensure => directory`) |
| `$` ou `${` | variables visibles à cet endroit |
| `$facts['` | faits courants |

Le dossier d'ouverture de l'éditeur et la racine du module sont indexés
(`*.pp`, types et fonctions Ruby de `lib/puppet`). Pour des modules installés
ailleurs, renseignez l'option `modulePath` (`g:puppetls_module_path` dans Vim).

## Linter en ligne de commande

```sh
puppet-ls lint manifests/
puppet-ls lint --openvox 8 --errors-only --no-documentation-check .
```

Code de sortie 1 s'il y a des erreurs : utilisable en CI ou en hook Git.

Les commentaires `# lint:ignore:...` et les fichiers `.puppet-lint.rc`
(`--no-xxx-check`) sont respectés.

Ce qui est vérifié :

- **syntaxe** et règles du validateur OpenVox (`syntax`, `reserved-name`, `illegal-definition`...) ;
- **compilation** : `unknown-class`, `unknown-resource-type`, `unknown-function`,
  `unknown-variable`, `unknown-parameter`, `missing-required-parameter`,
  `type-mismatch`, `argument-mismatch`, `duplicate-declaration`,
  `duplicate-definition`, `reassignment`, `evaluation-error`... ;
- **gabarits EPP** (syntaxe, variables, paramètres passés à `epp()`) et **ERB**
  (syntaxe Ruby, `@variable` inconnue de la classe appelante, anciens faits) ;
- **données Hiera** (YAML, doublons, clés et types), `metadata.json`,
  fichiers `puppet:///` absents ;
- **style** : les règles courantes de puppet-lint, sous les mêmes noms ;
- **OpenVox 8 → 9** : `regsubst-encoding`, `removed-fact`.

Un symbole introuvable n'est une erreur que si tous les modules déclarés
(`Puppetfile`, `metadata.json`) sont présents ; sinon c'est une simple suggestion.

Règles désactivées par défaut : `80chars`, `quoted_booleans`,
`class_inherits_from_params_class`, `code_on_top_scope`. On les active avec
`--80chars-check` (ligne de commande) ou
`let g:puppetls_enabled_checks = ['80chars']` (Vim).

Un dossier est parcouru en entier. `puppet-ls lint --format json` donne une sortie
exploitable par un script, avec positions de début et de fin ; dans ce format, le
code de sortie vaut 1 dès qu'il y a un signalement. Voir `AGENTS.md`.

## Vérifications faites

- Banc d'essai fourni : 260/260 fichiers (cibles 8 et 9), 35/35 scénarios LSP.
  Il a servi à écrire les règles : ce n'est pas une mesure indépendante.
- Aucune erreur de syntaxe signalée à tort sur 817 fichiers de modules publics.
- Comparaison avec `puppet parser validate` (Puppet 8.4.0, pas OpenVox lui-même)
  sur des manifestes abîmés volontairement : aucune fausse alerte, quelques
  erreurs manquées (environ 2 à 3 %).
- `fix` sur les manifestes publics : même arbre syntaxique Puppet avant et après,
  et même sortie sur un manifeste piégé exécuté par Puppet.
- Fichiers abîmés de tous les types envoyés au linter, au correcteur et au serveur :
  aucun plantage.
- Serveur avec l'extension dans Vim 8.0.0 et 9.1, sous Linux, dans un terminal
  émulé : complétion, squelettes, signature, survol, diagnostics, définition,
  références, renommage, correction.

## Par rapport au serveur officiel (openvox-editor-services)

Présents : complétion, survol, définition, symboles, signature, formatage (et à la
frappe de `>`), repli, actions de code, `puppet/getVersion`,
`puppet/fixDiagnosticErrors`.

Absents, parce que puppet-ls n'exécute jamais OpenVox ni le code du projet :
`puppet/getFacts`, `puppet/getResource`, `puppet/compileNodeGraph`,
`puppetfile/getDependencies`. Pas non plus de mode TCP ni de `completionItem/resolve`
(la documentation est envoyée directement).

## Limites

- L'analyse ne compile pas le catalogue : des erreurs peuvent lui échapper.
- ERB : les variables ne sont vérifiées que si la classe appelante est trouvée
  (`template('module/fichier.erb')` écrit en toutes lettres). Le code Ruby
  lui-même n'est ni complété ni analysé au-delà de sa syntaxe.
- Hiera : seules les clés de premier niveau `classe::parametre` sont reliées au code.
- `fix` ne traite que les `.pp` et n'est pas un formateur complet.
- Les types des modules livrés avec l'agent (`cron`, `mount`, `host`...) ne sont
  complétés que si leur dossier figure dans le `module_path`.

## Code

| Fichier | Rôle |
|---|---|
| `src/lexer.rs`, `src/parser.rs` | analyse du langage Puppet |
| `src/index.rs` | symboles du projet |
| `src/complete.rs` | complétion |
| `src/lint.rs`, `src/style.rs` | règles de style (ajoutez les vôtres ici) |
| `src/sem.rs`, `src/types.rs`, `src/epp.rs` | portées, noms, types, gabarits EPP |
| `src/erb.rs`, `src/data.rs` | gabarits ERB, Hiera et `metadata.json` |
| `src/fix.rs` | corrections automatiques |
| `src/agent.rs` | commandes JSON pour les agents |
| `src/docs.rs` | documentation et signatures en Markdown |
| `src/nav.rs` | définitions, références, renommage |
| `src/server.rs` | protocole LSP |
| `tools/extract.rb` | régénère `data/openvox*.json` depuis les sources d'OpenVox |

```sh
cargo test
ruby -EUTF-8:UTF-8 tools/extract.rb /chemin/vers/openvox > data/openvox9.json
```
