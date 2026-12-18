//! The workspace (spec 14 §1): one store, one compiled model, the engine, the ledger, rates
//! and ownership. Every write is persisted append-only with an audit event before it is
//! visible in memory.

use duckdb::types::Value as DV;
use ftern_engine::fx::{Rate, RateStore};
use ftern_engine::pushdown::DEFAULT_MIN_ROWS;
use ftern_engine::{CalcBackend, Engine, Member, Pushdown, Settings, Val, WriteOutcome, WriteReq};
use ftern_lang::CheckedModel;
use ftern_ops::consol::OwnershipEdge;
use ftern_ops::ledger::*;
use ftern_store::pushdown::DbConfig;
use ftern_store::{Store, canon, now_us};
use ftern_types::{Code, Date, Dec, Error, Result};
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, BTreeSet};

/// Member keys per dimension, and a value.
type KeyedVal = (BTreeMap<String, String>, Val);

pub struct Workspace {
    pub store: Store,
    pub engine: Option<Engine>,
    pub ledger: Ledger,
    pub rates: RateStore,
    pub edges: Vec<OwnershipEdge>,
    pub actor: String,
    pub model_hash: Option<String>,
    pub sources: Vec<(String, String)>,
    /// Recorded-time cutoff in microseconds (spec 07 §3.3, 08 §7). `Some(t)` makes this a
    /// read-only view of the workspace as it had been recorded at instant `t`.
    pub as_recorded: Option<i64>,
    /// `calc_backend` and `pushdown_min_rows` (sql_pushdown_spec §9). Set by the host only:
    /// no agent verb reaches them.
    pub calc: (CalcBackend, u64),
    /// Memory limit and spill directory of the pushdown database (sql_pushdown_spec Q4).
    /// Host only.
    pub pushdown_db: DbConfig,
    /// Whether host-side connectors/remote sources may open network sockets (SECURITY.md).
    /// Defaults to `false`. Set by the host only; agents can never turn it on.
    pub allow_remote_sources: bool,
}

/// What [`Workspace::post_atomic`] writes in one transaction.
#[derive(Default)]
pub struct AtomicWrite<'a> {
    pub entries: Vec<Entry>,
    pub rates: Vec<Rate>,
    /// An optional run record: `(operator, arguments, result)`.
    pub run: Option<(&'a str, &'a J, &'a ftern_ops::RunResult)>,
}

fn hi(d: &Dec) -> DV {
    DV::HugeInt(d.coef())
}
fn sc(d: &Dec) -> DV {
    DV::UTinyInt(d.scale())
}
fn txt(s: &str) -> DV {
    DV::Text(s.to_string())
}
fn opt(s: &Option<String>) -> DV {
    match s {
        Some(x) => DV::Text(x.clone()),
        None => DV::Null,
    }
}
fn j_str(v: &J) -> String {
    match v {
        J::String(s) => s.clone(),
        J::Null => String::new(),
        o => o.to_string(),
    }
}
fn j_dec(c: &J, s: &J) -> Result<Option<Dec>> {
    if c.is_null() {
        return Ok(None);
    }
    let coef: i128 = j_str(c).parse().map_err(|_| Error::new(Code::Schema, "bad stored amount"))?;
    let scale = s.as_u64().unwrap_or(0) as u8;
    Dec::new(coef, scale).map(Some)
}

/// SHA-256 over the declarations with source positions removed, so reformatting a model does
/// not change its hash (spec 04 §8).
pub fn model_hash(cm: &CheckedModel) -> String {
    let dbg = format!("{}{:?}{:?}", cm.ast.name, cm.ast.pack, cm.ast.decls);
    let mut out = String::with_capacity(dbg.len());
    let mut rest = dbg.as_str();
    while let Some(i) = rest.find("span: Span {") {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let end = tail.find('}').map(|x| x + 1).unwrap_or(tail.len());
        rest = &tail[end..];
    }
    out.push_str(rest);
    ftern_store::sha256_hex(&out)
}

impl Workspace {
    pub fn open(path: &str) -> Result<Workspace> {
        Workspace::from_store(Store::open(path)?)
    }

    pub fn memory() -> Result<Workspace> {
        Workspace::from_store(Store::memory()?)
    }

    fn from_store(store: Store) -> Result<Workspace> {
        let mut ws = Workspace {
            store,
            engine: None,
            ledger: Ledger::default(),
            rates: RateStore::default(),
            edges: vec![],
            actor: "local".into(),
            model_hash: None,
            sources: vec![],
            as_recorded: None,
            calc: (CalcBackend::Auto, DEFAULT_MIN_ROWS),
            pushdown_db: DbConfig::default(),
            allow_remote_sources: false,
        };
        ws.calc = ws.stored_calc()?;
        ws.pushdown_db = ws.stored_db()?;
        ws.allow_remote_sources = ws.stored_allow_remote_sources()?;
        ws.reload()?;
        Ok(ws)
    }

    /// A read-only view of this workspace as recorded at instant `t` (microseconds since the
    /// epoch): every input cell, journal entry, member list, rate and version recorded after
    /// `t` is left out, and the model is the one that was active at `t` (spec 07 §3.3).
    pub fn snapshot_at(&self, t: i64) -> Result<Workspace> {
        let mut ws = Workspace {
            store: self.store.try_clone()?,
            engine: None,
            ledger: Ledger::default(),
            rates: RateStore::default(),
            edges: vec![],
            actor: self.actor.clone(),
            model_hash: None,
            sources: vec![],
            as_recorded: Some(t),
            calc: self.calc,
            pushdown_db: self.pushdown_db.clone(),
            allow_remote_sources: false,
        };
        ws.reload()?;
        Ok(ws)
    }

    /// The recorded-time cutoff used by replay: the snapshot instant or "no cutoff".
    fn cutoff(&self) -> DV {
        DV::BigInt(self.as_recorded.unwrap_or(ftern_types::MAX_TIMESTAMP_US))
    }

    /// Writes are refused on an `as_recorded` view: history cannot be written into the past.
    pub(crate) fn writable(&self) -> Result<()> {
        match self.as_recorded {
            None => Ok(()),
            Some(t) => Err(Error::new(
                Code::Guard,
                format!("this workspace view is as_recorded {}; it is read-only", ftern_types::format_timestamp_us(t)),
            )
            .fix("Write through the workspace itself, not an as_recorded view.")),
        }
    }

    /// The workspace's stored `calc_backend` and `pushdown_min_rows` (sql_pushdown_spec §9),
    /// the latest recorded value of each; `auto` and 10 000 when never set.
    fn stored_calc(&self) -> Result<(CalcBackend, u64)> {
        let mut out = (CalcBackend::Auto, DEFAULT_MIN_ROWS);
        for r in self.store.rows(
            "SELECT key, value FROM ftern.setting WHERE key IN ('calc_backend', 'pushdown_min_rows') ORDER BY seq",
            &[],
        )? {
            let v = j_str(&r[1]);
            match j_str(&r[0]).as_str() {
                "calc_backend" => out.0 = CalcBackend::parse(&v).unwrap_or(CalcBackend::Auto),
                _ => out.1 = v.parse().unwrap_or(DEFAULT_MIN_ROWS),
            }
        }
        Ok(out)
    }

    /// The stored `allow_remote_sources` setting (default `false`).
    fn stored_allow_remote_sources(&self) -> Result<bool> {
        let mut out = false;
        for r in self
            .store
            .rows("SELECT value FROM ftern.setting WHERE key = 'allow_remote_sources' ORDER BY seq", &[])?
        {
            out = j_str(&r[0]) == "true";
        }
        Ok(out)
    }

    /// Set and persist `allow_remote_sources` (host only; no agent verb reaches this).
    pub fn set_allow_remote_sources(&mut self, allow: bool) -> Result<()> {
        self.writable()?;
        let at = now_us();
        let val = if allow { "true" } else { "false" };
        self.store.tx(|s| {
            let seq = s.next_seq()?;
            s.exec(
                "INSERT INTO ftern.setting VALUES (?, ?, make_timestamp(?), ?)",
                &[txt("allow_remote_sources"), txt(val), DV::BigInt(at), DV::BigInt(seq)],
            )?;
            s.audit(&self.actor, "set_allow_remote_sources", val, val)
        })?;
        self.allow_remote_sources = allow;
        Ok(())
    }

    /// Override `allow_remote_sources` for this session only (host only).
    pub fn use_allow_remote_sources(&mut self, allow: bool) {
        self.allow_remote_sources = allow;
    }

    /// The stored memory limit and spill directory of the pushdown database.
    fn stored_db(&self) -> Result<DbConfig> {
        let mut out = DbConfig::default();
        for r in self.store.rows(
            "SELECT key, value FROM ftern.setting WHERE key IN ('pushdown_memory_limit', 'pushdown_temp_dir') ORDER BY seq",
            &[],
        )? {
            let v = j_str(&r[1]);
            match j_str(&r[0]).as_str() {
                "pushdown_memory_limit" => out.memory_limit = v.parse().ok(),
                _ => out.temp_dir = (!v.is_empty()).then(|| std::path::PathBuf::from(v)),
            }
        }
        Ok(out)
    }

    /// Set the pushdown database's memory limit (bytes) and spill directory, and record them
    /// (host only). Takes effect for the next engine; call `use_calc_backend` to rebuild now.
    pub fn set_pushdown_db(&mut self, cfg: DbConfig) -> Result<()> {
        self.writable()?;
        let at = now_us();
        let limit = cfg.memory_limit.map(|m| m.to_string()).unwrap_or_default();
        let dir = cfg.temp_dir.as_ref().map(|d| d.to_string_lossy().to_string()).unwrap_or_default();
        self.store.tx(|s| {
            for (k, v) in [("pushdown_memory_limit", limit.clone()), ("pushdown_temp_dir", dir.clone())] {
                let seq = s.next_seq()?;
                s.exec(
                    "INSERT INTO ftern.setting VALUES (?, ?, make_timestamp(?), ?)",
                    &[txt(k), txt(&v), DV::BigInt(at), DV::BigInt(seq)],
                )?;
            }
            s.audit(&self.actor, "set_pushdown_db", &limit, &dir)
        })?;
        self.pushdown_db = cfg;
        let (m, r) = self.calc;
        self.use_calc_backend(m, r)
    }

    /// Set the workspace's calculation backend and record it (host only: no agent verb calls
    /// this). Results are the same digits either way; this changes only speed.
    pub fn set_calc_backend(&mut self, mode: CalcBackend, min_rows: u64) -> Result<()> {
        self.writable()?;
        let at = now_us();
        self.store.tx(|s| {
            for (k, v) in [("calc_backend", mode.as_str().to_string()), ("pushdown_min_rows", min_rows.to_string())] {
                let seq = s.next_seq()?;
                s.exec(
                    "INSERT INTO ftern.setting VALUES (?, ?, make_timestamp(?), ?)",
                    &[txt(k), txt(&v), DV::BigInt(at), DV::BigInt(seq)],
                )?;
            }
            s.audit(&self.actor, "set_calc_backend", mode.as_str(), &min_rows.to_string())
        })?;
        self.use_calc_backend(mode, min_rows)
    }

    /// Use a calculation backend for this session only, without recording it (the host's
    /// per-session override, sql_pushdown_spec §9).
    pub fn use_calc_backend(&mut self, mode: CalcBackend, min_rows: u64) -> Result<()> {
        self.calc = (mode, min_rows);
        let hash = self.model_hash.clone();
        if let (Some(e), Some(h)) = (self.engine.as_mut(), hash) {
            e.detach_sql();
            if mode != CalcBackend::Native {
                let backend = ftern_store::pushdown::StoreBackend::with_config(&self.pushdown_db)?;
                e.attach_sql(Pushdown::new(Box::new(backend), mode, min_rows, &h)?);
            }
        }
        Ok(())
    }

    /// The greatest journal `posted_seq` recorded at or before instant `t`, for ledger reads
    /// with `as_recorded` (spec 08 §7). `None` when nothing had been posted yet.
    pub fn posted_seq_at(&self, t: i64) -> Result<u64> {
        let r = self.store.rows(
            "SELECT coalesce(max(posted_seq), 0) FROM ftern.journal_entry WHERE posted_at <= make_timestamp(?)",
            &[DV::BigInt(t)],
        )?;
        Ok(r.first().and_then(|x| x[0].as_u64()).unwrap_or(0))
    }

    pub fn engine(&self) -> Result<&Engine> {
        self.engine
            .as_ref()
            .ok_or_else(|| Error::new(Code::Name, "no model is loaded").fix("Load one with `ftern load <dir>` or ws.load_model()."))
    }
    pub fn engine_mut(&mut self) -> Result<&mut Engine> {
        self.engine.as_mut().ok_or_else(|| Error::new(Code::Name, "no model is loaded"))
    }

    pub fn settings(&self) -> Result<Settings> {
        match &self.engine {
            Some(e) => Ok(e.settings.clone()),
            None => Settings::for_pack("fpa_v1", &BTreeMap::new()),
        }
    }

    // ---------- model ----------

    /// Compile and store a model; the workspace's data is replayed onto the new model.
    pub fn load_model(&mut self, files: Vec<(String, String)>) -> Result<String> {
        self.writable()?;
        // The workspace function library compiles with every model (spec 05 §4.9).
        let cm = ftern_lang::compile(&self.with_library(files.clone())?).map_err(|e| {
            if e.code == Code::Name && e.at.file.as_deref() == Some(crate::functions::LIBRARY_PATH) {
                e.fix("The workspace function library defines this name too: rename it in the model, or remove it with `ftern fn remove`.")
            } else {
                e
            }
        })?;
        let hash = model_hash(&cm);
        // Validate the model against existing data before storing it.
        let mut trial = Workspace {
            store: Store::memory()?,
            engine: None,
            ledger: Ledger::default(),
            rates: RateStore::default(),
            edges: vec![],
            actor: self.actor.clone(),
            model_hash: None,
            sources: vec![],
            as_recorded: None,
            calc: (CalcBackend::Auto, DEFAULT_MIN_ROWS),
            pushdown_db: DbConfig::default(),
            allow_remote_sources: false,
        };
        trial.install(cm.clone())?;
        let seq = self.store.next_seq()?;
        let at = now_us();
        self.store.tx(|s| {
            s.exec("UPDATE ftern_model.model SET active = false WHERE active", &[])?;
            s.exec(
                "INSERT INTO ftern_model.model VALUES (?, ?, make_timestamp(?), ?, true, ?)",
                &[txt(&hash), txt(&cm.ast.tern_version), DV::BigInt(at), txt(&self.actor), DV::BigInt(seq)],
            )?;
            // Source files are keyed by the compiled model's hash (spec 07): one row per
            // (model_hash, path). Loading a model whose hash is already stored, such as
            // re-applying it, or the scratch copy `model_check` loads, adds no source rows.
            // Otherwise reload would read every file twice.
            let stored: BTreeSet<String> = s
                .rows("SELECT path FROM ftern_model.source_file WHERE model_hash = ?", &[txt(&hash)])?
                .into_iter()
                .map(|r| j_str(&r[0]))
                .collect();
            for (path, content) in &files {
                if stored.contains(path) {
                    continue;
                }
                s.exec(
                    "INSERT INTO ftern_model.source_file VALUES (?, ?, ?, ?)",
                    &[txt(&hash), txt(path), txt(content), txt(&ftern_store::sha256_hex(content))],
                )?;
            }
            s.audit(&self.actor, "load_model", &hash, &hash)
        })?;
        self.reload()?;
        Ok(hash)
    }

    fn install(&mut self, cm: CheckedModel) -> Result<()> {
        let hash = model_hash(&cm);
        self.model_hash = Some(hash.clone());
        let mut engine = Engine::new(cm)?;
        if self.calc.0 != CalcBackend::Native {
            let backend = ftern_store::pushdown::StoreBackend::with_config(&self.pushdown_db)?;
            engine.attach_sql(Pushdown::new(Box::new(backend), self.calc.0, self.calc.1, &hash)?);
        }
        self.ledger = Ledger {
            calendar: Some(engine.model.calendar().clone()),
            allow_restatement: engine.settings.flag("allow_restatement"),
            ..Default::default()
        };
        self.engine = Some(engine);
        self.ledger_from_model()?;
        Ok(())
    }

    /// Entities, books and accounts declared as members of the Entity, Book and Account
    /// dimensions (spec 04 §3, §4).
    fn ledger_from_model(&mut self) -> Result<()> {
        let e = self.engine()?;
        let attr = |d: &ftern_engine::data::DimData, i: usize, a: &str| -> String {
            match d.members[i].attrs.get(a) {
                Some(Val::Text(s)) => s.to_string(),
                Some(Val::Blank) | None => String::new(),
                Some(o) => o.to_string(),
            }
        };
        let mut entities = BTreeMap::new();
        if let Some(d) = e.data.dim("Entity") {
            for (i, m) in d.members.iter().enumerate() {
                let ccy = attr(d, i, "currency");
                if ccy.is_empty() {
                    return Err(Error::new(Code::Currency, format!("entity {} needs a currency", m.key)));
                }
                let cp = attr(d, i, "counterparty_code");
                entities.insert(
                    m.key.clone(),
                    Entity {
                        key: m.key.clone(),
                        name: m.name.clone(),
                        currency: ccy,
                        counterparty_code: (!cp.is_empty()).then_some(cp),
                    },
                );
            }
        }
        let mut books = BTreeMap::new();
        if let Some(d) = e.data.dim("Book") {
            for (i, m) in d.members.iter().enumerate() {
                let ent = attr(d, i, "entity");
                let ccy = entities
                    .get(&ent)
                    .map(|x: &Entity| x.currency.clone())
                    .unwrap_or_else(|| attr(d, i, "currency"));
                books.insert(
                    m.key.clone(),
                    Book {
                        key: m.key.clone(),
                        entity: ent,
                        basis: attr(d, i, "basis"),
                        role: attr(d, i, "role"),
                        currency: ccy,
                    },
                );
            }
        } else {
            let single = entities.len() == 1;
            for ent in entities.values() {
                let key = if single { "mgmt".to_string() } else { format!("{}.mgmt", ent.key) };
                books.insert(
                    key.clone(),
                    Book {
                        key,
                        entity: ent.key.clone(),
                        basis: "management".into(),
                        role: "local".into(),
                        currency: ent.currency.clone(),
                    },
                );
            }
        }
        let mut accounts = BTreeMap::new();
        if let Some(d) = e.data.dim("Account") {
            for (i, m) in d.members.iter().enumerate() {
                let ty_s = attr(d, i, "type");
                let ty = AccountType::parse(&ty_s).ok_or_else(|| {
                    Error::new(
                        Code::Account,
                        format!(
                            "account {} has type `{ty_s}`; use asset, liability, equity, revenue, expense (or contra_/statistical/memo)",
                            m.key
                        ),
                    )
                })?;
                let tags: BTreeSet<String> = attr(d, i, "tags").split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                let cf = attr(d, i, "cf_class");
                let cfc = attr(d, i, "cf_code");
                let only = attr(d, i, "book");
                let monetary = matches!(d.members[i].attrs.get("monetary"), Some(Val::Bool(true)));
                if ty.is_bs() && cf.is_empty() {
                    return Err(Error::new(
                        Code::Tag,
                        format!(
                            "balance sheet account {} needs cf_class (operating, investing, financing, cash or non_cash)",
                            m.key
                        ),
                    ));
                }
                // Only the classes the cash flow statement places (spec 04 §3). An unknown one,
                // such as a typo, would otherwise fall outside every cash-flow line.
                if !cf.is_empty() && !matches!(cf.as_str(), "operating" | "investing" | "financing" | "cash" | "non_cash") {
                    return Err(Error::new(
                        Code::Tag,
                        format!("account {} has cf_class `{cf}`; use operating, investing, financing, cash or non_cash", m.key),
                    ));
                }
                for bk in books.keys() {
                    if !only.is_empty() && &only != bk {
                        continue;
                    }
                    accounts.insert(
                        (bk.clone(), m.key.clone()),
                        Account {
                            book: bk.clone(),
                            key: m.key.clone(),
                            name: m.name.clone(),
                            ty,
                            monetary,
                            cf_class: (!cf.is_empty()).then(|| cf.clone()),
                            cf_code: (!cfc.is_empty()).then(|| cfc.clone()),
                            tags: tags.clone(),
                            required_dims: vec![],
                        },
                    );
                }
            }
        }
        self.ledger.entities = entities;
        self.ledger.books = books;
        self.ledger.accounts = accounts;
        Ok(())
    }

    /// Rebuild in-memory state from the store.
    pub fn reload(&mut self) -> Result<()> {
        let m = match self.as_recorded {
            None => self
                .store
                .rows("SELECT model_hash FROM ftern_model.model WHERE active ORDER BY seq DESC LIMIT 1", &[])?,
            // `active` is a current flag; at an earlier instant the latest model loaded by
            // then was the active one.
            Some(t) => self.store.rows(
                "SELECT model_hash FROM ftern_model.model WHERE loaded_at <= make_timestamp(?) ORDER BY seq DESC LIMIT 1",
                &[DV::BigInt(t)],
            )?,
        };
        self.engine = None;
        self.ledger = Ledger::default();
        self.rates = RateStore::default();
        self.edges = vec![];
        if let Some(r) = m.first() {
            let hash = j_str(&r[0]);
            let files: Vec<(String, String)> = self
                .store
                .rows(
                    "SELECT path, content FROM ftern_model.source_file WHERE model_hash = ? ORDER BY path",
                    &[txt(&hash)],
                )?
                .into_iter()
                .map(|r| (j_str(&r[0]), j_str(&r[1])))
                .collect();
            let cm = ftern_lang::compile(&self.with_library(files.clone())?)?;
            self.sources = files;
            self.install(cm)?;
            self.replay()?;
        }
        Ok(())
    }

    fn replay(&mut self) -> Result<()> {
        // Members: the latest batch per dimension replaces the members.
        let cut = self.cutoff();
        let rows = self.store.rows("SELECT dim, key, name, attrs, seq FROM ftern.member WHERE seq = (SELECT max(seq) FROM ftern.member m2 WHERE m2.dim = ftern.member.dim AND m2.recorded_at <= make_timestamp(?)) ORDER BY dim, key", std::slice::from_ref(&cut))?;
        let mut by_dim: BTreeMap<String, Vec<Member>> = BTreeMap::new();
        for r in rows {
            let attrs: BTreeMap<String, Val> = serde_json::from_str::<BTreeMap<String, J>>(&j_str(&r[3]))
                .unwrap_or_default()
                .into_iter()
                .map(|(k, v)| (k, if v.is_null() { Val::Blank } else { Val::text(&j_str(&v)) }))
                .collect();
            by_dim.entry(j_str(&r[0])).or_default().push(Member {
                key: j_str(&r[1]),
                name: j_str(&r[2]),
                attrs,
            });
        }
        for (d, ms) in by_dim {
            self.engine_mut()?.set_members(&d, ms)?;
        }
        if !self.engine()?.data.dims.is_empty() {
            self.ledger_from_model()?;
        }
        let edges = self.store.rows(
            "SELECT dim, parent, child FROM ftern.hierarchy_edge WHERE recorded_at <= make_timestamp(?) ORDER BY seq",
            std::slice::from_ref(&cut),
        )?;
        let mut he: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        for r in edges {
            he.entry(j_str(&r[0])).or_default().push((j_str(&r[1]), j_str(&r[2])));
        }
        for (d, es) in he {
            self.engine_mut()?.data.set_hierarchy_edges(&d, &es)?;
        }
        let rel = self.store.rows("SELECT relation, fields FROM ftern.relation_row WHERE seq = (SELECT max(seq) FROM ftern.relation_row r2 WHERE r2.relation = ftern.relation_row.relation AND r2.recorded_at <= make_timestamp(?)) ORDER BY relation, row_id", std::slice::from_ref(&cut))?;
        let mut by_rel: BTreeMap<String, Vec<BTreeMap<String, Val>>> = BTreeMap::new();
        for r in rel {
            let f: BTreeMap<String, J> = serde_json::from_str(&j_str(&r[1])).unwrap_or_default();
            by_rel
                .entry(j_str(&r[0]))
                .or_default()
                .push(f.into_iter().map(|(k, v)| (k, Val::text(&j_str(&v)))).collect());
        }
        for (rn, rows) in by_rel {
            self.engine_mut()?.set_relation_rows(&rn, rows)?;
        }
        // Versions created or locked at run time.
        let vs = self.store.rows(
            "SELECT version, kind, parent, horizon_from, horizon_to, locked FROM ftern.version WHERE recorded_at <= make_timestamp(?) ORDER BY seq",
            std::slice::from_ref(&cut),
        )?;
        for r in vs {
            let name = j_str(&r[0]);
            let e = self.engine_mut()?;
            if !e.versions.contains_key(&name) {
                let hz = match (r[3].as_i64(), r[4].as_i64()) {
                    (Some(a), Some(b)) => Some((a as usize, b as usize)),
                    _ => None,
                };
                let parent = j_str(&r[2]);
                e.create_version(&name, &j_str(&r[1]), (!parent.is_empty()).then_some(parent.as_str()), hz)?;
            }
            if r[5].as_bool() == Some(true) {
                e.versions.get_mut(&name).expect("version").locked = true;
            }
        }
        // Rates and ownership.
        for r in self.store.rows(
            "SELECT rate_id, base, quote, rate_type, valid_from, valid_to, price_coef, price_scale, source FROM ftern.fx_rate WHERE recorded_at <= make_timestamp(?) ORDER BY seq",
            std::slice::from_ref(&cut),
        )? {
            self.rates.add(Rate {
                id: j_str(&r[0]),
                base: j_str(&r[1]),
                quote: j_str(&r[2]),
                rate_type: j_str(&r[3]),
                valid_from: Date::parse(&j_str(&r[4]))?,
                valid_to: Date::parse(&j_str(&r[5]))?,
                price: j_dec(&r[6], &r[7])?.unwrap_or(Dec::ONE),
                source: j_str(&r[8]),
            })?;
        }
        if let Some(Val::Text(p)) = self.engine()?.settings.values.get("fx_pivot") {
            self.rates.pivot = Some(p.to_string());
        }
        self.engine_mut()?.rates = self.rates.clone();
        for r in self.store.rows("SELECT parent, child, economic_coef, economic_scale, voting_coef, voting_scale, control, method_override, valid_from, valid_to FROM ftern.ownership_edge WHERE recorded_at <= make_timestamp(?) ORDER BY seq", std::slice::from_ref(&cut))? {
            self.edges.push(OwnershipEdge {
                parent: j_str(&r[0]),
                child: j_str(&r[1]),
                economic: j_dec(&r[2], &r[3])?.unwrap_or(Dec::ZERO),
                voting: j_dec(&r[4], &r[5])?.unwrap_or(Dec::ZERO),
                control: r[6].as_bool().unwrap_or(false),
                method_override: (!j_str(&r[7]).is_empty()).then(|| j_str(&r[7])),
                valid_from: Date::parse(&j_str(&r[8]))?,
                valid_to: Date::parse(&j_str(&r[9]))?,
            });
        }
        // Ledger.
        for r in self.store.rows(
            "SELECT book, source, account FROM ftern.account_map WHERE recorded_at <= make_timestamp(?) ORDER BY seq",
            std::slice::from_ref(&cut),
        )? {
            self.ledger.account_map.push(AccountMapRow {
                book: j_str(&r[0]),
                source: j_str(&r[1]),
                account: j_str(&r[2]),
            });
        }
        for r in self.store.rows(
            "SELECT book, period_key, status, seq FROM ftern.period_status WHERE recorded_at <= make_timestamp(?) ORDER BY seq",
            std::slice::from_ref(&cut),
        )? {
            let st = match j_str(&r[2]).as_str() {
                "hard_closed" => PeriodStatus::HardClosed,
                "soft_closed" => PeriodStatus::SoftClosed,
                _ => PeriodStatus::Open,
            };
            let seq = r[3].as_u64().unwrap_or(0);
            self.ledger.status.entry((j_str(&r[0]), j_str(&r[1]))).or_default().push((seq, st));
            self.ledger.seq = self.ledger.seq.max(seq);
        }
        self.load_entries()?;
        // Inputs: current values.
        // The current value as of the cutoff: the greatest seq written by then (spec 07 §3.3).
        let cells = self.store.rows(
            "SELECT input, version, coords, value_coef, value_scale, value_text, blank FROM (SELECT *, row_number() OVER (PARTITION BY input, version, coords_hash ORDER BY seq DESC) AS rn FROM ftern.input_cell WHERE written_at <= make_timestamp(?)) WHERE rn = 1 ORDER BY input, version, seq",
            std::slice::from_ref(&cut),
        )?;
        let mut grouped: BTreeMap<(String, String), Vec<KeyedVal>> = BTreeMap::new();
        for r in cells {
            let keys: BTreeMap<String, String> = serde_json::from_str(&j_str(&r[2])).unwrap_or_default();
            let v = if r[6].as_bool() == Some(true) {
                Val::Blank
            } else if let Some(d) = j_dec(&r[3], &r[4])? {
                Val::Num(d)
            } else {
                Val::text(&j_str(&r[5]))
            };
            grouped.entry((j_str(&r[0]), j_str(&r[1]))).or_default().push((keys, v));
        }
        for ((input, version), rows) in grouped {
            let e = self.engine_mut()?;
            if e.model.nodes.contains_key(&input) && (version == "*" || e.versions.contains_key(&version)) {
                let v = if version == "*" {
                    e.model.version_order.first().cloned().unwrap_or_default()
                } else {
                    version
                };
                e.load_input_cells(&input, &v, &rows)?;
            }
        }
        for r in self.store.rows(
            "SELECT version, input, coords, held FROM ftern.hold WHERE recorded_at <= make_timestamp(?) ORDER BY seq",
            std::slice::from_ref(&cut),
        )? {
            let keys: BTreeMap<String, String> = serde_json::from_str(&j_str(&r[2])).unwrap_or_default();
            let held = r[3].as_bool().unwrap_or(false);
            self.engine_mut()?.hold(&j_str(&r[0]), &j_str(&r[1]), &keys, held)?;
        }
        self.refresh_ledger_inputs()?;
        Ok(())
    }

    fn load_entries(&mut self) -> Result<()> {
        let es = self.store.rows(
            "SELECT entry_id, book, entity, period_key, entry_type, entry_date, posted_seq, posted_by, reverses_entry_id, description, txn_ccy, late, version, source_document_id FROM ftern.journal_entry WHERE posted_at <= make_timestamp(?) ORDER BY posted_seq",
            &[self.cutoff()],
        )?;
        let lines = self.store.rows(
            "SELECT entry_id, line_no, account, debit_coef, debit_scale, credit_coef, credit_scale, fdebit_coef, fdebit_scale, fcredit_coef, fcredit_scale, rate_id, counterparty_entity, memo FROM ftern.journal_line ORDER BY entry_id, line_no",
            &[],
        )?;
        let dims = self.store.rows("SELECT entry_id, line_no, dim, member FROM ftern.journal_line_dim", &[])?;
        let mut by_entry: BTreeMap<String, Vec<Line>> = BTreeMap::new();
        let mut dim_map: BTreeMap<(String, i64), BTreeMap<String, String>> = BTreeMap::new();
        for r in dims {
            dim_map
                .entry((j_str(&r[0]), r[1].as_i64().unwrap_or(0)))
                .or_default()
                .insert(j_str(&r[2]), j_str(&r[3]));
        }
        for r in lines {
            let id = j_str(&r[0]);
            let no = r[1].as_i64().unwrap_or(0);
            by_entry.entry(id.clone()).or_default().push(Line {
                account: j_str(&r[2]),
                debit: j_dec(&r[3], &r[4])?.unwrap_or(Dec::ZERO),
                credit: j_dec(&r[5], &r[6])?.unwrap_or(Dec::ZERO),
                fdebit: j_dec(&r[7], &r[8])?,
                fcredit: j_dec(&r[9], &r[10])?,
                rate_id: (!j_str(&r[11]).is_empty()).then(|| j_str(&r[11])),
                counterparty: (!j_str(&r[12]).is_empty()).then(|| j_str(&r[12])),
                dims: dim_map.remove(&(id, no)).unwrap_or_default(),
                memo: (!j_str(&r[13]).is_empty()).then(|| j_str(&r[13])),
            });
        }
        // Plan entries: only the latest generation per version is current.
        let mut latest_plan: BTreeMap<String, u64> = BTreeMap::new();
        for r in &es {
            let v = j_str(&r[12]);
            if !v.is_empty() {
                let s = r[6].as_u64().unwrap_or(0);
                let generation = j_str(&r[9]);
                let g = generation.rsplit(" gen ").next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(s);
                let e = latest_plan.entry(v).or_insert(0);
                *e = (*e).max(g);
            }
        }
        for r in es {
            let id = j_str(&r[0]);
            let version = j_str(&r[12]);
            if !version.is_empty() {
                let generation = j_str(&r[9]);
                let g = generation.rsplit(" gen ").next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
                if Some(&g) != latest_plan.get(&version) {
                    continue;
                }
            }
            let ty = EntryType::parse(&j_str(&r[4])).ok_or_else(|| Error::new(Code::Schema, "bad entry type"))?;
            let seq = r[6].as_u64().unwrap_or(0);
            self.ledger.seq = self.ledger.seq.max(seq);
            self.ledger.entries.push(Entry {
                lines: by_entry.remove(&id).unwrap_or_default(),
                id,
                book: j_str(&r[1]),
                entity: j_str(&r[2]),
                period: j_str(&r[3]),
                entry_type: ty,
                date: Date::parse(&j_str(&r[5]))?,
                txn_ccy: j_str(&r[10]),
                reverses: (!j_str(&r[8]).is_empty()).then(|| j_str(&r[8])),
                description: j_str(&r[9]),
                posted_seq: seq,
                posted_by: j_str(&r[7]),
                late: r[11].as_bool().unwrap_or(false),
                version: (!version.is_empty()).then_some(version),
                source_document: (!j_str(&r[13]).is_empty()).then(|| j_str(&r[13])),
                confidence: None,
            });
        }
        Ok(())
    }

    /// Load ledger-bound inputs (`source ledger.activity(book: B)` / `ledger.balance`) for
    /// every actual version (spec 09 §1).
    pub fn refresh_ledger_inputs(&mut self) -> Result<()> {
        let Some(e) = &self.engine else { return Ok(()) };
        let model = e.model.clone();
        let actual_versions: Vec<String> = e.versions.values().filter(|v| v.kind == "actual").map(|v| v.name.clone()).collect();
        for (name, node) in &model.nodes {
            let ftern_lang::NodeKind::Input(decl) = &node.kind else { continue };
            let Some((kind, book)) = &decl.source else { continue };
            if !kind.starts_with("ledger") {
                continue;
            }
            let cumulative = kind == "ledger.balance";
            let dims: Vec<String> = node.ty.shape.keys().cloned().collect();
            let cal = model.calendar();
            let mut cells: BTreeMap<BTreeMap<String, String>, Dec> = BTreeMap::new();
            for en in self
                .ledger
                .entries
                .iter()
                .filter(|x| &x.book == book && x.version.is_none() && x.entry_type != EntryType::Close)
            {
                let Some(pi) = cal.by_key(&en.period) else { continue };
                for ln in &en.lines {
                    let acct = self.ledger.account(book, &ln.account)?;
                    let net = ln.fnet()?.unwrap_or(ln.net()?);
                    let v = if decl.signed_presentation && !acct.ty.debit_normal() {
                        net.neg()
                    } else {
                        net
                    };
                    let periods: Vec<usize> = if cumulative { (pi..cal.periods.len()).collect() } else { vec![pi] };
                    for p in periods {
                        let mut k = BTreeMap::new();
                        for d in &dims {
                            let val = match d.as_str() {
                                "Account" => ln.account.clone(),
                                "Entity" => en.entity.clone(),
                                x if *x == model.time_dim => cal.periods[p].key.clone(),
                                x => match ln.dims.get(x) {
                                    Some(m) => m.clone(),
                                    None => {
                                        return Err(Error::new(
                                            Code::Dimension,
                                            format!("input {name} needs dimension {x} on every ledger line (entry {})", en.id),
                                        ));
                                    }
                                },
                            };
                            k.insert(d.clone(), val);
                        }
                        let c = cells.entry(k).or_insert(Dec::ZERO);
                        *c = c.add(&v)?;
                    }
                }
            }
            let rows: Vec<(BTreeMap<String, String>, Val)> = cells.into_iter().map(|(k, v)| (k, Val::Num(v))).collect();
            for v in &actual_versions {
                self.engine_mut()?.load_input_cells(name, v, &rows)?;
            }
        }
        Ok(())
    }

    // ---------- writes ----------

    /// Current audit head for polling and optimistic concurrency (`head` verb, excel_addin_spec §5).
    pub fn head(&self) -> Result<(i64, Option<String>, Option<String>)> {
        let (seq, at) = self.store.audit_head()?;
        Ok((seq, self.model_hash.clone(), at.map(ftern_types::format_timestamp_us)))
    }

    pub fn write(&mut self, req: &WriteReq, reason: Option<&str>) -> Result<WriteOutcome> {
        let mut outs = self.write_many(std::slice::from_ref(req), reason)?;
        Ok(outs.remove(0))
    }

    /// Several writes as one batch: every one is validated in memory first, then they are
    /// persisted together in one transaction with one audit event, or not at all.
    pub fn write_many(&mut self, reqs: &[WriteReq], reason: Option<&str>) -> Result<Vec<WriteOutcome>> {
        self.write_many_if_seq(reqs, reason, None)
    }

    /// Batch write with optional optimistic concurrency check (`if_seq`). Refuses with
    /// `FTERN_CONFLICT` if a write touching any of the same `(input, version)` pairs (or a model
    /// change) has landed after `if_seq`.
    pub fn write_many_if_seq(&mut self, reqs: &[WriteReq], reason: Option<&str>, if_seq: Option<i64>) -> Result<Vec<WriteOutcome>> {
        if reqs.iter().any(|r| !r.dry_run) {
            self.writable()?;
            if let Some(expected) = if_seq {
                let mut targets: Vec<(String, String)> = reqs.iter().filter(|r| !r.dry_run).map(|r| (r.target.clone(), r.version.clone())).collect();
                targets.sort();
                targets.dedup();
                if self.store.has_input_writes_since(expected, &targets)? {
                    let (cur_seq, _) = self.store.audit_head()?;
                    return Err(
                        Error::new(Code::Conflict, format!("workspace changed since audit seq {expected} (current seq {cur_seq})"))
                            .fix("Refresh the grid from the workspace, then replay your edits."),
                    );
                }
            }
        }
        let mut outs = vec![];
        for req in reqs {
            match self.engine_mut()?.write(req) {
                Ok(o) => outs.push(o),
                Err(e) => {
                    if outs.iter().any(|o: &WriteOutcome| o.committed) {
                        // Undo the in-memory part of the batch: the store is the source of truth.
                        self.reload()?;
                    }
                    return Err(e);
                }
            }
        }
        let changes: Vec<(&WriteReq, &ftern_engine::CellChange)> = reqs
            .iter()
            .zip(&outs)
            .filter(|(r, _)| !r.dry_run)
            .flat_map(|(r, o)| o.changes.iter().map(move |c| (r, c)))
            .collect();
        if changes.is_empty() {
            return Ok(outs);
        }
        let batch = format!("B{:010}", self.store.next_seq()?);
        let at = now_us();
        let actor = self.actor.clone();
        let e = self.engine()?;
        let shared_of = |input: &str| matches!(e.model.nodes.get(input).map(|n| &n.kind), Some(ftern_lang::NodeKind::Input(d)) if d.shared);
        type Row = (String, String, String, Val, bool, BTreeMap<String, String>, Option<String>);
        let rows: Vec<Row> = changes
            .iter()
            .map(|(r, ch)| {
                let mode = format!("{:?}", r.mode).to_lowercase();
                let cell_reason = match (r.via.as_deref(), reason) {
                    (Some(v), Some(rs)) => Some(format!("[via={v}] {rs}")),
                    (Some(v), None) => Some(format!("[via={v}]")),
                    (None, Some(rs)) => Some(rs.to_string()),
                    (None, None) => None,
                };
                (
                    ch.input.clone(),
                    ch.version.clone(),
                    mode,
                    ch.new.clone(),
                    shared_of(&ch.input),
                    ch.keys.iter().cloned().collect(),
                    cell_reason,
                )
            })
            .collect();
        let res = self.store.tx(|s| {
            let mut cells: Vec<Vec<DV>> = Vec::with_capacity(rows.len());
            for (input, version, mode, new, shared, keys, cell_reason) in &rows {
                let coords = canon(&json!(keys));
                let seq = s.next_seq()?;
                let (c, scv, t, blank) = match new {
                    Val::Num(d) => (hi(d), sc(d), DV::Null, false),
                    Val::Blank => (DV::Null, DV::Null, DV::Null, true),
                    o => (DV::Null, DV::Null, DV::Text(o.to_string()), false),
                };
                let version = if *shared { "*".to_string() } else { version.clone() };
                cells.push(vec![
                    DV::BigInt(seq),
                    txt(input),
                    txt(&version),
                    txt(&coords),
                    txt(&ftern_store::sha256_hex(&coords)),
                    c,
                    scv,
                    t,
                    DV::Boolean(blank),
                    txt(&batch),
                    txt(mode),
                    txt(&actor),
                    DV::Timestamp(duckdb::types::TimeUnit::Microsecond, at),
                    match cell_reason {
                        Some(r) => txt(r),
                        None => DV::Null,
                    },
                    DV::Null,
                ]);
            }
            s.append("ftern", "input_cell", &cells)?;
            let h = s.batch_hash(&batch)?;
            s.audit(&actor, "write_input", &batch, &h)
        });
        if let Err(e) = res {
            self.reload()?;
            return Err(e);
        }
        Ok(outs)
    }

    pub fn hold(&mut self, version: &str, input: &str, cell: &BTreeMap<String, String>, held: bool) -> Result<usize> {
        self.writable()?;
        let n = self.engine_mut()?.hold(version, input, cell, held)?;
        let seq = self.store.next_seq()?;
        self.store.tx(|s| {
            s.exec(
                "INSERT INTO ftern.hold VALUES (?, ?, ?, ?, make_timestamp(?), ?)",
                &[
                    txt(version),
                    txt(input),
                    txt(&canon(&json!(cell))),
                    DV::Boolean(held),
                    DV::BigInt(now_us()),
                    DV::BigInt(seq),
                ],
            )?;
            s.audit(
                &self.actor,
                "hold",
                &format!("{version}/{input}"),
                &ftern_store::sha256_hex(&canon(&json!(cell))),
            )
        })?;
        Ok(n)
    }

    pub fn create_version(&mut self, name: &str, kind: &str, parent: Option<&str>) -> Result<()> {
        self.writable()?;
        self.engine_mut()?.create_version(name, kind, parent, None)?;
        let vi = self.engine()?.versions[name].clone();
        let seq = self.store.next_seq()?;
        let hash = self.model_hash.clone().unwrap_or_default();
        self.store.tx(|s| {
            s.exec(
                "INSERT INTO ftern.version VALUES (?, ?, ?, ?, ?, ?, false, NULL, NULL, ?, make_timestamp(?), ?)",
                &[
                    txt(name),
                    txt(kind),
                    opt(&vi.parent),
                    DV::Int(vi.horizon.0 as i32),
                    DV::Int(vi.horizon.1 as i32),
                    vi.actuals_through.map(|x| DV::Int(x as i32)).unwrap_or(DV::Null),
                    txt(&hash),
                    DV::BigInt(now_us()),
                    DV::BigInt(seq),
                ],
            )?;
            s.audit(&self.actor, "create_version", name, &hash)
        })
    }

    pub fn lock_version(&mut self, name: &str) -> Result<usize> {
        self.writable()?;
        let n = self.engine_mut()?.lock_version(name)?;
        let vi = self.engine()?.versions[name].clone();
        let seq = self.store.next_seq()?;
        let hash = self.model_hash.clone().unwrap_or_default();
        let at = now_us();
        self.store.tx(|s| {
            s.exec(
                "INSERT INTO ftern.version VALUES (?, ?, ?, ?, ?, ?, true, make_timestamp(?), ?, ?, make_timestamp(?), ?)",
                &[
                    txt(name),
                    txt(&vi.kind),
                    opt(&vi.parent),
                    DV::Int(vi.horizon.0 as i32),
                    DV::Int(vi.horizon.1 as i32),
                    vi.actuals_through.map(|x| DV::Int(x as i32)).unwrap_or(DV::Null),
                    DV::BigInt(at),
                    txt(&self.actor),
                    txt(&hash),
                    DV::BigInt(at),
                    DV::BigInt(seq),
                ],
            )?;
            s.audit(&self.actor, "lock_version", name, &hash)
        })?;
        Ok(n)
    }

    pub fn set_members(&mut self, dim: &str, members: Vec<Member>) -> Result<usize> {
        self.writable()?;
        self.engine_mut()?.set_members(dim, members.clone())?;
        let seq = self.store.next_seq()?;
        let at = now_us();
        let n = members.len();
        let e = self.engine.as_ref().expect("engine");
        let res = self.store.tx(|s| {
            for m in &members {
                let attrs: BTreeMap<String, J> = m
                    .attrs
                    .iter()
                    .map(|(k, v)| (k.clone(), if v.is_blank() { J::Null } else { J::String(e.display_val(v)) }))
                    .collect();
                s.exec(
                    "INSERT INTO ftern.member VALUES (?, ?, ?, ?, make_timestamp(?), ?)",
                    &[txt(dim), txt(&m.key), txt(&m.name), txt(&canon(&json!(attrs))), DV::BigInt(at), DV::BigInt(seq)],
                )?;
            }
            s.audit(&self.actor, "set_members", dim, &ftern_store::sha256_hex(&n.to_string()))
        });
        if let Err(err) = res {
            self.reload()?;
            return Err(err);
        }
        self.ledger_from_model()?;
        Ok(n)
    }

    pub fn set_relation_rows(&mut self, rel: &str, rows: Vec<BTreeMap<String, Val>>) -> Result<usize> {
        self.writable()?;
        self.engine_mut()?.set_relation_rows(rel, rows.clone())?;
        let seq = self.store.next_seq()?;
        let at = now_us();
        let e = self.engine.as_ref().expect("engine");
        self.store.tx(|s| {
            for (i, r) in rows.iter().enumerate() {
                let f: BTreeMap<String, J> = r.iter().map(|(k, v)| (k.clone(), J::String(e.display_val(v)))).collect();
                s.exec(
                    "INSERT INTO ftern.relation_row VALUES (?, ?, ?, make_timestamp(?), ?)",
                    &[txt(rel), DV::BigInt(i as i64), txt(&canon(&json!(f))), DV::BigInt(at), DV::BigInt(seq)],
                )?;
            }
            s.audit(&self.actor, "set_relation", rel, "")
        })?;
        Ok(rows.len())
    }

    pub fn add_rates(&mut self, rates: Vec<Rate>) -> Result<usize> {
        self.writable()?;
        let mut trial = self.rates.clone();
        for r in &rates {
            trial.add(r.clone())?;
        }
        self.store.tx(|s| self.persist_rates_in(s, &rates))?;
        self.rates = trial;
        if let Some(e) = self.engine.as_mut() {
            e.rates = self.rates.clone();
            e.invalidate();
        }
        Ok(rates.len())
    }

    /// Write `rates` and their audit event inside the caller's open transaction.
    fn persist_rates_in(&self, s: &Store, rates: &[Rate]) -> Result<()> {
        let at = now_us();
        for r in rates {
            let seq = s.next_seq()?;
            s.exec(
                "INSERT INTO ftern.fx_rate VALUES (?, ?, ?, ?, CAST(? AS DATE), CAST(? AS DATE), ?, ?, ?, make_timestamp(?), ?)",
                &[
                    txt(&r.id),
                    txt(&r.base),
                    txt(&r.quote),
                    txt(&r.rate_type),
                    txt(&r.valid_from.to_string()),
                    txt(&r.valid_to.to_string()),
                    hi(&r.price),
                    sc(&r.price),
                    txt(&r.source),
                    DV::BigInt(at),
                    DV::BigInt(seq),
                ],
            )?;
        }
        s.audit(&self.actor, "add_rates", &rates.len().to_string(), "")
    }

    pub fn add_ownership(&mut self, edges: Vec<OwnershipEdge>) -> Result<usize> {
        self.writable()?;
        let at = now_us();
        self.store.tx(|s| {
            for e in &edges {
                let seq = s.next_seq()?;
                s.exec(
                    "INSERT INTO ftern.ownership_edge VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, CAST(? AS DATE), CAST(? AS DATE), make_timestamp(?), ?)",
                    &[
                        txt(&format!("OE{seq}")),
                        txt(&e.parent),
                        txt(&e.child),
                        hi(&e.economic),
                        sc(&e.economic),
                        hi(&e.voting),
                        sc(&e.voting),
                        DV::Boolean(e.control),
                        opt(&e.method_override),
                        txt(&e.valid_from.to_string()),
                        txt(&e.valid_to.to_string()),
                        DV::BigInt(at),
                        DV::BigInt(seq),
                    ],
                )?;
            }
            s.audit(&self.actor, "add_ownership", &edges.len().to_string(), "")
        })?;
        self.edges.extend(edges.iter().cloned());
        Ok(edges.len())
    }

    pub fn add_account_map(&mut self, rows: Vec<AccountMapRow>) -> Result<usize> {
        self.writable()?;
        let at = now_us();
        self.store.tx(|s| {
            for r in &rows {
                let seq = s.next_seq()?;
                s.exec(
                    "INSERT INTO ftern.account_map VALUES (?, ?, ?, make_timestamp(?), ?)",
                    &[txt(&r.book), txt(&r.source), txt(&r.account), DV::BigInt(at), DV::BigInt(seq)],
                )?;
            }
            s.audit(&self.actor, "add_account_map", &rows.len().to_string(), "")
        })?;
        self.ledger.account_map.extend(rows.iter().cloned());
        Ok(rows.len())
    }

    pub fn set_period_status(&mut self, book: &str, period: &str, st: PeriodStatus) -> Result<()> {
        self.writable()?;
        self.ledger.set_status(book, period, st)?;
        let seq = self.ledger.seq as i64;
        let name = match st {
            PeriodStatus::Open => "open",
            PeriodStatus::SoftClosed => "soft_closed",
            PeriodStatus::HardClosed => "hard_closed",
        };
        self.store.tx(|s| {
            s.exec(
                "INSERT INTO ftern.period_status VALUES (?, ?, ?, ?, make_timestamp(?), ?)",
                &[txt(book), txt(period), txt(name), txt(&self.actor), DV::BigInt(now_us()), DV::BigInt(seq)],
            )?;
            s.audit(&self.actor, "period_status", &format!("{book}/{period}/{name}"), "")
        })
    }

    fn persist_entries(&self, entries: &[Entry]) -> Result<()> {
        self.store.tx(|s| self.persist_entries_in(s, entries))
    }

    /// Write `entries` and their audit event inside the caller's open transaction.
    fn persist_entries_in(&self, s: &Store, entries: &[Entry]) -> Result<()> {
        let at = now_us();
        let ids: Vec<String> = entries.iter().map(|e| e.id.clone()).collect();
        {
            let mut line_rows: Vec<Vec<DV>> = vec![];
            let mut dim_rows: Vec<Vec<DV>> = vec![];
            for e in entries {
                let seq = s.next_seq()?;
                let (cc, cs) = match &e.confidence {
                    Some(c) => (hi(c), sc(c)),
                    None => (DV::Null, DV::Null),
                };
                s.exec(
                    "INSERT INTO ftern.journal_entry VALUES (?, ?, ?, ?, ?, CAST(? AS DATE), make_timestamp(?), ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    &[
                        txt(&e.id),
                        txt(&e.book),
                        txt(&e.entity),
                        txt(&e.period),
                        txt(e.entry_type.as_str()),
                        txt(&e.date.to_string()),
                        DV::BigInt(at),
                        txt(&e.posted_by),
                        DV::BigInt(e.posted_seq as i64),
                        opt(&e.reverses),
                        txt(&e.description),
                        txt(&e.txn_ccy),
                        DV::Boolean(e.late),
                        opt(&e.version),
                        opt(&e.source_document),
                        cc,
                        cs,
                        DV::BigInt(seq),
                    ],
                )?;
                for (i, l) in e.lines.iter().enumerate() {
                    let f = |x: &Option<Dec>| match x {
                        Some(d) => (hi(d), sc(d)),
                        None => (DV::Null, DV::Null),
                    };
                    let (fdc, fds) = f(&l.fdebit);
                    let (fcc, fcs) = f(&l.fcredit);
                    line_rows.push(vec![
                        txt(&e.id),
                        DV::Int(i as i32 + 1),
                        txt(&l.account),
                        hi(&l.debit),
                        sc(&l.debit),
                        txt(&e.txn_ccy),
                        hi(&l.credit),
                        sc(&l.credit),
                        txt(&e.txn_ccy),
                        fdc,
                        fds,
                        fcc,
                        fcs,
                        opt(&l.rate_id),
                        opt(&l.counterparty),
                        opt(&l.memo),
                    ]);
                    for (d, m) in &l.dims {
                        dim_rows.push(vec![txt(&e.id), DV::Int(i as i32 + 1), txt(d), txt(m)]);
                    }
                }
            }
            s.append("ftern", "journal_line", &line_rows)?;
            s.append("ftern", "journal_line_dim", &dim_rows)?;
            let target = ids.join(",");
            let h = s.entries_hash(&target)?;
            s.audit(&self.actor, "post_journal", &target, &h)
        }
    }

    /// Post `w.entries`, add `w.rates`, record `w.run` and run `after`, all in one store
    /// transaction: either everything is committed together, or nothing is. `after`
    /// receives the posted entry ids in input order. Returns the entry ids and the run id.
    /// Host only (used by connector syncs).
    pub fn post_atomic(&mut self, w: AtomicWrite<'_>, after: impl FnOnce(&Store, &[String]) -> Result<()>) -> Result<(Vec<String>, Option<String>)> {
        self.writable()?;
        let mut trial_rates = self.rates.clone();
        for r in &w.rates {
            trial_rates.add(r.clone())?;
        }
        let before = self.ledger.entries.len();
        let seq_before = self.ledger.seq;
        let ids = if w.entries.is_empty() {
            vec![]
        } else {
            self.ledger.post_journals(w.entries, &self.actor.clone())?
        };
        let posted: Vec<Entry> = self.ledger.entries[before..].to_vec();
        let res = self.store.tx(|s| {
            if !posted.is_empty() {
                self.persist_entries_in(s, &posted)?;
            }
            if !w.rates.is_empty() {
                self.persist_rates_in(s, &w.rates)?;
            }
            let run_id = match w.run {
                Some((op, args, r)) => Some(self.persist_run_in(s, op, args, r)?),
                None => None,
            };
            after(s, &ids)?;
            Ok(run_id)
        });
        let run_id = match res {
            Ok(r) => r,
            Err(e) => {
                self.ledger.entries.truncate(before);
                self.ledger.seq = seq_before;
                return Err(e);
            }
        };
        if !w.rates.is_empty() {
            self.rates = trial_rates;
            if let Some(e) = self.engine.as_mut() {
                e.rates = self.rates.clone();
                e.invalidate();
            }
        }
        if !posted.is_empty() {
            self.refresh_ledger_inputs()?;
        }
        Ok((ids, run_id))
    }

    /// post_journal / post_journals (spec 08 §2): validate all, commit all or none.
    pub fn post(&mut self, entries: Vec<Entry>) -> Result<Vec<String>> {
        self.writable()?;
        let before = self.ledger.entries.len();
        let seq_before = self.ledger.seq;
        let ids = self.ledger.post_journals(entries, &self.actor.clone())?;
        let posted: Vec<Entry> = self.ledger.entries[before..].to_vec();
        if let Err(e) = self.persist_entries(&posted) {
            self.ledger.entries.truncate(before);
            self.ledger.seq = seq_before;
            return Err(e);
        }
        self.refresh_ledger_inputs()?;
        Ok(ids)
    }

    /// Replace the plan entries of a version with a new generation (spec 10 §4).
    pub fn store_plan_entries(&mut self, version: &str, entries: Vec<Entry>) -> Result<usize> {
        self.writable()?;
        let generation = self.store.next_seq()? as u64;
        let mut stamped = vec![];
        for mut e in entries {
            self.ledger.seq += 1;
            e.posted_seq = self.ledger.seq;
            e.posted_by = self.actor.clone();
            e.id = format!("PE{:08}", self.ledger.seq);
            e.description = format!("plan postings {version} gen {generation}");
            stamped.push(e);
        }
        self.persist_entries(&stamped)?;
        self.ledger.entries.retain(|e| e.version.as_deref() != Some(version));
        let n = stamped.len();
        self.ledger.entries.extend(stamped);
        Ok(n)
    }

    pub fn recalc(&self, versions: &[String]) -> Result<ftern_engine::RecalcReport> {
        self.engine()?.recalc(versions)
    }

    pub fn verify(&self) -> Result<usize> {
        self.store.verify()
    }
}

/// Helper for tests and callers: an entry from JSON (`{book, entity, period, type, date,
/// currency, lines: [{account, debit|credit, ...}]}`).
pub fn entry_from_json(v: &J) -> Result<Entry> {
    use crate::json::*;
    let ty = EntryType::parse(so(v, "type").unwrap_or("origin")).ok_or_else(|| Error::new(Code::Type, "unknown entry type"))?;
    let period = s(v, "period")?;
    let date = match so(v, "date") {
        Some(x) => Date::parse(x)?,
        None => Date::parse(&format!("{period}-01")).unwrap_or(Date(0)),
    };
    let mut lines = vec![];
    for l in v
        .get("lines")
        .and_then(|x| x.as_array())
        .ok_or_else(|| Error::new(Code::Type, "entry needs lines"))?
    {
        let account = s(l, "account")?;
        let mut line = Line::dr(account, Dec::ZERO);
        line.debit = d_opt(l, "debit")?.unwrap_or(Dec::ZERO);
        line.credit = d_opt(l, "credit")?.unwrap_or(Dec::ZERO);
        line.fdebit = d_opt(l, "functional_debit")?;
        line.fcredit = d_opt(l, "functional_credit")?;
        line.rate_id = so(l, "rate_id").map(String::from);
        line.counterparty = so(l, "counterparty").map(String::from);
        line.memo = so(l, "memo").map(String::from);
        line.dims = map_ss_exact(l, "dims")?;
        lines.push(line);
    }
    let mut e = Entry::new(s(v, "book")?, s(v, "entity")?, period, ty, date, s(v, "currency")?, lines);
    e.description = so(v, "description").unwrap_or("").to_string();
    e.reverses = so(v, "reverses").map(String::from);
    e.source_document = so(v, "source_document").map(String::from);
    e.confidence = d_opt(v, "confidence")?;
    Ok(e)
}
