# Tern editor tooling (spec 05 §13)

| What | Where |
|---|---|
| TextMate grammar (VS Code, Sublime, JetBrains, GitHub Linguist) | [`textmate/tern.tmLanguage.json`](textmate/tern.tmLanguage.json), scope `source.tern` |
| Language server | `ftern lsp` (stdio): diagnostics, hover types, go-to-definition, completion of measures, inputs, dimensions, members and versions |
| Formatter | `ftern fmt <dir>` (layout only, comments kept; `--check` for CI, `--annotate` writes inferred types) |

A tree-sitter grammar is not written yet.

## VS Code

Point a minimal extension's `contributes.grammars` at `tern.tmLanguage.json`
with `"language": "tern"` and `"scopeName": "source.tern"`, and run the
language server with the command `ftern lsp`. The server reads only the open
documents and the `.tern` files beside them. It never opens a workspace.
