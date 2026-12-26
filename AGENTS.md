# puppet-ls pour les agents

Ce fichier explique à un agent comment écrire du Puppet / OpenVox fiable avec
`puppet-ls`. Vous pouvez le copier dans votre dépôt Puppet (ou y renvoyer depuis
votre `AGENTS.md` / `CLAUDE.md`). Rien n'exécute le code du projet.

## Méthode

1. Avant d'écrire une déclaration : `puppet-ls describe NOM` (paramètres, types,
   valeurs par défaut, paramètres obligatoires). Au-delà de 40 paramètres, la liste
   est compacte : `describe classe::parametre` donne la documentation de l'un d'eux.
   Ne devinez pas un paramètre.
2. Pour trouver une classe ou un define : `puppet-ls symbols TEXTE`.
3. Avant de modifier une interface : `puppet-ls references classe::parametre`
   (manifestes, gabarits et données Hiera).
4. Pour renommer : `puppet-ls rename` plutôt qu'un remplacement de texte. Relisez
   l'aperçu, puis ajoutez `--write`.
5. Après chaque modification : `puppet-ls lint --format json --errors-only CHEMIN`.
6. Pour le style : `puppet-ls fix CHEMIN`, puis `--write`.

Lancez les commandes à la racine du dépôt, ou ajoutez `--root DOSSIER`.
Ajoutez `--openvox 8` pour viser OpenVox 8 (9 par défaut).

## Commandes

```sh
puppet-ls lint --format json manifests/
puppet-ls lint --format json --stdin-filename manifests/init.pp - < brouillon.pp
puppet-ls describe apache::vhost
puppet-ls describe apache::vhost::docroot       # documentation complète d'un paramètre
puppet-ls describe file
puppet-ls symbols vhost
puppet-ls definition apache::vhost
puppet-ls definition manifests/init.pp:12:8      # ligne et colonne à partir de 1
puppet-ls references apache::vhost::port
puppet-ls rename apache::vhost::port listen_port
puppet-ls rename apache::vhost::port listen_port --write
puppet-ls fix --write manifests/
```

Chaque signalement de `lint` contient `file`, `line`, `column`, `end_line`,
`end_column`, `code`, `severity` (`error`, `warning`, `info`, `hint`), `message`
et `fixable`. Les messages sont en français.

Codes de sortie : 0 rien à signaler ; 1 erreurs (en JSON : au moins un
signalement) ; 2 commande incorrecte.

Un `lint` sans erreur ne prouve pas que le catalogue compile : gardez vos tests
(`rspec-puppet`, `--noop`).
