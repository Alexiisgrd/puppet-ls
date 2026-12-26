# Writing an editor extension for puppet-ls

Everything needed to connect an editor to the server.
[vim-lspkit](https://github.com/Alexiisgrd/vim-lspkit) does exactly this for
Vim 8 and 9.

## Start and transport

- Command: `puppet-ls --stdio`.
- LSP 3.x, JSON-RPC messages after `Content-Length: N\r\n\r\n` (N in bytes).
- One server per project root (the directory holding `environment.conf`,
  `Puppetfile` or `metadata.json`; else the parent of `manifests/`).

## initialize

```json
{
  "rootUri": "file:///path/of/the/project",
  "locale": "en",
  "initializationOptions": {
    "openvoxVersion": "9",
    "extraRoots": ["/opened/directory"],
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

Every option is optional. `locale` (`en`, `fr`...) chooses the language of
the messages, unless `PUPPET_LS_LANG` is set. What the capabilities change:

| Capability | Effect |
|---|---|
| `positionEncodings` holds `utf-8` | columns counted in bytes (else in UTF-16 units) |
| `positionEncoding: "bytes"` (option) | bytes forced, for a client that cannot announce it |
| `snippetSupport` | snippet items too |
| `documentationFormat` starts with `markdown` | Markdown documentation in the items |
| `contentFormat` starts with `markdown` | hover in Markdown |

Then send `initialized`.

## Documents

`textDocument/didOpen`, `didChange` (full text or ranges), `didSave`, `didClose`.
Useful files: `.pp`, `.epp`, `templates/*.erb`, Hiera YAML, `metadata.json`.
The extension of the file name decides how it is handled. Send `didChange`
**before** any request, or the positions are wrong.

## Diagnostics

Notification `textDocument/publishDiagnostics`:
`range`, `severity` (1 error, 2 warning, 3 info, 4 hint), `code` (name of the
rule), `source` = `puppet-ls`, `message` (it already ends with the code in
brackets).

## Completion

`textDocument/completion` returns `{"isIncomplete": true, "items": [...]}`.
Triggers: `:` `$` `>` `[`, and typing a word.

| Field | Meaning |
|---|---|
| `label` | text to show |
| `labelDetails.detail` | list of parameters, to show after the label: `(a, b)` |
| `kind` | 3 function, 6 variable, 7 class, 10 attribute, 12 value, 14 keyword, 15 snippet, 22 resource, 25 type |
| `detail` | one-line description |
| `documentation` | `{"kind": "markdown", "value": ...}` or a string |
| `filterText` | text to compare with what is typed (filter ignoring case) |
| `sortText` | order; the server already sends the list sorted |
| `insertText`, `textEdit` | what replaces the word; **take the start column from `textEdit.range`** |
| `insertTextFormat` = 2 | snippet: `${1:name}`, `${1}`, `$0` (final position) |
| `additionalTextEdits` | namespace prefix (`boom::`) to insert before the word |

Apply `additionalTextEdits` first when they are before the word, then shift the
start column. Indent the lines of a snippet like the current line.

The Markdown documentation always has the same shape: a ` ```puppet ` block
with the signature, a `---` line, the description, `**Parameters**`,
`**Return**`, then the examples in ` ```puppet ` blocks (headings in French
when the messages are).

## Signature help

`textDocument/signatureHelp`, triggers `(` and `,`:
`signatures[].label`, `signatures[].parameters[].label` (substring of the label),
`activeSignature`, `activeParameter`. Ask again while the cursor is between the
parentheses. Several signatures = several forms of call.

## Other requests

| Method | Answer |
|---|---|
| `textDocument/hover` | `{contents: {kind, value}, range}` or `null` |
| `textDocument/definition` | location or `null` |
| `textDocument/references` | list of locations (`context.includeDeclaration`) |
| `textDocument/documentHighlight` | ranges |
| `textDocument/documentSymbol`, `workspace/symbol` | symbols |
| `textDocument/prepareRename`, `rename` | range, then `{changes: {uri: [TextEdit]}}`; for a class, `newName` is the full name |
| `textDocument/formatting` | one TextEdit for the document (`.pp` only) |
| `textDocument/onTypeFormatting` (`>`) | alignment of the `=>` |
| `textDocument/foldingRange` | `{startLine, endLine}` |
| `textDocument/codeAction` | quick fixes and `source.fixAll`, with `edit` |
| `puppet/getVersion` | `puppetVersion`, `languageServerVersion`, `*Loaded` |
| `puppet/fixDiagnosticErrors` | `{documentUri, alwaysReturnContent}` -> `{documentUri, fixesApplied, newContent}` |

An unknown method returns the error -32601. End with `shutdown`, then `exit`.
