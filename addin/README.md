# ftern Excel Add-in

Thin Office.js task pane + custom functions served directly from `ftern serve --addin` over same-origin HTTPS.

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

## Enterprise Deployment (M365 Admin Center & Excel for the Web)

For finance teams that should not install local `mkcert` certificates or sideload XML files:

1. **Host behind corporate HTTPS:** Run `ftern serve` on an internal host with `--allow-remote` and a strong `FTERN_SERVE_TOKEN`, fronted by your corporate TLS certificate (e.g. `https://ftern.internal.example.com`):
   ```sh
   export FTERN_SERVE_TOKEN="$(openssl rand -hex 32)"
   export FTERN_ADDIN_TLS_CERT=/etc/tls/ftern.crt
   export FTERN_ADDIN_TLS_KEY=/etc/tls/ftern.key
   ftern --ws /srv/ftern/plan.ftern serve --http 0.0.0.0:7471 --allow-remote --addin
   ```
2. **Update manifest URLs:** Replace `https://127.0.0.1:7471` in `addin/manifest.xml` with your corporate HTTPS origin (`https://ftern.internal.example.com`), and validate it with `npx office-addin-manifest validate addin/manifest.xml`.
3. **Centralized deployment:** Upload the updated `manifest.xml` in **Microsoft 365 Admin Center → Settings → Integrated Apps → Upload custom apps**, then assign it to your Finance security group. The **ftern FP&A** ribbon button appears automatically in Excel Desktop (Windows/macOS) and Excel for the Web.
4. **In-memory authentication:** Analysts enter their `FTERN_SERVE_TOKEN` once per session in the task pane; the token stays in browser memory only and is never written to the workbook.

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
