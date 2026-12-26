# Écrire une extension pour puppet-ls

Tout ce qu'il faut pour brancher un éditeur sur le serveur. L'extension Vim
fournie (`puppet-ls-vim.zip`) applique exactement ceci.

## Lancement et transport

- Commande : `puppet-ls --stdio`.
- LSP 3.x, messages JSON-RPC précédés de `Content-Length: N\r\n\r\n` (N en octets).
- Un serveur par racine de projet (dossier contenant `environment.conf`,
  `Puppetfile` ou `metadata.json` ; à défaut, le parent de `manifests/`).

## initialize

```json
{
  "rootUri": "file:///chemin/du/projet",
  "initializationOptions": {
    "openvoxVersion": "9",
    "extraRoots": ["/dossier/ouvert"],
    "modulePath": ["/etc/puppetlabs/code/modules"],
    "disabledChecks": [],
    "enabledChecks": ["80chars"],
    "positionEncoding": "bytes",
    "lint": true
  },
  "capabilities": {
    "general": {"positionEncodings": ["utf-8"]},
    "textDocument": {
      "completion": {"completionItem": {"snippetSupport": true, "documentationFormat": ["markdown", "plaintext"]}},
      "hover": {"contentFormat": ["markdown", "plaintext"]}
    }
  }
}
```

Toutes les options sont facultatives. Ce que changent les capacités :

| Capacité annoncée | Effet |
|---|---|
| `positionEncodings` contient `utf-8` | colonnes comptées en octets (sinon en unités UTF-16) |
| `positionEncoding: "bytes"` (option) | octets imposés, pour un client qui ne sait pas l'annoncer |
| `snippetSupport` | propositions « squelette » en plus |
| `documentationFormat` commence par `markdown` | documentation Markdown dans les propositions |
| `contentFormat` commence par `markdown` | survol en Markdown |

Envoyez ensuite `initialized`.

## Documents

`textDocument/didOpen`, `didChange` (texte complet ou plages), `didSave`, `didClose`.
Fichiers utiles : `.pp`, `.epp`, `templates/*.erb`, YAML Hiera, `metadata.json`.
L'extension du nom de fichier détermine le traitement. Envoyez `didChange`
**avant** toute requête, sinon les positions sont fausses.

## Diagnostics

Notification `textDocument/publishDiagnostics` :
`range`, `severity` (1 erreur, 2 avertissement, 3 info, 4 indication), `code` (nom de
la règle), `source` = `puppet-ls`, `message` (le code y figure déjà entre crochets).

## Complétion

`textDocument/completion` renvoie `{"isIncomplete": true, "items": [...]}`.
Déclencheurs : `:` `$` `>` `[`, plus la frappe d'un mot.

| Champ | Sens |
|---|---|
| `label` | texte à afficher |
| `labelDetails.detail` | liste des paramètres, à coller après le label : `(a, b)` |
| `kind` | 3 fonction, 6 variable, 7 classe, 10 attribut, 12 valeur, 14 mot-clé, 15 squelette, 22 ressource, 25 type |
| `detail` | description d'une ligne |
| `documentation` | `{"kind": "markdown", "value": …}` ou chaîne |
| `filterText` | texte à comparer avec ce qui est tapé (filtrer sans tenir compte de la casse) |
| `sortText` | ordre ; le serveur envoie déjà la liste triée |
| `insertText`, `textEdit` | ce qui remplace le mot ; **prendre la colonne de début dans `textEdit.range`** |
| `insertTextFormat` = 2 | squelette : `${1:nom}`, `${1}`, `$0` (position finale) |
| `additionalTextEdits` | préfixe d'espace de noms (`boum::`) à insérer avant le mot |

Appliquez `additionalTextEdits` d'abord si elles sont avant le mot, puis décalez la
colonne de début. Indentez les lignes d'un squelette comme la ligne courante.

La documentation Markdown a toujours la même forme : bloc ` ```puppet ` avec la
signature, ligne `---`, description, `**Paramètres**`, `**Retour**`, puis les
exemples dans des blocs ` ```puppet `.

## Aide à la signature

`textDocument/signatureHelp`, déclencheurs `(` et `,` :
`signatures[].label`, `signatures[].parameters[].label` (sous-chaîne du label),
`activeSignature`, `activeParameter`. Redemandez tant que le curseur est entre les
parenthèses. Plusieurs signatures = plusieurs formes d'appel.

## Autres requêtes

| Méthode | Réponse |
|---|---|
| `textDocument/hover` | `{contents: {kind, value}, range}` ou `null` |
| `textDocument/definition` | emplacement ou `null` |
| `textDocument/references` | liste d'emplacements (`context.includeDeclaration`) |
| `textDocument/documentHighlight` | plages |
| `textDocument/documentSymbol`, `workspace/symbol` | symboles |
| `textDocument/prepareRename`, `rename` | plage, puis `{changes: {uri: [TextEdit]}}` ; pour une classe, `newName` est le nom complet |
| `textDocument/formatting` | un TextEdit pour le document (`.pp` seulement) |
| `textDocument/onTypeFormatting` (`>`) | alignement des `=>` |
| `textDocument/foldingRange` | `{startLine, endLine}` |
| `textDocument/codeAction` | corrections rapides et `source.fixAll`, avec `edit` |
| `puppet/getVersion` | `puppetVersion`, `languageServerVersion`, `*Loaded` |
| `puppet/fixDiagnosticErrors` | `{documentUri, alwaysReturnContent}` → `{documentUri, fixesApplied, newContent}` |

Une méthode inconnue renvoie l'erreur -32601. Terminez par `shutdown` puis `exit`.
