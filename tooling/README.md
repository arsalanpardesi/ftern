# Tern editor tooling (spec 05 §13)

| What | Where |
|---|---|
| Tree-sitter grammar (Neovim, Helix, Zed, GitHub) | [`tree-sitter-tern/`](tree-sitter-tern/): `grammar.js`, highlight queries, corpus test. `npx tree-sitter-cli@0.27.1 generate && npx tree-sitter-cli@0.27.1 test`. Every model in the repo parses with no error nodes. |
| TextMate grammar (VS Code, Sublime, JetBrains) | [`textmate/tern.tmLanguage.json`](textmate/tern.tmLanguage.json), scope `source.tern` |
| Language server | `ftern lsp` (stdio): diagnostics, hover types, go-to-definition, and completion of measures, inputs, dimensions, members and versions |
| Formatter | `ftern fmt <dir>`: layout only, keeps comments. `--check` is for CI; `--annotate` writes inferred types. |

The tree-sitter grammar is structural. A file is a sequence of declarations, and each one is headed by its keyword and holds tokens and balanced bracket groups. Validity is the checker's job: `ftern check` or the language server.

## VS Code

Point a minimal extension's `contributes.grammars` at `tern.tmLanguage.json`
with `"language": "tern"` and `"scopeName": "source.tern"`, and run the
language server with the command `ftern lsp`. The server reads only the open
documents and the `.tern` files beside them. It never opens a workspace.
