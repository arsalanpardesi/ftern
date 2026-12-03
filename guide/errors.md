# Errors

An operation either succeeds or fails with an error. Nothing is partly committed. Every error has a stable code: messages may improve between releases, but codes do not change within a major version.

## The envelope

```json
{"ok": false, "verb": "query",
 "error": {"code": "FTERN_NAME", "message": "unknown name `Nope`",
           "at": {"line": 1, "col": 7}, "cells": [], "fix": null, "spec_version": "0.3.0"}}
```

- `at` says where: a file, line and column, a measure, a version, an entry or a run.
- `cells` lists up to 20 failing cells in canonical form.
- `fix` is a hint written for a person or an agent, when there is one.
- On the command line, `--json` prints the envelope. Without it, the CLI prints `ftern: ftern(CODE): message` on stderr.
- In Python the error is `ftern.FternError`, and in Node it is `FternError`. Both carry the envelope.

Exit codes: 0 ok, 1 an ftern error, 2 a usage error.

## Codes

| Code | Area | Meaning |
|---|---|---|
| `FTERN_PARSE` | model | Syntax error |
| `FTERN_NAME` | model | Unknown, duplicate or case-colliding name |
| `FTERN_TYPE` | model | Value type mismatch |
| `FTERN_UNIT` | model | Unit algebra violation |
| `FTERN_CURRENCY` | model/value | Currency mismatch, or aggregation over a currency-dependent dimension |
| `FTERN_SHAPE` | model | Dimensions or levels do not align |
| `FTERN_REPLICATE` | model | An additive value would be broadcast |
| `FTERN_AGGREGATE` | model | Summing an intensive value, or a wrong aggregation function for the class |
| `FTERN_CYCLE` | model/data | Same-period dependency cycle, hierarchy cycle, or ownership cycle |
| `FTERN_STATEMENT` | model | Statement or posting coverage error |
| `FTERN_LIMIT` | model | A declared limit was exceeded (dense cells, reciprocal size) |
| `FTERN_DOMAIN` | data | Member unknown, outside its valid period, or outside the measure domain |
| `FTERN_GRAIN` | data | Non-leaf data, or duplicate keys in a binding |
| `FTERN_MISSING` | eval | A required input is blank |
| `FTERN_BLANK` | eval | Blank condition in a strict `if` |
| `FTERN_LOOKUP` | eval | A lookup found zero or several matches |
| `FTERN_DIVZERO` | eval | Division by zero |
| `FTERN_OVERFLOW` | eval | A decimal does not fit 38 digits |
| `FTERN_CONVERGENCE` | eval | A solve block, IRR or iterative function did not converge |
| `FTERN_CHECK` | eval | A user check failed |
| `FTERN_IDENTITY` | operator | An operator identity failed |
| `FTERN_UNBALANCED` | ledger | Debits ≠ credits |
| `FTERN_PERIOD_LOCK` | ledger | Period hard-closed |
| `FTERN_VERSION_LOCK` | planning | Version locked |
| `FTERN_ACTUALS` | planning | Attempt to write actuals outside the ledger |
| `FTERN_ACCOUNT` | ledger | Unknown, invalid or statistical/memo account on a line |
| `FTERN_DIMENSION` | ledger | Missing or disallowed dimension on a line |
| `FTERN_REVERSAL` | ledger | Invalid or duplicate reversal |
| `FTERN_MAP` | ledger | Unmapped source account |
| `FTERN_TAG` | policy | A required tag has no accounts, or an account has no cf_class |
| `FTERN_POLICY` | policy | Unknown or forbidden pack key |
| `FTERN_RATE` | currency | Missing or conflicting FX rate |
| `FTERN_OVERLAP` | data | Overlapping valid periods |
| `FTERN_PERIOD_ALIGN` | consolidation | Ownership change not on a leaf boundary |
| `FTERN_ALLOC` | planning | Allocation weights are blank, zero or singular |
| `FTERN_WEIGHTS` | planning | Spread curve does not sum to 1 |
| `FTERN_BREAKBACK` | planning | Breakback target not linear in one unheld input |
| `FTERN_HOLD` | planning | Every candidate cell is held |
| `FTERN_CONFLICT` | planning | Workspace changed since `if_seq` |
| `FTERN_PROVENANCE` | audit | Source required and missing |
| `FTERN_LINEAGE_OFF` | audit | Lineage requested while recording is off |
| `FTERN_TAMPER` | audit | Audit chain or row hash mismatch |
| `FTERN_SCHEMA` | storage | Workspace version incompatible |
| `FTERN_IO` | storage | File or source unreadable |
| `FTERN_CONNECT` | source | Connector authentication, rate limit, or API failure |
| `FTERN_GUARD` | agent | SQL or request rejected by the guard |
| `FTERN_INTERNAL` | engine | A bug. It always includes a report id and is never expected. |
