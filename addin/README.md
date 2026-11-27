# ftern Excel Add-in

Thin Office.js task pane + custom functions served directly from `ftern serve --addin` over same-origin HTTPS (see [spec/excel_addin_spec.md](../spec/excel_addin_spec.md)).

## Quick Start (Local Loopback HTTPS)

Excel requires an HTTPS task pane. Create a locally trusted certificate for `localhost` / `127.0.0.1` once (ftern never generates or installs certificates):

```sh
# Using mkcert (https://github.com/FiloSottile/mkcert)
mkcert -install
mkcert -cert-file localhost.pem -key-file localhost-key.pem localhost 127.0.0.1 ::1
```

Or with Microsoft's tool:

```sh
npx office-addin-dev-certs install
# Certificates are placed in ~/.office-addin-dev-certs/localhost.crt and localhost.key
```

Start `ftern serve` with `--addin` and the TLS certificate environment variables:

```sh
export FTERN_ADDIN_TLS_CERT=./localhost.pem
export FTERN_ADDIN_TLS_KEY=./localhost-key.pem
ftern --ws plan.ftern serve --http 127.0.0.1:7471 --addin
```

Then sideload [`addin/manifest.xml`](manifest.xml) in Excel:
- **macOS**: copy `addin/manifest.xml` into `~/Library/Containers/com.microsoft.Excel/Data/Documents/wef/` and restart Excel, then click **Home → ftern FP&A**.
- **Windows**: share the folder containing `addin/manifest.xml` as a Trusted Add-in Catalog in Excel **File → Options → Trust Center → Trusted Add-in Catalogs**, then **Insert → My Add-ins → Shared Folder**.
- **Team / Enterprise**: upload `addin/manifest.xml` in the **Microsoft 365 Admin Center → Settings → Integrated Apps**.

## Custom Functions

| Formula | Returns |
|---|---|
| `=FTERN.VALUE(measure, version, "Dim=Key", ...)` | Exact cell value (number when ≤ 15 significant digits, otherwise text) |
| `=FTERN.QUERY(tern_query, [version])` | Spilled dynamic array with headers |
| `=FTERN.STAMP()` | Workspace model hash and current audit sequence number |

## Tests

```sh
node --test addin/test.mjs
```
