//! Templates: starter model directories (`ftern init --template`, `ftern template …`,
//! `ftern.init()` in the bindings). Spec 14 §4.1.
//!
//! A template is a directory of `.tern` files plus optional data and notes, and an optional
//! `template.toml` manifest. Three kinds resolve by name:
//!
//! - **built-in** sector templates, compiled into the crate ([`TEMPLATES`]);
//! - **library** templates, one directory each under the user's template library
//!   ([`library_dir`]), added with [`add`];
//! - a **path** to any template directory, used as is.
//!
//! Built-in names are reserved: a library template cannot shadow one. Templates are host-only:
//! no agent verb reaches this module, and nothing here touches a workspace or the network.

use ftern_types::{Code, Error, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Starter models by sector: `(name, description, [(file, source)])`. Each one is tested end
/// to end (crates/ftern/tests/templates.rs): it loads, evaluates on its default assumptions,
/// and its plan postings give a balance sheet that balances.
/// `(file name, source)`.
pub type TemplateFiles = &'static [(&'static str, &'static str)];

pub const TEMPLATES: &[(&str, &str, TemplateFiles)] = &[
    (
        "saas",
        "Subscription software: seats x price, payroll, capex, ARR KPIs",
        &[
            ("model.tern", include_str!("../templates/saas/model.tern")),
            ("functions.tern", include_str!("../templates/saas/functions.tern")),
        ],
    ),
    (
        "retail",
        "Stores x sales per store by category, margin, inventory days, wages and rent",
        &[
            ("model.tern", include_str!("../templates/retail/model.tern")),
            ("functions.tern", include_str!("../templates/retail/functions.tern")),
        ],
    ),
    (
        "manufacturing",
        "Volume x price, bill of materials, labor hours, overhead absorption, capacity",
        &[
            ("model.tern", include_str!("../templates/manufacturing/model.tern")),
            ("functions.tern", include_str!("../templates/manufacturing/functions.tern")),
        ],
    ),
    (
        "services",
        "Professional services: headcount x utilization x bill rate, bonuses, receivable days",
        &[
            ("model.tern", include_str!("../templates/services/model.tern")),
            ("functions.tern", include_str!("../templates/services/functions.tern")),
        ],
    ),
    (
        "real_estate",
        "Area x occupancy x rent, property costs, NOI, mortgage interest, cap-rate value",
        &[
            ("model.tern", include_str!("../templates/real_estate/model.tern")),
            ("functions.tern", include_str!("../templates/real_estate/functions.tern")),
        ],
    ),
    (
        "lending",
        "A loan book roll-forward, yields, cost of funds, provisions, net interest margin",
        &[
            ("model.tern", include_str!("../templates/lending/model.tern")),
            ("functions.tern", include_str!("../templates/lending/functions.tern")),
        ],
    ),
    (
        "healthcare",
        "Visits x payer mix x reimbursement, price concessions, staffing, claims days",
        &[
            ("model.tern", include_str!("../templates/healthcare/model.tern")),
            ("functions.tern", include_str!("../templates/healthcare/functions.tern")),
        ],
    ),
    (
        "energy",
        "Power generation: MW x capacity factor x hours x price, O&M, depreciation",
        &[
            ("model.tern", include_str!("../templates/energy/model.tern")),
            ("functions.tern", include_str!("../templates/energy/functions.tern")),
        ],
    ),
];

/// The manifest file in a template directory. It is read, never copied into a new model.
pub const MANIFEST: &str = "template.toml";
/// Environment variable that names the template library directory.
pub const LIBRARY_ENV: &str = "FTERN_TEMPLATES";
/// File types a template may carry. Everything else (workspaces, binaries, hidden files) is
/// left out when a template is read or added.
pub const FILE_TYPES: &[&str] = &["tern", "csv", "md", "json", "toml"];
/// Limits on one template, so a stray directory cannot fill the library.
pub const MAX_FILES: usize = 256;
pub const MAX_BYTES: u64 = 16 * 1024 * 1024;

/// Where a template comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Builtin,
    Library(PathBuf),
    Path(PathBuf),
}

impl Source {
    pub fn kind(&self) -> &'static str {
        match self {
            Source::Builtin => "built-in",
            Source::Library(_) => "library",
            Source::Path(_) => "path",
        }
    }
    pub fn path(&self) -> Option<&Path> {
        match self {
            Source::Builtin => None,
            Source::Library(p) | Source::Path(p) => Some(p),
        }
    }
}

/// The three-statement tie test a template declares (`[test]` in the manifest). Built-in
/// templates all declare `Budget`, book `mgmt`, 2026-01 to 2026-12.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TieTest {
    pub version: String,
    pub book: String,
    pub from: String,
    pub to: String,
}

/// A resolved template: its files in path order.
#[derive(Debug, Clone)]
pub struct Template {
    pub name: String,
    pub description: String,
    pub source: Source,
    /// `(relative path with '/' separators, contents)`, sorted by path. The manifest is not
    /// among them.
    pub files: Vec<(String, String)>,
    pub test: Option<TieTest>,
}

impl Template {
    /// The `.tern` files, which make up the model.
    pub fn model_files(&self) -> Vec<(String, String)> {
        self.files.iter().filter(|(p, _)| p.ends_with(".tern")).cloned().collect()
    }
}

/// One row of [`list`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub name: String,
    pub description: String,
    pub source: Source,
}

/// The user's template library: `$FTERN_TEMPLATES`, else `$XDG_CONFIG_HOME/ftern/templates`,
/// else `~/.config/ftern/templates`, else `%APPDATA%\ftern\templates`. `None` when none of the
/// variables is set. The directory need not exist yet.
pub fn library_dir() -> Option<PathBuf> {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(p) = var(LIBRARY_ENV) {
        return Some(p);
    }
    if let Some(p) = var("XDG_CONFIG_HOME") {
        return Some(p.join("ftern").join("templates"));
    }
    if let Some(p) = var("HOME") {
        return Some(p.join(".config").join("ftern").join("templates"));
    }
    var("APPDATA").map(|p| p.join("ftern").join("templates"))
}

/// A template name: a lowercase letter, then up to 63 lowercase letters, digits, `_` or `-`.
pub fn check_name(name: &str) -> Result<()> {
    let ok = name.len() <= 64
        && name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if ok {
        Ok(())
    } else {
        Err(Error::new(Code::Name, format!("invalid template name {name:?}"))
            .fix("use a lowercase letter, then lowercase letters, digits, '_' or '-' (at most 64)"))
    }
}

pub fn is_builtin(name: &str) -> bool {
    TEMPLATES.iter().any(|t| t.0 == name)
}

fn builtin(name: &str) -> Option<Template> {
    TEMPLATES.iter().find(|t| t.0 == name).map(|(n, d, files)| Template {
        name: n.to_string(),
        description: d.to_string(),
        source: Source::Builtin,
        files: files.iter().map(|(p, s)| (p.to_string(), s.to_string())).collect(),
        test: Some(TieTest {
            version: "Budget".into(),
            book: "mgmt".into(),
            from: "2026-01".into(),
            to: "2026-12".into(),
        }),
    })
}

fn io(e: impl std::fmt::Display) -> Error {
    Error::new(Code::Io, e.to_string())
}

/// True when the argument names a directory rather than a template: it contains a path
/// separator or starts with `.` or `~`.
pub fn is_path(spec: &str) -> bool {
    spec.contains('/') || spec.contains('\\') || spec.starts_with('.') || spec.starts_with('~')
}

/// Every template: built-ins first in their fixed order, then the library in name order.
/// The second list names library entries that were skipped, and why.
pub fn list(library: Option<&Path>) -> Result<(Vec<Summary>, Vec<String>)> {
    let mut out: Vec<Summary> = TEMPLATES
        .iter()
        .map(|(n, d, _)| Summary {
            name: n.to_string(),
            description: d.to_string(),
            source: Source::Builtin,
        })
        .collect();
    let mut skipped = vec![];
    let Some(lib) = library else { return Ok((out, skipped)) };
    if !lib.is_dir() {
        return Ok((out, skipped));
    }
    let mut names = BTreeMap::new();
    for ent in std::fs::read_dir(lib).map_err(io)? {
        let ent = ent.map_err(io)?;
        let name = ent.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let meta = std::fs::symlink_metadata(ent.path()).map_err(io)?;
        if !meta.is_dir() {
            continue;
        }
        names.insert(name, ent.path());
    }
    for (name, path) in names {
        if check_name(&name).is_err() {
            skipped.push(format!("{}: not a valid template name", path.display()));
        } else if is_builtin(&name) {
            skipped.push(format!("{}: {name} is a built-in template name", path.display()));
        } else {
            match read_manifest(&path) {
                Ok((description, _)) => out.push(Summary {
                    name,
                    description,
                    source: Source::Library(path),
                }),
                Err(e) => skipped.push(format!("{}: {}", path.display(), e.message)),
            }
        }
    }
    Ok((out, skipped))
}

/// Resolve a template by built-in name, library name, or directory path.
pub fn resolve(spec: &str, library: Option<&Path>) -> Result<Template> {
    if is_path(spec) {
        let path = PathBuf::from(spec);
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| spec.to_string());
        return read(&path, name, Source::Path(path.clone()));
    }
    if let Some(t) = builtin(spec) {
        return Ok(t);
    }
    check_name(spec)?;
    if let Some(lib) = library {
        let path = lib.join(spec);
        if path.is_dir() {
            return read(&path, spec.to_string(), Source::Library(path.clone()));
        }
    }
    let (all, _) = list(library)?;
    Err(Error::new(
        Code::Name,
        format!(
            "unknown template {spec}; one of {}",
            all.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ")
        ),
    )
    .fix("`ftern template list` shows them; a directory path also works"))
}

fn read(dir: &Path, name: String, source: Source) -> Result<Template> {
    let (description, test) = read_manifest(dir)?;
    let files = read_files(dir)?;
    Ok(Template {
        name,
        description,
        source,
        files,
        test,
    })
}

/// Read a template directory's files. Symbolic links are refused, hidden entries and files of
/// other types are left out, and the result must hold at least one `.tern` file.
pub fn read_files(dir: &Path) -> Result<Vec<(String, String)>> {
    let meta = std::fs::symlink_metadata(dir).map_err(|e| io(format!("cannot read {}: {e}", dir.display())))?;
    if !meta.is_dir() {
        return Err(io(format!("{} is not a directory", dir.display())));
    }
    let mut out = vec![];
    let mut bytes = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(p) = stack.pop() {
        for ent in std::fs::read_dir(&p).map_err(|e| io(format!("cannot read {}: {e}", p.display())))? {
            let ent = ent.map_err(io)?;
            let path = ent.path();
            let fname = ent.file_name().to_string_lossy().to_string();
            if fname.starts_with('.') {
                continue;
            }
            let meta = std::fs::symlink_metadata(&path).map_err(io)?;
            if meta.file_type().is_symlink() {
                return Err(io(format!("{} is a symbolic link; templates hold plain files only", path.display())));
            }
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            let rel: Vec<String> = path
                .strip_prefix(dir)
                .map_err(io)?
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect();
            let rel = rel.join("/");
            let ext = path.extension().map(|x| x.to_string_lossy().to_ascii_lowercase());
            if rel == MANIFEST || !ext.as_deref().is_some_and(|x| FILE_TYPES.contains(&x)) {
                continue;
            }
            bytes += meta.len();
            if out.len() >= MAX_FILES || bytes > MAX_BYTES {
                return Err(Error::new(
                    Code::Limit,
                    format!("{} is larger than a template may be ({MAX_FILES} files, {MAX_BYTES} bytes)", dir.display()),
                ));
            }
            let src = std::fs::read_to_string(&path).map_err(|e| io(format!("cannot read {}: {e}", path.display())))?;
            out.push((rel, src));
        }
    }
    out.sort();
    if !out.iter().any(|(p, _)| p.ends_with(".tern")) {
        return Err(io(format!("no .tern files in {}", dir.display())));
    }
    Ok(out)
}

/// Parse `template.toml`: `description = "…"` and an optional `[test]` table with `version`,
/// `book`, `from` and `to`. Unknown keys are errors, so a typo is not silently ignored. A
/// missing manifest gives an empty description and no tie test.
pub fn read_manifest(dir: &Path) -> Result<(String, Option<TieTest>)> {
    let path = dir.join(MANIFEST);
    if !path.exists() {
        return Ok((String::new(), None));
    }
    if std::fs::symlink_metadata(&path).map_err(io)?.file_type().is_symlink() {
        return Err(io(format!("{} is a symbolic link", path.display())));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| io(format!("cannot read {}: {e}", path.display())))?;
    parse_manifest(&text).map_err(|e| Error::new(e.code, format!("{}: {}", path.display(), e.message)))
}

/// Parse manifest text (see [`read_manifest`]).
pub fn parse_manifest(text: &str) -> Result<(String, Option<TieTest>)> {
    let bad = |m: String| Error::new(Code::Parse, m);
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| bad(e.message().to_string()))?;
    let mut description = String::new();
    let mut test = None;
    for (k, v) in &table {
        match (k.as_str(), v) {
            ("description", toml::Value::String(s)) => description = s.clone(),
            ("test", toml::Value::Table(t)) => {
                let mut get = BTreeMap::new();
                for (tk, tv) in t {
                    match (tk.as_str(), tv) {
                        ("version" | "book" | "from" | "to", toml::Value::String(s)) => {
                            get.insert(tk.as_str(), s.clone());
                        }
                        _ => return Err(bad(format!("unknown or non-text key test.{tk}"))),
                    }
                }
                let need = |k: &str| get.get(k).cloned().ok_or_else(|| bad(format!("test.{k} is missing")));
                test = Some(TieTest {
                    version: need("version")?,
                    book: need("book")?,
                    from: need("from")?,
                    to: need("to")?,
                });
            }
            _ => return Err(bad(format!("unknown key {k}; a manifest holds description and [test]"))),
        }
    }
    Ok((description, test))
}

fn manifest_text(description: &str, test: Option<&TieTest>) -> String {
    let mut t = toml::Table::new();
    t.insert("description".into(), toml::Value::String(description.to_string()));
    if let Some(tt) = test {
        let mut s = toml::Table::new();
        for (k, v) in [("version", &tt.version), ("book", &tt.book), ("from", &tt.from), ("to", &tt.to)] {
            s.insert(k.into(), toml::Value::String(v.clone()));
        }
        t.insert("test".into(), toml::Value::Table(s));
    }
    t.to_string()
}

/// The model must parse and type-check before it is written anywhere.
fn compile(t: &Template) -> Result<()> {
    ftern_lang::compile(&t.model_files()).map(|_| ())
}

/// Write a template's files into `dir`, creating it. The model is checked first, and no file
/// is written if any target file already exists.
pub fn instantiate(t: &Template, dir: &str) -> Result<Vec<String>> {
    compile(t)?;
    let root = Path::new(dir);
    for (f, _) in &t.files {
        let p = root.join(f);
        if p.exists() {
            return Err(Error::new(Code::Io, format!("{} already exists", p.display())));
        }
    }
    let mut out = vec![];
    for (f, src) in &t.files {
        let p = root.join(f);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        std::fs::write(&p, src).map_err(io)?;
        out.push(p.display().to_string());
    }
    Ok(out)
}

/// Write a template (built-in name, library name or path) into `dir`, using the default
/// library. Refuses to overwrite an existing file.
pub fn write_template(name: &str, dir: &str) -> Result<Vec<String>> {
    instantiate(&resolve(name, library_dir().as_deref())?, dir)
}

/// The default library, or an error naming how to set one.
pub fn require_library() -> Result<PathBuf> {
    library_dir().ok_or_else(|| Error::new(Code::Io, "no template library directory").fix(format!("set {LIBRARY_ENV} to a directory")))
}

/// Add the model directory `src` to the library as `name`. The model must type-check. Only
/// the file types in [`FILE_TYPES`] are copied, so a workspace file next to the model stays
/// behind. `description` overrides the one in `src/template.toml`. With `replace`, an
/// existing library template of that name is replaced; otherwise it is an error.
pub fn add(name: &str, src: &Path, description: Option<&str>, library: &Path, replace: bool) -> Result<PathBuf> {
    check_name(name)?;
    if is_builtin(name) {
        return Err(Error::new(Code::Name, format!("{name} is a built-in template")).fix("choose another name"));
    }
    let mut t = read(src, name.to_string(), Source::Path(src.to_path_buf()))?;
    compile(&t)?;
    if let Some(d) = description {
        t.description = d.to_string();
    }
    let dest = library.join(name);
    if std::fs::symlink_metadata(&dest).is_ok() && !replace {
        return Err(Error::new(Code::Io, format!("template {name} already exists at {}", dest.display())).fix("pass --replace to replace it"));
    }
    std::fs::create_dir_all(library).map_err(io)?;
    // Stage in the library, then swap, so a failed write never leaves a half template.
    let stage = library.join(format!(".{name}.new"));
    let old = library.join(format!(".{name}.old"));
    for p in [&stage, &old] {
        if p.exists() {
            std::fs::remove_dir_all(p).map_err(io)?;
        }
    }
    std::fs::create_dir_all(&stage).map_err(io)?;
    let staged = (|| -> Result<()> {
        for (f, body) in &t.files {
            let p = stage.join(f);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent).map_err(io)?;
            }
            std::fs::write(&p, body).map_err(io)?;
        }
        std::fs::write(stage.join(MANIFEST), manifest_text(&t.description, t.test.as_ref())).map_err(io)
    })();
    if let Err(e) = staged {
        let _ = std::fs::remove_dir_all(&stage);
        return Err(e);
    }
    if dest.exists() {
        std::fs::rename(&dest, &old).map_err(io)?;
    }
    std::fs::rename(&stage, &dest).map_err(io)?;
    if old.exists() {
        std::fs::remove_dir_all(&old).map_err(io)?;
    }
    Ok(dest)
}

/// Remove a library template. Built-in templates cannot be removed.
pub fn remove(name: &str, library: &Path) -> Result<PathBuf> {
    check_name(name)?;
    if is_builtin(name) {
        return Err(Error::new(Code::Name, format!("{name} is a built-in template and cannot be removed")));
    }
    let dest = library.join(name);
    let meta = std::fs::symlink_metadata(&dest).map_err(|_| Error::new(Code::Name, format!("no library template {name}")))?;
    if !meta.is_dir() {
        return Err(Error::new(Code::Io, format!("{} is not a template directory", dest.display())));
    }
    std::fs::remove_dir_all(&dest).map_err(io)?;
    Ok(dest)
}

/// The result of [`test`]: one line per step that passed, and warnings from checks declared
/// `warn`.
#[derive(Debug, Clone, Default)]
pub struct TestReport {
    pub passed: Vec<String>,
    pub warnings: Vec<String>,
}

/// Test a template in an in-memory workspace: it compiles, loads, and evaluates every version
/// with no failing check. With a tie test, plan postings run and the income statement, the
/// balance sheet and the cash flow must satisfy their identities. The first failure is the
/// error.
pub fn test(t: &Template) -> Result<TestReport> {
    let mut rep = TestReport::default();
    let files = t.model_files();
    let cm = ftern_lang::compile(&files)?;
    rep.passed.push(format!("compiles: model {} ({} nodes)", cm.name, cm.nodes.len()));
    let mut ws = crate::Workspace::memory()?;
    ws.load_model(files)?;
    rep.passed.push("loads".into());
    for v in &cm.version_order {
        let r = ws.recalc(std::slice::from_ref(v))?;
        for c in &r.checks {
            if c.failed.is_empty() {
                continue;
            }
            let msg = format!("check {} fails in {} ({} cells)", c.name, c.version, c.failed.len());
            if c.warn {
                rep.warnings.push(msg);
            } else {
                return Err(Error::new(Code::Check, msg).version(v.clone()).cells(c.failed.iter().take(20).cloned()));
            }
        }
        rep.passed.push(format!("evaluates {v}: {} cells", r.cells));
    }
    let Some(tt) = &t.test else { return Ok(rep) };
    let mut run = |op: &str, a: serde_json::Value| -> Result<()> {
        let (_, r) = ws.run(op, &a)?;
        if !r.identity_ok {
            return Err(Error::new(Code::Identity, format!("{op} does not satisfy its identity")).version(tt.version.clone()));
        }
        rep.passed.push(format!("{op}: identity holds"));
        Ok(())
    };
    run("plan_postings_v1", serde_json::json!({"version": tt.version, "book": tt.book}))?;
    run(
        "income_statement_v1",
        serde_json::json!({"book": tt.book, "from": tt.from, "to": tt.to, "version": tt.version}),
    )?;
    run("balance_sheet_v1", serde_json::json!({"book": tt.book, "period": tt.to, "version": tt.version}))?;
    run(
        "cash_flow_indirect_v1",
        serde_json::json!({"book": tt.book, "from": tt.from, "to": tt.to, "version": tt.version, "strict": true}),
    )?;
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for ok in ["a", "my_saas", "acme-2026", "x9"] {
            assert!(check_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", "A", "9x", "_x", "a/b", "..", "a b", &"a".repeat(65)] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn manifest() {
        let (d, t) = parse_manifest("description = \"x\"\n[test]\nversion = \"B\"\nbook = \"m\"\nfrom = \"2026-01\"\nto = \"2026-12\"\n").unwrap();
        assert_eq!(d, "x");
        assert_eq!(t.as_ref().unwrap().book, "m");
        assert_eq!(parse_manifest("").unwrap(), (String::new(), None));
        assert!(parse_manifest("descripton = \"typo\"").is_err());
        assert!(parse_manifest("[test]\nversion = \"B\"").is_err());
        assert!(parse_manifest("[test]\nversion = 1\nbook=\"m\"\nfrom=\"a\"\nto=\"b\"").is_err());
        let text = manifest_text("d", t.as_ref());
        assert_eq!(parse_manifest(&text).unwrap().1, t);
    }

    #[test]
    fn paths_and_names() {
        assert!(is_path("./x") && is_path("a/b") && is_path("~/t") && is_path("..\\t"));
        assert!(!is_path("saas") && !is_path("my_tpl"));
    }
}
