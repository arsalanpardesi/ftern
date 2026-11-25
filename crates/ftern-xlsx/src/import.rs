//! Import a sheet into a workspace through a TOML mapping (spec 14 §8).
//!
//! ```toml
//! kind = "input"          # input | trial_balance | journals | members | rates
//! sheet = "Plan"          # default: the first sheet
//! header_row = 1          # 1-based row holding the column headers
//! match = "key_or_name"   # how dimension cells match members: key | name | key_or_name
//! scale = "1000"          # optional multiplier ("in thousands" sheets); exact
//!
//! # kind = "input", layout = "table": one row per cell
//! input = "Seats"
//! version = "Budget"
//! layout = "table"
//! value = "Seats"                     # the value column's header
//! [dims]                              # dimension = column header
//! Product = "Product"
//! Time = "Month"
//!
//! # kind = "input", layout = "grid": members down, periods (or another dimension) across
//! layout = "grid"
//! rows = ["Product"]                  # dimension columns at the left, headed by the dim name
//! columns = "Time"                    # header cells name members: period key, label or date
//!
//! # kind = "trial_balance":  book; [columns] period, account, balance
//! # kind = "journals":       book, entity, currency; [columns] entry, period, account,
//! #                          debit, credit, (memo, date)
//! # kind = "members":        dim; [columns] key, (name); [attributes] attr = "Header"
//! # kind = "rates":          [columns] base, quote, type, valid_from, valid_to, price
//! ```
//!
//! A workbook written by `export::input_template` carries its own mapping in a hidden
//! `_ftern_template` sheet and imports with no TOML at all.

use crate::{Grid, read_grid, sheet_names};
use ftern::Workspace;
use ftern_agent::Agent;
use ftern_engine::{SpreadBy, WriteMode, WriteReq};
use ftern_types::{Code, Dec, Error, Result};
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::path::Path;

/// Column letters for an index: 0 → A, 26 → AA.
pub fn col_name(mut c: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (c % 26) as u8) as char);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    s
}

fn at(r: usize, c: usize) -> String {
    format!("{}{}", col_name(c), r + 1)
}

#[derive(Clone, Debug, Default)]
pub struct Mapping {
    pub kind: String,
    pub sheet: Option<String>,
    pub header_row: usize,
    pub matching: String,
    pub scale: Option<Dec>,
    pub input: Option<String>,
    pub version: Option<String>,
    pub layout: String,
    pub value: Option<String>,
    pub dims: BTreeMap<String, String>,
    pub rows: Vec<String>,
    pub columns_dim: Option<String>,
    pub columns: BTreeMap<String, String>,
    pub attributes: BTreeMap<String, String>,
    pub book: Option<String>,
    pub entity: Option<String>,
    pub currency: Option<String>,
    pub dim: Option<String>,
    pub reason: Option<String>,
}

fn tstr(t: &toml::Table, k: &str) -> Option<String> {
    t.get(k).and_then(|v| v.as_str()).map(String::from)
}

fn tmap(t: &toml::Table, k: &str) -> Result<BTreeMap<String, String>> {
    match t.get(k) {
        None => Ok(BTreeMap::new()),
        Some(toml::Value::Table(m)) => m
            .iter()
            .map(|(a, b)| {
                b.as_str()
                    .map(|s| (a.clone(), s.to_string()))
                    .ok_or_else(|| Error::new(Code::Type, format!("[{k}] {a} must be a column header string")))
            })
            .collect(),
        Some(_) => Err(Error::new(Code::Type, format!("`{k}` must be a table"))),
    }
}

impl Mapping {
    pub fn parse(text: &str) -> Result<Mapping> {
        let t: toml::Table = text.parse().map_err(|e| Error::new(Code::Parse, format!("mapping: {e}")))?;
        let kind = tstr(&t, "kind").ok_or_else(|| Error::new(Code::Type, "the mapping needs `kind`"))?;
        if !matches!(kind.as_str(), "input" | "trial_balance" | "journals" | "members" | "rates") {
            return Err(Error::new(
                Code::Type,
                format!("unknown kind {kind}; use input, trial_balance, journals, members or rates"),
            ));
        }
        let header_row = match t.get("header_row") {
            None => 1,
            Some(v) => v
                .as_integer()
                .filter(|n| *n >= 1)
                .ok_or_else(|| Error::new(Code::Type, "header_row is a row number from 1"))? as usize,
        };
        let scale = match t.get("scale") {
            None => None,
            Some(toml::Value::String(s)) => Some(Dec::parse(s)?),
            Some(toml::Value::Integer(i)) => Some(Dec::from_i64(*i)),
            Some(_) => return Err(Error::new(Code::Type, "scale is an integer or a decimal string, e.g. \"1000\"")),
        };
        let rows = match t.get("rows") {
            None => vec![],
            Some(toml::Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
            Some(toml::Value::String(s)) => vec![s.clone()],
            Some(_) => return Err(Error::new(Code::Type, "rows is a list of dimension names")),
        };
        Ok(Mapping {
            kind,
            sheet: tstr(&t, "sheet"),
            header_row,
            matching: tstr(&t, "match").unwrap_or_else(|| "key_or_name".into()),
            scale,
            input: tstr(&t, "input"),
            version: tstr(&t, "version"),
            layout: tstr(&t, "layout").unwrap_or_else(|| "table".into()),
            value: tstr(&t, "value"),
            dims: tmap(&t, "dims")?,
            rows,
            columns_dim: match t.get("columns") {
                Some(toml::Value::String(s)) => Some(s.clone()),
                _ => None,
            },
            columns: match t.get("columns") {
                Some(toml::Value::Table(_)) => tmap(&t, "columns")?,
                _ => BTreeMap::new(),
            },
            attributes: tmap(&t, "attributes")?,
            book: tstr(&t, "book"),
            entity: tstr(&t, "entity"),
            currency: tstr(&t, "currency"),
            dim: tstr(&t, "dim"),
            reason: tstr(&t, "reason"),
        })
    }

    fn need<'a>(&self, v: &'a Option<String>, what: &str) -> Result<&'a str> {
        v.as_deref()
            .ok_or_else(|| Error::new(Code::Type, format!("a {} mapping needs `{what}`", self.kind)))
    }
}

/// A sheet with its header row resolved.
struct Table<'g> {
    g: &'g Grid,
    header: usize,
    cols: BTreeMap<String, usize>,
}

impl<'g> Table<'g> {
    fn new(g: &'g Grid, header_row: usize) -> Result<Table<'g>> {
        let header = header_row - 1;
        let row = g
            .rows
            .get(header)
            .ok_or_else(|| Error::new(Code::Domain, format!("the sheet has no row {header_row}")))?;
        let mut cols = BTreeMap::new();
        for (i, c) in row.iter().enumerate() {
            if let Some(h) = c {
                cols.entry(h.clone()).or_insert(i);
            }
        }
        Ok(Table { g, header, cols })
    }
    fn col(&self, h: &str) -> Result<usize> {
        self.cols
            .get(h)
            .copied()
            .ok_or_else(|| Error::new(Code::Name, format!("no column headed {h:?} in row {}", self.header + 1)))
    }
    fn data_rows(&self) -> impl Iterator<Item = usize> + '_ {
        (self.header + 1..self.g.rows.len()).filter(|r| self.g.rows[*r].iter().any(|c| c.is_some()))
    }
    fn get(&self, r: usize, c: usize) -> Option<&str> {
        self.g.cell(r, c)
    }
}

/// Resolve a cell's text to a member key of `dim`: by key, by name, or (time) by label or a
/// date inside the period.
fn resolve(ws: &Workspace, dim: &str, text: &str, matching: &str) -> Result<Option<String>> {
    let e = ws.engine()?;
    let d = e.data.dim(dim).ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {dim}")))?;
    if d.is_time {
        let cal = e.model.calendar();
        if let Some(p) = cal.periods.iter().find(|p| p.key == text || p.label == text) {
            return Ok(Some(p.key.clone()));
        }
        if let Ok(day) = ftern_types::Date::parse(text)
            && let Some(i) = cal.period_of(day)
        {
            return Ok(Some(cal.periods[i].key.clone()));
        }
        return Ok(None);
    }
    if matching != "name" && d.members.iter().any(|m| m.key == text) {
        return Ok(Some(text.to_string()));
    }
    if matching != "key" {
        let hits: Vec<&String> = d.members.iter().filter(|m| m.name == text).map(|m| &m.key).collect();
        match hits.len() {
            0 => {}
            1 => return Ok(Some(hits[0].clone())),
            _ => {
                return Err(Error::new(
                    Code::Name,
                    format!("{dim}: the name {text:?} matches several members; match by key"),
                ));
            }
        }
    }
    Ok(None)
}

fn number(text: &str, scale: &Option<Dec>) -> Option<Dec> {
    // Thousands separators and a trailing currency or unit are tolerated: "1,234.50 USD".
    let t: String = text.split_whitespace().next().unwrap_or("").chars().filter(|c| *c != ',').collect();
    // Accounting negatives: (1,234) means -1234.
    let (neg, t) = match t.strip_prefix('(').and_then(|x| x.strip_suffix(')')) {
        Some(x) => (true, x.to_string()),
        None => (false, t),
    };
    let d = Dec::parse(&t).ok()?;
    let d = if neg { d.neg() } else { d };
    match scale {
        Some(s) => d.mul(s).ok(),
        None => Some(d),
    }
}

fn agent_result(r: J) -> Result<J> {
    if r.get("ok") == Some(&J::Bool(true)) {
        return Ok(r);
    }
    let code = r
        .pointer("/error/code")
        .and_then(|c| c.as_str())
        .and_then(Code::parse)
        .unwrap_or(Code::Internal);
    let mut e = Error::new(
        code,
        r.pointer("/error/message").and_then(|m| m.as_str()).unwrap_or("import failed").to_string(),
    );
    e.cells = r
        .pointer("/error/cells")
        .and_then(|c| c.as_array())
        .map(|c| c.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    Err(e)
}

/// Import a file with a mapping. Returns a report (`rows`, `written`, `blank_cells`, …).
pub fn import(agent: &mut Agent, path: &Path, m: &Mapping) -> Result<J> {
    let g = read_grid(path, m.sheet.as_deref())?;
    import_grid(agent, &g, m)
}

/// Import a workbook written by `export::input_template`: it carries its own mapping.
pub fn import_template(agent: &mut Agent, path: &Path) -> Result<J> {
    if !sheet_names(path)?.iter().any(|s| s == crate::export::TEMPLATE_KEY_SHEET) {
        return Err(Error::new(
            Code::Type,
            format!("{} is not an ftern template; give a --spec mapping", path.display()),
        ));
    }
    let key = read_grid(path, Some(crate::export::TEMPLATE_KEY_SHEET))?;
    let kv: BTreeMap<&str, &str> = key.rows.iter().filter_map(|r| Some((r.first()?.as_deref()?, r.get(1)?.as_deref()?))).collect();
    let get = |k: &str| {
        kv.get(k)
            .map(|s| s.to_string())
            .ok_or_else(|| Error::new(Code::Type, format!("the template key block has no {k}")))
    };
    let m = Mapping {
        kind: "input".into(),
        sheet: Some(get("sheet")?),
        header_row: get("header_row")?
            .parse()
            .map_err(|_| Error::new(Code::Type, "bad header_row in the template"))?,
        matching: "key".into(),
        input: Some(get("input")?),
        version: Some(get("version")?),
        layout: get("layout")?,
        value: kv.get("value").map(|s| s.to_string()),
        rows: kv
            .get("rows")
            .map(|r| r.split(',').filter(|s| !s.is_empty()).map(String::from).collect())
            .unwrap_or_default(),
        dims: kv
            .get("rows")
            .map(|r| r.split(',').filter(|s| !s.is_empty()).map(|d| (d.to_string(), d.to_string())).collect())
            .unwrap_or_default(),
        columns_dim: kv.get("columns").map(|s| s.to_string()),
        reason: Some("template import".into()),
        ..Default::default()
    };
    let mine = agent.ws.model_hash.clone();
    if let (Some(h), Some(mine)) = (kv.get("model_hash"), mine)
        && *h != mine
    {
        // The template still imports by member keys; the report says the model has moved on.
        let mut r = import(agent, path, &m)?;
        r["warning"] = json!(format!("the template was written for model {h}; the workspace model is now {mine}"));
        return Ok(r);
    }
    import(agent, path, &m)
}

pub fn import_grid(agent: &mut Agent, g: &Grid, m: &Mapping) -> Result<J> {
    let t = Table::new(g, m.header_row)?;
    match m.kind.as_str() {
        "input" => import_input(&mut agent.ws, &t, m),
        "trial_balance" => {
            let (p, a, b) = (
                t.col(m.columns.get("period").map(String::as_str).unwrap_or("period"))?,
                t.col(m.columns.get("account").map(String::as_str).unwrap_or("account"))?,
                t.col(m.columns.get("balance").map(String::as_str).unwrap_or("balance"))?,
            );
            let mut rows = vec![];
            for r in t.data_rows() {
                let period = resolve(&agent.ws, &agent.ws.engine()?.model.time_dim.clone(), t.get(r, p).unwrap_or(""), "key")?
                    .ok_or_else(|| Error::new(Code::Domain, format!("{}: {:?} is not a period", at(r, p), t.get(r, p).unwrap_or(""))))?;
                let bal = number(t.get(r, b).unwrap_or(""), &m.scale).ok_or_else(|| Error::new(Code::Type, format!("{}: not a number", at(r, b))))?;
                rows.push(json!({"period": period, "account": t.get(r, a).unwrap_or(""), "balance": bal.to_string()}));
            }
            let n = rows.len();
            agent_result(agent.call("data", &json!({"kind": "trial_balance", "book": m.need(&m.book, "book")?, "rows": rows})))?;
            Ok(json!({"kind": "trial_balance", "rows": n}))
        }
        "journals" => {
            let col = |k: &str| t.col(m.columns.get(k).map(String::as_str).unwrap_or(k));
            let (ce, cp, ca) = (col("entry")?, col("period")?, col("account")?);
            let (cd, cc) = (col("debit")?, col("credit")?);
            let cm = col("memo").ok();
            let cdate = col("date").ok();
            let mut order: Vec<String> = vec![];
            let mut entries: BTreeMap<String, J> = BTreeMap::new();
            let time_dim = agent.ws.engine()?.model.time_dim.clone();
            for r in t.data_rows() {
                let id = t
                    .get(r, ce)
                    .ok_or_else(|| Error::new(Code::Type, format!("{}: an entry id is required", at(r, ce))))?
                    .to_string();
                let period = resolve(&agent.ws, &time_dim, t.get(r, cp).unwrap_or(""), "key")?
                    .ok_or_else(|| Error::new(Code::Domain, format!("{}: not a period", at(r, cp))))?;
                let mut line = json!({"account": t.get(r, ca).unwrap_or("")});
                for (k, c) in [("debit", cd), ("credit", cc)] {
                    if let Some(x) = t.get(r, c) {
                        line[k] = json!(
                            number(x, &m.scale)
                                .ok_or_else(|| Error::new(Code::Type, format!("{}: not a number", at(r, c))))?
                                .to_string()
                        );
                    }
                }
                if let Some(c) = cm
                    && let Some(x) = t.get(r, c)
                {
                    line["memo"] = json!(x);
                }
                let e = entries.entry(id.clone()).or_insert_with(|| {
                    order.push(id.clone());
                    json!({"book": m.book, "entity": m.entity, "currency": m.currency, "period": period, "lines": []})
                });
                if let Some(c) = cdate
                    && let Some(x) = t.get(r, c)
                {
                    e["date"] = json!(x);
                }
                e["lines"].as_array_mut().expect("lines").push(line);
            }
            m.need(&m.book, "book")?;
            m.need(&m.entity, "entity")?;
            m.need(&m.currency, "currency")?;
            let list: Vec<J> = order.iter().map(|k| entries[k].clone()).collect();
            let n = list.len();
            agent_result(agent.call("post", &json!({"entries": list})))?;
            Ok(json!({"kind": "journals", "entries": n}))
        }
        "members" => {
            let ck = t.col(m.columns.get("key").map(String::as_str).unwrap_or("key"))?;
            let cn = m.columns.get("name").map(|h| t.col(h)).transpose()?;
            let attrs: Vec<(String, usize)> = m.attributes.iter().map(|(a, h)| t.col(h).map(|c| (a.clone(), c))).collect::<Result<_>>()?;
            let mut ms = vec![];
            for r in t.data_rows() {
                let key = t
                    .get(r, ck)
                    .ok_or_else(|| Error::new(Code::Type, format!("{}: a member key is required", at(r, ck))))?;
                let mut a = serde_json::Map::new();
                for (n, c) in &attrs {
                    if let Some(x) = t.get(r, *c) {
                        a.insert(n.clone(), json!(x));
                    }
                }
                ms.push(json!({"key": key, "name": cn.and_then(|c| t.get(r, c)).unwrap_or(key), "attrs": a}));
            }
            let n = ms.len();
            agent_result(agent.call("data", &json!({"kind": "members", "dim": m.need(&m.dim, "dim")?, "members": ms})))?;
            Ok(json!({"kind": "members", "members": n}))
        }
        "rates" => {
            let mut rates = vec![];
            let keys = ["base", "quote", "type", "valid_from", "valid_to", "price"];
            let cols: Vec<usize> = keys
                .iter()
                .map(|k| t.col(m.columns.get(*k).map(String::as_str).unwrap_or(k)))
                .collect::<Result<_>>()?;
            for r in t.data_rows() {
                let mut o = serde_json::Map::new();
                for (k, c) in keys.iter().zip(&cols) {
                    o.insert(k.to_string(), json!(t.get(r, *c).unwrap_or("")));
                }
                rates.push(J::Object(o));
            }
            let n = rates.len();
            agent_result(agent.call("data", &json!({"kind": "rates", "rates": rates})))?;
            Ok(json!({"kind": "rates", "rates": n}))
        }
        _ => unreachable!("checked in Mapping::parse"),
    }
}

fn import_input(ws: &mut Workspace, t: &Table, m: &Mapping) -> Result<J> {
    let input = m.need(&m.input, "input")?.to_string();
    let version = m.need(&m.version, "version")?.to_string();
    let e = ws.engine()?;
    let node = e
        .model
        .nodes
        .get(&input)
        .ok_or_else(|| Error::new(Code::Name, format!("unknown input {input}")))?;
    if !node.is_input() {
        return Err(Error::new(Code::Type, format!("{input} is a measure, not an input")));
    }
    if let (
        Some(want),
        ftern_lang::VT::Num {
            ccy: Some(ftern_lang::Ccy::Static(have)),
            ..
        },
    ) = (&m.currency, &node.ty.vt)
        && want != have
    {
        return Err(Error::new(Code::Currency, format!("the mapping says {want} but {input} is {have}")));
    }
    let dims: Vec<String> = e.shape_dims(&input).iter().map(|(d, _)| e.data.dims[*d as usize].name.clone()).collect();
    // (cell keys, value, address) for every non-blank cell.
    let mut cells: Vec<(BTreeMap<String, String>, Dec, String)> = vec![];
    let mut unmatched: Vec<String> = vec![];
    let mut blank = 0usize;
    let lookup = |dim: &str, text: &str, addr: String, unmatched: &mut Vec<String>| -> Result<Option<String>> {
        match resolve(ws, dim, text, &m.matching)? {
            Some(k) => Ok(Some(k)),
            None => {
                unmatched.push(format!("{addr}: {dim} {text:?}"));
                Ok(None)
            }
        }
    };
    match m.layout.as_str() {
        "table" => {
            for d in &dims {
                if !m.dims.contains_key(d) {
                    return Err(Error::new(
                        Code::Shape,
                        format!("{input} is over {}; map a column for {d} under [dims]", dims.join(", ")),
                    ));
                }
            }
            for d in m.dims.keys() {
                if !dims.contains(d) {
                    return Err(Error::new(Code::Shape, format!("{input} has no dimension {d}")));
                }
            }
            let vc = t.col(m.need(&m.value, "value")?)?;
            let dcols: Vec<(String, usize)> = m.dims.iter().map(|(d, h)| t.col(h).map(|c| (d.clone(), c))).collect::<Result<_>>()?;
            for r in t.data_rows() {
                let Some(v) = t.get(r, vc) else {
                    blank += 1;
                    continue;
                };
                let val = number(v, &m.scale).ok_or_else(|| Error::new(Code::Type, format!("{}: {v:?} is not a number", at(r, vc))))?;
                let mut keys = BTreeMap::new();
                let mut ok = true;
                for (d, c) in &dcols {
                    match lookup(d, t.get(r, *c).unwrap_or(""), at(r, *c), &mut unmatched)? {
                        Some(k) => {
                            keys.insert(d.clone(), k);
                        }
                        None => ok = false,
                    }
                }
                if ok {
                    cells.push((keys, val, at(r, vc)));
                }
            }
        }
        "grid" => {
            let across = m
                .columns_dim
                .clone()
                .ok_or_else(|| Error::new(Code::Type, "a grid mapping needs `columns = \"<dimension>\"`"))?;
            let mut all: Vec<String> = m.rows.clone();
            all.push(across.clone());
            let mut sorted = all.clone();
            sorted.sort();
            let mut want = dims.clone();
            want.sort();
            if sorted != want {
                return Err(Error::new(
                    Code::Shape,
                    format!("{input} is over {}; the grid names {}", dims.join(", "), all.join(", ")),
                ));
            }
            let rcols: Vec<(String, usize)> = m.rows.iter().map(|d| t.col(d).map(|c| (d.clone(), c))).collect::<Result<_>>()?;
            let first_value_col = rcols.iter().map(|x| x.1).max().map(|c| c + 1).unwrap_or(0);
            // Header cells to the right of the row dimensions name members of `across`.
            let mut across_cols: Vec<(usize, String)> = vec![];
            let header = &t.g.rows[t.header];
            for (c, h) in header.iter().enumerate().skip(first_value_col) {
                let Some(h) = h else { continue };
                if let Some(k) = lookup(&across, h, at(t.header, c), &mut unmatched)? {
                    across_cols.push((c, k));
                }
            }
            for r in t.data_rows() {
                let mut base = BTreeMap::new();
                let mut ok = true;
                for (d, c) in &rcols {
                    match lookup(d, t.get(r, *c).unwrap_or(""), at(r, *c), &mut unmatched)? {
                        Some(k) => {
                            base.insert(d.clone(), k);
                        }
                        None => ok = false,
                    }
                }
                for (c, k) in &across_cols {
                    let Some(v) = t.get(r, *c) else {
                        blank += 1;
                        continue;
                    };
                    let val = number(v, &m.scale).ok_or_else(|| Error::new(Code::Type, format!("{}: {v:?} is not a number", at(r, *c))))?;
                    if ok {
                        let mut keys = base.clone();
                        keys.insert(across.clone(), k.clone());
                        cells.push((keys, val, at(r, *c)));
                    }
                }
            }
        }
        l => return Err(Error::new(Code::Type, format!("unknown layout {l}; use table or grid"))),
    }
    if !unmatched.is_empty() {
        let n = unmatched.len();
        return Err(Error::new(
            Code::Domain,
            format!("{n} cell(s) name members that are not in the model; nothing was imported"),
        )
        .cells(unmatched.into_iter().take(200).collect::<Vec<String>>()));
    }
    let mut seen = BTreeMap::new();
    for (k, _, a) in &cells {
        if let Some(prev) = seen.insert(k.clone(), a.clone()) {
            return Err(Error::new(Code::Grain, format!("{a} and {prev} write the same cell; nothing was imported")));
        }
    }
    let reqs: Vec<WriteReq> = cells
        .iter()
        .map(|(k, v, _)| WriteReq {
            version: version.clone(),
            target: input.clone(),
            cell: k.clone(),
            value: Some(*v),
            mode: WriteMode::Set,
            by: SpreadBy::Even,
            via: None,
            dry_run: false,
            preview: vec![],
        })
        .collect();
    let outs = ws.write_many(&reqs, Some(m.reason.as_deref().unwrap_or("xlsx import")))?;
    let changed: usize = outs.iter().map(|o| o.changes.len()).sum();
    Ok(json!({"kind": "input", "input": input, "version": version, "cells": cells.len(), "changed": changed, "blank_cells": blank}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_names_and_numbers() {
        assert_eq!(col_name(0), "A");
        assert_eq!(col_name(25), "Z");
        assert_eq!(col_name(26), "AA");
        assert_eq!(col_name(701), "ZZ");
        assert_eq!(col_name(702), "AAA");
        assert_eq!(number("1,234.50 USD", &None).unwrap().to_string(), "1234.50");
        assert_eq!(number("(1,000)", &None).unwrap().to_string(), "-1000");
        assert_eq!(number("12.5", &Some(Dec::from_i64(1000))).unwrap().to_string(), "12500.0");
        assert!(number("abc", &None).is_none());
    }

    #[test]
    fn mapping_parses_and_refuses_unknown_kinds() {
        let m = Mapping::parse(
            "kind = \"input\"\ninput = \"Seats\"\nversion = \"Budget\"\nlayout = \"grid\"\nrows = [\"Product\"]\ncolumns = \"Time\"\nscale = \"1000\"\n",
        )
        .unwrap();
        assert_eq!(m.columns_dim.as_deref(), Some("Time"));
        assert_eq!(m.scale.unwrap().to_string(), "1000");
        assert!(Mapping::parse("kind = \"shell\"").is_err());
        assert!(Mapping::parse("kind = \"input\"\nheader_row = 0").is_err());
    }
}
