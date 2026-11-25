//! The workspace function library (spec 05 §4.9): user functions that live in the workspace
//! rather than in a model directory, so users and agents can add them without editing the
//! model. They compile with every model loaded into the workspace.
//!
//! Rules:
//! - A definition is Tern source holding exactly one `fn` declaration and nothing else: no
//!   sources, settings, measures or headers. Functions are pure expressions, so a library
//!   function can never read files, reach the network or write.
//! - Definitions are append-only (`ftern_model.function_def`), audited, and read through
//!   `as_recorded` like every other recorded row.
//! - A definition must compile with the active model. Redefining or removing a function the
//!   model uses is refused while any version is locked, because it would change a locked
//!   version's numbers.
//! - Size limits: 64 KiB of source per function and 1000 functions per workspace.

use crate::workspace::Workspace;
use duckdb::types::Value as DV;
use ftern_lang::ast::{Decl, ExprKind, FnDecl};
use ftern_store::now_us;
use ftern_types::{Code, Error, Result};
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, BTreeSet};

/// The path the library takes among a model's source files. It cannot be a real file name
/// in a model directory (`read_model_dir` only reads `*.tern` files without angle brackets).
pub const LIBRARY_PATH: &str = "<function library>";
pub const MAX_SOURCE: usize = 64 * 1024;
pub const MAX_FUNCTIONS: usize = 1000;

/// A minimal model for checking library functions when no model is loaded.
const STUB: &str = "tern 1.0\nmodel library\ncalendar Library = monthly(start: 2000-01-01, end: 2001-01-01)\ntime Time = Library\nversion Plan kind budget\n";

#[derive(Clone, Debug, PartialEq)]
pub struct LibraryFn {
    pub name: String,
    pub source: String,
    pub description: String,
    pub recorded_by: String,
}

/// Parse a definition: exactly one `fn` declaration and nothing else.
pub fn parse_definition(source: &str) -> Result<FnDecl> {
    if source.len() > MAX_SOURCE {
        return Err(Error::new(Code::Domain, format!("a function definition is limited to {MAX_SOURCE} bytes")));
    }
    let files = vec![
        ("<header>".to_string(), "tern 1.0\nmodel library\n".to_string()),
        (LIBRARY_PATH.to_string(), source.to_string()),
    ];
    let m = ftern_lang::parse_model_files(&files)?;
    if m.name != "library" || m.pack.is_some() || m.tern_version != "1.0" {
        return Err(Error::new(Code::Parse, "a function definition cannot change the model header"));
    }
    let mut fns = vec![];
    for d in m.decls {
        match d {
            Decl::Fn(f) => fns.push(f),
            _ => {
                return Err(Error::new(Code::Parse, "a function definition may contain only one `fn` declaration")
                    .fix("Write `fn name(param: type, …) -> type = expression`. Measures and sources belong in the model."));
            }
        }
    }
    match fns.len() {
        1 => Ok(fns.remove(0)),
        0 => Err(Error::new(Code::Parse, "no `fn` declaration found")),
        _ => Err(Error::new(Code::Parse, "define one function at a time")),
    }
}

/// The user functions a set of expressions calls, directly or through other functions.
fn functions_used(cm: &ftern_lang::CheckedModel) -> BTreeSet<String> {
    let mut used = BTreeSet::new();
    let mut stack: Vec<String> = vec![];
    let note = |e: &ftern_lang::ast::Expr, stack: &mut Vec<String>| {
        ftern_lang::inline::walk(e, &mut |x| {
            if let ExprKind::Call { name, .. } = &*x.kind
                && cm.fns.contains_key(name)
            {
                stack.push(name.clone());
            }
        });
    };
    for ni in cm.nodes.values() {
        if let Some(e) = ni.expr() {
            note(e, &mut stack);
        }
    }
    while let Some(f) = stack.pop() {
        if used.insert(f.clone())
            && let Some(fd) = cm.fns.get(&f)
        {
            note(&fd.body, &mut stack);
        }
    }
    used
}

impl Workspace {
    /// The current library (as of the `as_recorded` cutoff), in name order.
    pub fn library(&self) -> Result<Vec<LibraryFn>> {
        let cut = DV::BigInt(self.as_recorded.unwrap_or(ftern_types::MAX_TIMESTAMP_US));
        let rows = self.store.rows(
            "SELECT name, action, source, description, recorded_by FROM ftern_model.function_def f WHERE seq = (SELECT max(seq) FROM ftern_model.function_def g WHERE g.name = f.name AND g.recorded_at <= make_timestamp(?)) ORDER BY name",
            &[cut],
        )?;
        let s = |v: &J| v.as_str().unwrap_or("").to_string();
        Ok(rows
            .into_iter()
            .filter(|r| r[1].as_str() == Some("define"))
            .map(|r| LibraryFn {
                name: s(&r[0]),
                source: s(&r[2]),
                description: s(&r[3]),
                recorded_by: s(&r[4]),
            })
            .collect())
    }

    fn library_text(lib: &[LibraryFn]) -> String {
        let mut out = String::new();
        for f in lib {
            out.push_str(f.source.trim_end());
            out.push('\n');
        }
        out
    }

    /// Model files plus the library, ready to compile.
    pub fn with_library(&self, files: Vec<(String, String)>) -> Result<Vec<(String, String)>> {
        let lib = self.library()?;
        Ok(Self::join(files, &lib))
    }

    fn join(mut files: Vec<(String, String)>, lib: &[LibraryFn]) -> Vec<(String, String)> {
        files.retain(|(p, _)| p != LIBRARY_PATH);
        if !lib.is_empty() {
            files.push((LIBRARY_PATH.to_string(), Self::library_text(lib)));
        }
        files
    }

    /// Compile the active model (or the stub, without one) with a candidate library.
    fn compile_with(&self, lib: &[LibraryFn]) -> Result<ftern_lang::CheckedModel> {
        let files = if self.engine.is_some() {
            self.sources.clone()
        } else {
            vec![("library.tern".to_string(), STUB.to_string())]
        };
        ftern_lang::compile(&Self::join(files, lib))
    }

    fn any_locked(&self) -> bool {
        self.engine.as_ref().is_some_and(|e| e.versions.values().any(|v| v.locked))
    }

    /// Check a definition against the active model without storing it. Returns the
    /// function's name and signature.
    pub fn check_function(&self, source: &str) -> Result<J> {
        let fd = parse_definition(source)?;
        let mut lib = self.library()?;
        let existed = lib.iter().any(|f| f.name == fd.name);
        if !existed && lib.len() >= MAX_FUNCTIONS {
            return Err(Error::new(
                Code::Domain,
                format!("the function library holds at most {MAX_FUNCTIONS} functions"),
            ));
        }
        if self.engine.as_ref().is_some_and(|e| e.model.fns.contains_key(&fd.name)) && !existed {
            return Err(Error::new(Code::Name, format!("the model already declares fn {}", fd.name)).fix("Choose another name, or edit the model."));
        }
        lib.retain(|f| f.name != fd.name);
        lib.push(LibraryFn {
            name: fd.name.clone(),
            source: source.to_string(),
            description: String::new(),
            recorded_by: String::new(),
        });
        lib.sort_by(|a, b| a.name.cmp(&b.name));
        let cm = self.compile_with(&lib)?;
        let used = self.engine.as_ref().map(|e| functions_used(&e.model)).unwrap_or_default();
        if existed && used.contains(&fd.name) && self.any_locked() {
            return Err(Error::new(
                Code::VersionLock,
                format!(
                    "fn {} is used by the model and a version is locked; redefining it would change locked numbers",
                    fd.name
                ),
            )
            .fix("Define it under a new name and change the model to use it."));
        }
        let changed: Vec<&String> = cm
            .nodes
            .iter()
            .filter(|(n, ni)| self.engine.as_ref().and_then(|e| e.model.nodes.get(*n)).is_some_and(|old| old.ty != ni.ty))
            .map(|(n, _)| n)
            .collect();
        Ok(json!({
            "name": fd.name,
            "signature": signature(&fd),
            "redefines": existed,
            "used_by_model": used.contains(&fd.name),
            "type_changes": changed,
        }))
    }

    /// Add or replace a library function (append-only, audited).
    pub fn define_function(&mut self, source: &str, description: &str) -> Result<String> {
        self.writable()?;
        if description.len() > 4096 {
            return Err(Error::new(Code::Domain, "a function description is limited to 4096 bytes"));
        }
        let info = self.check_function(source)?;
        let name = info["name"].as_str().unwrap_or("").to_string();
        self.record_function(&name, "define", source, description)?;
        Ok(name)
    }

    /// Remove a library function. Refused while the model uses it.
    pub fn remove_function(&mut self, name: &str) -> Result<()> {
        self.writable()?;
        let mut lib = self.library()?;
        if !lib.iter().any(|f| f.name == name) {
            return Err(Error::new(Code::Name, format!("the library has no function {name}")));
        }
        lib.retain(|f| f.name != name);
        if let Some(e) = &self.engine
            && functions_used(&e.model).contains(name)
        {
            let users: Vec<&String> = e
                .model
                .nodes
                .iter()
                .filter(|(_, ni)| {
                    let mut hit = false;
                    if let Some(x) = ni.expr() {
                        ftern_lang::inline::walk(x, &mut |y| {
                            if matches!(&*y.kind, ExprKind::Call { name: n, .. } if n == name) {
                                hit = true;
                            }
                        });
                    }
                    hit
                })
                .map(|(n, _)| n)
                .collect();
            return Err(Error::new(
                Code::Name,
                format!(
                    "fn {name} is still used by the model ({})",
                    users.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
                ),
            )
            .fix("Change the model first, then remove the function."));
        }
        self.compile_with(&lib)?;
        self.record_function(name, "remove", "", "")
    }

    fn record_function(&mut self, name: &str, action: &str, source: &str, description: &str) -> Result<()> {
        let seq = self.store.next_seq()?;
        let actor = self.actor.clone();
        self.store.tx(|s| {
            s.exec(
                "INSERT INTO ftern_model.function_def VALUES (?, ?, ?, ?, ?, ?, make_timestamp(?), ?)",
                &[
                    DV::Text(name.into()),
                    DV::Text(action.into()),
                    DV::Text(source.into()),
                    DV::Text(description.into()),
                    DV::Text(ftern_store::sha256_hex(source)),
                    DV::Text(actor.clone()),
                    DV::BigInt(now_us()),
                    DV::BigInt(seq),
                ],
            )?;
            let h = s.function_hash(&seq.to_string())?;
            s.audit(
                &actor,
                if action == "define" { "define_function" } else { "remove_function" },
                &seq.to_string(),
                &h,
            )
        })?;
        self.reload()
    }

    /// Evaluate a call such as `gross_margin(100 USD, 60 USD)` with the current library, or
    /// with `source` defined on a scratch copy first. Nothing is stored.
    pub fn test_function(&self, call: &str, source: Option<&str>, version: Option<&str>) -> Result<J> {
        let q = format!("query {call} as result");
        let run = |ws: &Workspace| -> Result<J> {
            match &ws.engine {
                Some(e) => {
                    let versions: Vec<String> = version.map(|v| vec![v.to_string()]).unwrap_or_default();
                    let r = e.query(&q, &versions)?;
                    Ok(crate::json::query_json(&r, 50, e)["first_page"].clone())
                }
                None => Err(Error::new(Code::Name, "no model is loaded")),
            }
        };
        match (source, &self.engine) {
            (None, Some(_)) => run(self),
            (src, _) => {
                // A scratch engine: the active model (or the stub) plus the candidate.
                let mut lib = self.library()?;
                if let Some(s) = src {
                    let fd = parse_definition(s)?;
                    lib.retain(|f| f.name != fd.name);
                    lib.push(LibraryFn {
                        name: fd.name,
                        source: s.to_string(),
                        description: String::new(),
                        recorded_by: String::new(),
                    });
                    lib.sort_by(|a, b| a.name.cmp(&b.name));
                }
                if self.engine.is_some() {
                    let mut copy = self.scratch_copy()?;
                    if let Some(s) = src {
                        copy.define_function(s, "")?;
                    }
                    return run(&copy);
                }
                let cm = self.compile_with(&lib)?;
                let mut ws = Workspace::memory()?;
                ws.engine = Some(ftern_engine::Engine::new(cm)?);
                run(&ws)
            }
        }
    }

    /// A private in-memory copy of this workspace, for trials that must not touch it.
    pub fn scratch_copy(&self) -> Result<Workspace> {
        let dir = std::env::temp_dir().join(format!("ftern-scratch-{}-{}", std::process::id(), now_us()));
        let dir_s = dir.to_string_lossy().to_string();
        let res = (|| {
            self.store.export(&dir_s)?;
            let mut copy = Workspace::memory()?;
            copy.store.import(&dir_s)?;
            copy.reload()?;
            copy.actor = self.actor.clone();
            Ok(copy)
        })();
        let _ = std::fs::remove_dir_all(&dir);
        res
    }

    /// The library as JSON: name, signature, description, who recorded it, and its source.
    pub fn library_json(&self) -> Result<J> {
        let mut out = vec![];
        for f in self.library()? {
            let sig = parse_definition(&f.source).map(|fd| signature(&fd)).unwrap_or_default();
            out.push(json!({"name": f.name, "signature": sig, "description": f.description, "recorded_by": f.recorded_by, "source": f.source}));
        }
        Ok(J::Array(out))
    }
}

/// `name(p: type, …) -> type`.
pub fn signature(fd: &FnDecl) -> String {
    let ps: Vec<String> = fd.params.iter().map(|(n, t)| format!("{n}: {}", type_text(t))).collect();
    format!("{}({}) -> {}", fd.name, ps.join(", "), type_text(&fd.ret))
}

fn type_text(t: &ftern_lang::ast::TypeExpr) -> String {
    use ftern_lang::ast::TypeExpr as T;
    match t {
        T::Number => "number".into(),
        T::Bool => "bool".into(),
        T::Text => "text".into(),
        T::Date => "date".into(),
        T::Period => "period".into(),
        T::Timestamp => "timestamp".into(),
        T::Money { ccy, per } => {
            let mut s = format!("money<{ccy}>");
            for u in per.numerator() {
                s.push('*');
                s.push_str(&u);
            }
            for u in per.denominator() {
                s.push('/');
                s.push_str(&u);
            }
            s
        }
        T::Quantity(u) => format!("quantity<{u}>"),
        T::Member(d) => format!("member<{d}>"),
        T::FxRate(a, b) => format!("fx_rate<{a}/{b}>"),
    }
}

/// Built-in and library functions together, for the `function` verb's list.
pub fn builtins_json() -> J {
    let mut groups: BTreeMap<&str, Vec<J>> = BTreeMap::new();
    for (n, g, sig, doc) in ftern_lang::stdlib::BUILTINS {
        groups.entry(g).or_default().push(json!({"name": n, "signature": sig, "meaning": doc}));
    }
    json!(groups)
}
