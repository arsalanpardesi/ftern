//! Running compiled nodes (sql_pushdown_spec §6–§7, §9): the planner's cache, the dependency
//! walk (SQL nodes, materialized native nodes, input mirrors), loading rows back into the
//! native cache, and `shadow` comparison.

use super::compile::{self, Need};
use super::{Assign, CalcBackend, Cell, Col, CompiledSql, Param, Pushdown, SqlVal};
use crate::engine::Engine;
use crate::eval::{Coord, Eval};
use crate::value::Val;
use ftern_lang::check::NodeKind;
use ftern_types::{Code, Error, Result};
use std::collections::BTreeSet;

fn internal(msg: String) -> Error {
    Error::new(Code::Internal, msg)
}

/// The planner (§5): where (node, version) runs, computed once per engine state.
pub(crate) fn assign(e: &Engine, p: &Pushdown, node: &str, v: &str) -> Assign {
    let key = (node.to_string(), v.to_string());
    if let Some(a) = p.state.borrow().assign.get(&key) {
        return a.clone();
    }
    let a = plan(e, p, node, v);
    p.state.borrow_mut().assign.insert(key, a.clone());
    a
}

fn plan(e: &Engine, p: &Pushdown, node: &str, v: &str) -> Assign {
    let native = |reason: String, text: Option<String>| Assign { sql: None, reason, text };
    if p.mode == CalcBackend::Native {
        return native("calc_backend = native".into(), None);
    }
    if e.model.nodes.get(node).is_some_and(|n| n.is_input()) {
        let why = if compile::input_inline(e, node) {
            "read from the stored cells where it is used"
        } else {
            "a required input or one with a computed default"
        };
        return native(why.into(), None);
    }
    if in_cycle(e, node) {
        return native("temporal recursion through other nodes".into(), None);
    }
    let compiled = {
        let mut st = p.state.borrow_mut();
        compile::node(e, node, v, &p.hash12, &mut st.side)
    };
    let c = match compiled {
        Ok(c) => c,
        Err(reason) => return native(reason, None),
    };
    let text = Some(c.stmt.text().to_string());
    // Native operands are materialized for SQL (§6.1): each must fit the dense limit.
    for n in &c.needs {
        if let Need::Node(x, xv) = n
            && x != node
            && let Ok(total) = domain_total(e, x, xv)
            && total > e.settings.max_dense_cells
        {
            return native(format!("operand {x} is too large to materialize"), text);
        }
    }
    // Heuristic cost rule (§5.3): small nodes are faster natively. Shadow runs every
    // eligible node.
    if p.mode == CalcBackend::Auto && c.rows < p.min_rows {
        return native(format!("below pushdown_min_rows ({} rows < {})", c.rows, p.min_rows), text);
    }
    Assign {
        sql: Some(c),
        reason: "eligible".into(),
        text,
    }
}

/// Is the node on a dependency cycle through other nodes (a temporal component, 06 §4)?
/// Those evaluate one period at a time natively; only the single-node accumulator is
/// rewritten for SQL.
fn in_cycle(e: &Engine, node: &str) -> bool {
    let deps = |n: &str| -> Vec<String> {
        e.model
            .nodes
            .get(n)
            .map(|ni| ni.deps.iter().map(|d| d.node.clone()).collect())
            .unwrap_or_default()
    };
    let mut stack: Vec<String> = deps(node).into_iter().filter(|d| d != node).collect();
    let mut seen = std::collections::BTreeSet::new();
    while let Some(d) = stack.pop() {
        if d == node {
            return true;
        }
        if seen.insert(d.clone()) {
            stack.extend(deps(&d));
        }
    }
    false
}

fn domain_total(e: &Engine, n: &str, v: &str) -> Result<u64> {
    let vi = e.versions.get(v).ok_or_else(|| Error::new(Code::Name, format!("unknown version {v}")))?;
    let mut t: u64 = 1;
    for (d, l) in e.shape_dims(n) {
        let dd = &e.data.dims[d as usize];
        let k = match l {
            Some(l) => dd.levels.get(&l).map(|x| x.values.len()).unwrap_or(0),
            None if d == e.time_id => vi.horizon.1.saturating_sub(vi.horizon.0),
            None => dd.len(),
        };
        t = t.saturating_mul(k as u64);
    }
    Ok(t)
}

pub(crate) fn is_sql(e: &Engine, p: &Pushdown, node: &str, v: &str) -> bool {
    if p.mode == CalcBackend::Native {
        return false;
    }
    route(e, p, &(node.to_string(), v.to_string()))
}

/// Does (node, version) run on SQL? The evaluator asks on every cache miss, so the answer is
/// memoized and nothing is cloned.
pub(crate) fn route(e: &Engine, p: &Pushdown, key: &(String, String)) -> bool {
    if let Some(r) = p.state.borrow().route.get(key) {
        return *r;
    }
    let r = matches!(e.model.nodes.get(&key.0).map(|n| &n.kind), Some(NodeKind::Measure(_))) && assign(e, p, &key.0, &key.1).sql.is_some();
    p.state.borrow_mut().route.insert(key.clone(), r);
    r
}

fn ensure_side(p: &Pushdown) -> Result<()> {
    let ready = p.state.borrow().side_ready;
    if !ready {
        p.backend.exec(&compile::create_side(&p.hash12), &[])?;
        p.backend.exec(&compile::create_slice(&p.hash12), &[])?;
        p.state.borrow_mut().last_slice = None;
        let mut st = p.state.borrow_mut();
        st.side_ready = true;
        st.side.appended_maps.clear();
        st.side.appended_vals.clear();
    }
    // Append any constants compiled since the last statement.
    let (maps, vals) = {
        let st = p.state.borrow();
        let maps: Vec<Vec<Cell>> = st
            .side
            .maps
            .values()
            .filter(|(id, _)| !st.side.appended_maps.contains(id))
            .flat_map(|(id, rows)| {
                rows.iter()
                    .map(move |(a, b, x)| vec![Cell::Int(*id as i64), Cell::Int(*a), Cell::Int(*b), Cell::Int(*x)])
            })
            .collect();
        let vals: Vec<Vec<Cell>> = st
            .side
            .vals
            .values()
            .filter(|(id, _)| !st.side.appended_vals.contains(id))
            .flat_map(|(id, rows)| {
                rows.iter()
                    .map(move |(a, b, v)| vec![Cell::Int(*id as i64), Cell::Int(*a), Cell::Int(*b), val_cell(v)])
            })
            .collect();
        (maps, vals)
    };
    if !maps.is_empty() {
        p.backend.append(&compile::map_table(&p.hash12), &maps)?;
    }
    if !vals.is_empty() {
        p.backend.append(&compile::val_table(&p.hash12), &vals)?;
    }
    let mut st = p.state.borrow_mut();
    let ids: Vec<u32> = st.side.maps.values().map(|(id, _)| *id).collect();
    st.side.appended_maps.extend(ids);
    let ids: Vec<u32> = st.side.vals.values().map(|(id, _)| *id).collect();
    st.side.appended_vals.extend(ids);
    Ok(())
}

fn val_cell(v: &SqlVal) -> Cell {
    match v {
        SqlVal::Blank => Cell::Val(None, None),
        SqlVal::Err => Cell::Val(None, Some(255)),
        SqlVal::Num(d) => Cell::Val(Some(d.coef()), Some(d.scale())),
    }
}

fn native_cell(r: &Result<Val>) -> Cell {
    match r {
        Ok(Val::Num(d)) => Cell::Val(Some(d.coef()), Some(d.scale())),
        Ok(Val::Blank) => Cell::Val(None, None),
        // A value SQL cannot hold, or an error: the consumer errors there and the native
        // evaluator re-derives the exact envelope.
        _ => Cell::Val(None, Some(255)),
    }
}

fn create_once(p: &Pushdown, t: &super::TableName, create: CompiledSql) -> Result<()> {
    let key = t.sql();
    if p.state.borrow().created.contains(&key) {
        return Ok(());
    }
    p.backend.exec(&create, &[])?;
    p.state.borrow_mut().created.insert(key);
    Ok(())
}

/// Make sure the cache table of an SQL node holds its rows for version `v`.
pub(crate) fn ensure(ev: &mut Eval, p: &Pushdown, node: &str, v: &str) -> Result<()> {
    let key = (node.to_string(), v.to_string());
    let (done, partial) = {
        let st = p.state.borrow();
        (st.done.contains(&key), st.pending.contains_key(&key))
    };
    if done && !partial {
        return Ok(());
    }
    let a = assign(ev.e, p, node, v);
    let Some(c) = a.sql else {
        return Err(internal(format!("{node} is not assigned to SQL")));
    };
    if !ev.sql_stack.insert(key.clone()) {
        return Err(internal(format!("pushdown dependency cycle at {node} in {v}")));
    }
    let r = (|| -> Result<()> {
        for n in &c.needs {
            match n {
                Need::Node(x, xv) => {
                    if is_sql(ev.e, p, x, xv) {
                        ensure(ev, p, x, xv)?;
                    } else {
                        materialize(ev, p, x, xv)?;
                    }
                }
                Need::Mirror(x) => mirror(ev.e, p, x)?,
            }
        }
        ensure_side(p)?;
        p.backend.programs(&c.programs)?;
        create_once(p, &c.table, compile::create_node(&c.table, c.nkeys))?;
        let pv = [Param::Text(v.to_string())];
        let mut slice = if done { p.state.borrow_mut().pending.remove(&key) } else { None };
        // A slice covering half the domain or more is recomputed whole (heuristic).
        if let Some(sl) = &slice {
            let (inside, all) = slice_share(ev.e, node, v, sl)?;
            if inside.saturating_mul(2) >= all {
                slice = None;
            }
        }
        match slice {
            // Only the dirty rows (06 §6): an accumulator's scan spans every period.
            Some(mut sl) => {
                if let Some(t) = c.accum_time {
                    sl.0[t] = crate::slice::Sel::All;
                }
                write_slice(ev.e, p, node, v, &sl)?;
                p.state.borrow_mut().partial_runs += 1;
                let rows = p
                    .backend
                    .rows(&c.stmt_slice, &c.params, c.nkeys)
                    .map_err(|e| internal(format!("pushdown of {node} in {v} failed: {}", e.message)))?;
                // The first error in native order: the earlier one outside the slice still
                // stands; one inside was recomputed, so the new rows decide.
                let mut st = p.state.borrow_mut();
                let new_first = rows.iter().filter(|(_, x)| *x == SqlVal::Err).map(|(c, _)| c.clone()).min();
                match st.first_err.get(&key).cloned() {
                    Some(old) if old.as_ref().is_none_or(|c| !sl.contains(c)) => {
                        let first = match (old, new_first) {
                            (Some(a), Some(b)) => Some(a.min(b)),
                            (a, b) => a.or(b),
                        };
                        st.first_err.insert(key.clone(), first);
                    }
                    _ => {
                        st.first_err.remove(&key);
                    }
                }
            }
            None => {
                p.state.borrow_mut().first_err.remove(&key);
                p.backend.exec(&compile::delete_version(&c.table), &pv)?;
                p.backend
                    .exec(&c.stmt, &c.params)
                    .map_err(|e| internal(format!("pushdown of {node} in {v} failed: {}", e.message)))?;
            }
        }
        Ok(())
    })();
    ev.sql_stack.remove(&key);
    r?;
    {
        let mut st = p.state.borrow_mut();
        st.done.insert(key.clone());
        st.log.push(key);
    }
    if p.mode == CalcBackend::Shadow {
        shadow_check(ev, p, node, v, &c)?;
    }
    Ok(())
}

/// The dirty slice as intervals of member indices per key, through the appender.
fn write_slice(e: &Engine, p: &Pushdown, node: &str, v: &str, sl: &crate::slice::Slice) -> Result<()> {
    use crate::slice::Sel;
    let ranges = key_ranges(e, node, v)?;
    let (mut slot, mut k) = (vec![], vec![]);
    for (j, s) in sl.0.iter().enumerate() {
        let (lo, hi) = ranges[j];
        let mut push = |x: i64| {
            if x >= lo && x < hi {
                slot.push(j as i64);
                k.push(x);
            }
        };
        match s {
            Sel::All => (lo..hi).for_each(&mut push),
            Sel::From(t) => ((*t as i64).max(lo)..hi).for_each(&mut push),
            Sel::Set(xs) => xs.iter().for_each(|x| push(*x as i64)),
        }
    }
    let rows: Vec<(i64, i64, i64)> = slot.iter().zip(&k).map(|(a, b)| (*a, *b, 0)).collect();
    if p.state.borrow().last_slice.as_ref() == Some(&rows) {
        return Ok(());
    }
    p.backend.exec(&compile::clear_slice(&p.hash12), &[])?;
    if !slot.is_empty() {
        p.backend.append_cols(&compile::slice_table(&p.hash12), vec![Col::I64(slot), Col::I64(k)])?;
    }
    p.state.borrow_mut().last_slice = Some(rows);
    Ok(())
}

/// Cells of a node's domain inside a slice (dense count), against the whole domain.
fn slice_share(e: &Engine, node: &str, v: &str, sl: &crate::slice::Slice) -> Result<(u64, u64)> {
    let ranges = key_ranges(e, node, v)?;
    let (mut inside, mut all) = (1u64, 1u64);
    for ((lo, hi), s) in ranges.iter().zip(&sl.0) {
        let n = (hi - lo).max(0) as u64;
        all = all.saturating_mul(n);
        inside = inside.saturating_mul((*lo..*hi).filter(|x| s.contains(*x as u32)).count() as u64);
    }
    Ok((inside, all))
}

/// The index range of each key of a node's domain in a version.
fn key_ranges(e: &Engine, node: &str, v: &str) -> Result<Vec<(i64, i64)>> {
    let vi = e.versions.get(v).ok_or_else(|| Error::new(Code::Name, format!("unknown version {v}")))?;
    Ok(e.shape_dims(node)
        .iter()
        .map(|(d, l)| {
            let dd = &e.data.dims[*d as usize];
            match l {
                Some(l) => (0, dd.levels.get(l).map(|x| x.values.len()).unwrap_or(0) as i64),
                None if *d == e.time_id => (vi.horizon.0 as i64, vi.horizon.1 as i64),
                None => (0, dd.len() as i64),
            }
        })
        .collect())
}

/// Write a native node's values into its cache table for SQL consumers (§6.1).
fn materialize(ev: &mut Eval, p: &Pushdown, node: &str, v: &str) -> Result<()> {
    let key = (node.to_string(), v.to_string());
    let (have, slice) = {
        let mut st = p.state.borrow_mut();
        let have = st.mats.contains(&key);
        (have, if have { st.mat_pending.remove(&key) } else { None })
    };
    if have && slice.is_none() {
        return Ok(());
    }
    let t = compile::node_table(node, &p.hash12).map_err(internal)?;
    let nkeys = ev.e.shape_dims(node).len();
    let mut coords = ev.e.domain_coords(node, v)?;
    if let Some(sl) = &slice {
        // Only the dirty cells (06 §6).
        coords.retain(|c| sl.contains(c));
        let mut rows = Vec::with_capacity(coords.len());
        for c in coords {
            let r = ev.cell(node, v, &c);
            let mut row: Vec<Cell> = c.iter().map(|i| Cell::Int(*i as i64)).collect();
            row.push(Cell::Text(v.to_string()));
            row.push(native_cell(&r));
            rows.push(row);
        }
        ensure_side(p)?;
        write_slice(ev.e, p, node, v, sl)?;
        p.backend.exec(&compile::delete_slice(&t, nkeys, &p.hash12), &[Param::Text(v.to_string())])?;
        p.backend.append(&t, &rows)?;
        return Ok(());
    }
    let mut rows = Vec::with_capacity(coords.len());
    for c in coords {
        let r = ev.cell(node, v, &c);
        let mut row: Vec<Cell> = c.iter().map(|i| Cell::Int(*i as i64)).collect();
        row.push(Cell::Text(v.to_string()));
        row.push(native_cell(&r));
        rows.push(row);
    }
    create_once(p, &t, compile::create_node(&t, nkeys))?;
    p.backend.exec(&compile::delete_version(&t), &[Param::Text(v.to_string())])?;
    p.backend.append(&t, &rows)?;
    p.state.borrow_mut().mats.insert(key);
    Ok(())
}

/// Mirror an input's stored cells, every version, for SQL reads (Phase A), in one columnar
/// append: `vkey`, the keys, `p` (present), and the value as `hi`, `lo`, `s`.
fn mirror(e: &Engine, p: &Pushdown, input: &str) -> Result<()> {
    if p.state.borrow().mirrors.contains(input) {
        return mirror_deltas(e, p, input);
    }
    let t = compile::mirror_table(input, &p.hash12).map_err(internal)?;
    let nkeys = e.shape_dims(input).len();
    p.backend.exec(&compile::create_mirror(&t, nkeys), &[])?;
    let n: usize = e
        .inputs
        .range((input.to_string(), String::new())..)
        .take_while(|((x, _), _)| x == input)
        .map(|(_, m)| m.len())
        .sum();
    let mut vkey = Vec::with_capacity(n);
    let mut keys: Vec<Vec<i64>> = (0..nkeys).map(|_| Vec::with_capacity(n)).collect();
    let (mut hi, mut lo, mut sc) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n));
    for ((x, vk), cells) in e.inputs.range((input.to_string(), String::new())..) {
        if x != input {
            break;
        }
        for (coord, val) in cells {
            vkey.push(vk.clone());
            for (j, i) in coord.iter().enumerate() {
                keys[j].push(*i as i64);
            }
            match val {
                Val::Num(d) => {
                    let c = d.coef();
                    hi.push(Some((c >> 64) as i64));
                    lo.push(Some(c as u64));
                    sc.push(Some(d.scale()));
                }
                Val::Blank => {
                    hi.push(None);
                    lo.push(None);
                    sc.push(None);
                }
                // A value SQL cannot hold: an error there, so native re-derives the cell.
                _ => {
                    hi.push(None);
                    lo.push(None);
                    sc.push(Some(255));
                }
            }
        }
    }
    if n > 0 {
        let mut cols = vec![Col::Text(vkey)];
        cols.extend(keys.into_iter().map(Col::I64));
        cols.push(Col::Bool(vec![true; n]));
        cols.push(Col::OptI64(hi));
        cols.push(Col::OptU64(lo));
        cols.push(Col::OptU8(sc));
        p.backend.append_cols(&t, cols)?;
    }
    p.state.borrow_mut().mirrors.insert(input.to_string());
    Ok(())
}

/// Apply written cells to an input's mirror: delete their rows, append their current
/// values (a write can also remove a stored cell, as a dry run's undo does).
fn mirror_deltas(e: &Engine, p: &Pushdown, input: &str) -> Result<()> {
    let deltas: Vec<((String, String), BTreeSet<Coord>)> = {
        let mut st = p.state.borrow_mut();
        let keys: Vec<(String, String)> = st.mirror_delta.keys().filter(|(x, _)| x == input).cloned().collect();
        keys.into_iter().filter_map(|k| st.mirror_delta.remove(&k).map(|v| (k, v))).collect()
    };
    if deltas.is_empty() {
        return Ok(());
    }
    let m = compile::mirror_table(input, &p.hash12).map_err(internal)?;
    let d = compile::delta_table(input, &p.hash12).map_err(internal)?;
    let nkeys = e.shape_dims(input).len();
    for ((_, vkey), cells) in deltas {
        p.backend.exec(&compile::create_delta(&d, nkeys), &[])?;
        let mut keys: Vec<Vec<i64>> = (0..nkeys).map(|_| Vec::with_capacity(cells.len())).collect();
        for c in &cells {
            for (j, i) in c.iter().enumerate() {
                keys[j].push(*i as i64);
            }
        }
        if nkeys > 0 {
            p.backend.append_cols(&d, keys.into_iter().map(Col::I64).collect())?;
        }
        p.backend.exec(&compile::delete_delta(&m, &d, nkeys), &[Param::Text(vkey.clone())])?;
        let stored = e.inputs.get(&(input.to_string(), vkey.clone()));
        let mut rows = vec![];
        for c in &cells {
            if let Some(val) = stored.and_then(|s| s.get(c)) {
                let mut row = vec![Cell::Text(vkey.clone())];
                row.extend(c.iter().map(|i| Cell::Int(*i as i64)));
                row.push(Cell::Bool(true));
                row.push(native_cell(&Ok(val.clone())));
                rows.push(row);
            }
        }
        // Mirror rows hold the value as hi, lo, s.
        let rows: Vec<Vec<Cell>> = rows
            .into_iter()
            .map(|mut r| {
                if let Some(Cell::Val(c, s)) = r.pop() {
                    r.push(Cell::Int(c.map(|x| (x >> 64) as i64).unwrap_or(0)));
                    r.push(Cell::U64(c.map(|x| x as u64)));
                    r.push(Cell::U8(s));
                    if c.is_none() {
                        let n = r.len();
                        r[n - 3] = Cell::Null;
                    }
                }
                r
            })
            .collect();
        p.backend.append(&m, &rows)?;
    }
    Ok(())
}

/// Bring an SQL node's rows into the native cache (for native readers, queries and checks).
pub(crate) fn load(ev: &mut Eval, p: &Pushdown, node: &str, v: &str) -> Result<()> {
    let key = (node.to_string(), v.to_string());
    if p.state.borrow().loaded.contains(&key) {
        return Ok(());
    }
    ensure(ev, p, node, v)?;
    let t = compile::node_table(node, &p.hash12).map_err(internal)?;
    let nkeys = ev.e.shape_dims(node).len();
    let rows = p.backend.rows(&compile::select_rows(&t, nkeys), &[Param::Text(v.to_string())], nkeys)?;
    let mut errs = std::collections::BTreeSet::new();
    let m = ev.cache.entry(key.clone()).or_default();
    for (c, val) in rows {
        match val {
            SqlVal::Num(d) => {
                m.insert(c, Val::Num(d));
            }
            SqlVal::Blank => {
                m.insert(c, Val::Blank);
            }
            SqlVal::Err => {
                errs.insert(c);
            }
        }
    }
    let mut st = p.state.borrow_mut();
    if !errs.is_empty() {
        st.errs.insert(key.clone(), errs);
    }
    st.loaded.insert(key);
    Ok(())
}

pub(crate) fn is_err_cell(p: &Pushdown, node: &str, v: &str, c: &Coord) -> bool {
    p.state.borrow().errs.get(&(node.to_string(), v.to_string())).is_some_and(|s| s.contains(c))
}

/// The first cell of an SQL node that errors, in native domain order.
pub(crate) fn first_error(e: &Engine, p: &Pushdown, node: &str, v: &str) -> Result<Option<Coord>> {
    let key = (node.to_string(), v.to_string());
    if let Some(x) = p.state.borrow().first_err.get(&key) {
        return Ok(x.clone());
    }
    let t = compile::node_table(node, &p.hash12).map_err(internal)?;
    let nkeys = e.shape_dims(node).len();
    let rows = p.backend.rows(&compile::first_error(&t, nkeys), &[Param::Text(v.to_string())], nkeys)?;
    let first = rows.into_iter().next().map(|(c, _)| c);
    p.state.borrow_mut().first_err.insert(key, first.clone());
    Ok(first)
}

pub(crate) fn cells(e: &Engine, p: &Pushdown, node: &str, v: &str) -> u64 {
    assign(e, p, node, v).sql.map(|c| c.cells).unwrap_or(0)
}

/// `shadow` mode (§9): evaluate the node natively, with a cache of its own, and compare every
/// cell: the same digits and scale, the same blanks, and an error exactly where native errors.
fn shadow_check(ev: &mut Eval, p: &Pushdown, node: &str, v: &str, c: &compile::Compiled) -> Result<()> {
    let rows = p
        .backend
        .rows(&compile::select_rows(&c.table, c.nkeys), &[Param::Text(v.to_string())], c.nkeys)?;
    let got: std::collections::HashMap<Coord, SqlVal> = rows.into_iter().collect();
    let coords = ev.e.domain_coords(node, v)?;
    if got.len() != coords.len() {
        return Err(internal(format!("shadow: {node} in {v} has {} SQL rows for {} cells", got.len(), coords.len())));
    }
    let cache = std::mem::take(&mut p.state.borrow_mut().shadow);
    let mut sh = Eval::new(ev.e, cache);
    sh.force_native = true;
    let mut bad = None;
    for coord in &coords {
        let nat = sh.cell(node, v, coord);
        let sql = got.get(coord).copied();
        let same = match (&nat, sql) {
            (Ok(Val::Num(a)), Some(SqlVal::Num(b))) => a.coef() == b.coef() && a.scale() == b.scale(),
            (Ok(Val::Blank), Some(SqlVal::Blank)) => true,
            (Err(_), Some(SqlVal::Err)) => true,
            _ => false,
        };
        if !same {
            let shown = match &nat {
                Ok(x) => format!("{x:?}"),
                Err(e) => format!("error {}", e.code.as_str()),
            };
            bad = Some(format!(
                "shadow: {node} in {v} differs at [{}]: native {shown}, sql {sql:?}",
                ev.e.coord_text(&ev.e.shape_dims(node), coord)
            ));
            break;
        }
    }
    p.state.borrow_mut().shadow = sh.cache;
    match bad {
        Some(m) => Err(internal(m)),
        None => Ok(()),
    }
}

impl Engine {
    /// Attach the SQL backend (§9). `calc_backend = native` keeps every node native.
    pub fn attach_sql(&mut self, p: Pushdown) {
        self.invalidate();
        self.pushdown = Some(p);
    }

    pub fn detach_sql(&mut self) -> Option<Pushdown> {
        self.invalidate();
        self.pushdown.take()
    }

    pub fn calc_backend(&self) -> CalcBackend {
        self.pushdown.as_ref().map(|p| p.mode).unwrap_or(CalcBackend::Native)
    }

    /// Where a node runs in a version, why, and its SQL (`explain`, §9).
    pub fn backend_of(&self, node: &str, v: &str) -> Assign {
        match &self.pushdown {
            Some(p) if self.model.nodes.contains_key(node) && self.versions.contains_key(v) => assign(self, p, node, v),
            _ => Assign {
                sql: None,
                reason: "calc_backend = native".into(),
                text: None,
            },
        }
    }

    /// (node, version) pairs run on SQL so far, in order (tests and benchmarks).
    pub fn sql_log(&self) -> Vec<(String, String)> {
        self.pushdown.as_ref().map(|p| p.state.borrow().log.clone()).unwrap_or_default()
    }

    /// How many SQL runs recomputed only a dirty slice (06 §6).
    pub fn sql_partial_runs(&self) -> usize {
        self.pushdown.as_ref().map(|p| p.state.borrow().partial_runs).unwrap_or(0)
    }

    /// Has the native cache loaded this SQL node's rows (tests of §6.3)?
    pub fn sql_loaded(&self, node: &str, v: &str) -> bool {
        self.pushdown.as_ref().is_some_and(|p| is_loaded(p, node, v))
    }

    /// Run pushdown queries on one thread or all cores (determinism tests, §10.5).
    pub fn sql_single_thread(&self, on: bool) -> Result<()> {
        match &self.pushdown {
            Some(p) => p.backend.single_thread(on),
            None => Ok(()),
        }
    }

    /// Is this measure computed on SQL in this version?
    pub(crate) fn runs_on_sql(&self, node: &str, v: &str) -> bool {
        match &self.pushdown {
            Some(p) => is_sql(self, p, node, v),
            None => false,
        }
    }
}

/// Compute a query's aggregated reads of an SQL node in DuckDB and memoize them, so the
/// node is not loaded into the native cache (sql_pushdown_spec §6.3). `reads` are leaf
/// lists from `Eval::node_lists`. A read whose fold errors is left out: the native path then
/// re-derives the error from the cells.
pub(crate) fn prefetch(ev: &mut Eval, p: &Pushdown, node: &str, v: &str, reads: Vec<Vec<Vec<u32>>>) -> Result<()> {
    let nkeys = ev.e.shape_dims(node).len();
    if reads.is_empty() || nkeys == 0 {
        return Ok(());
    }
    ensure(ev, p, node, v)?;
    ensure_side(p)?;
    let hash = p.hash12.clone();
    p.backend.exec(&compile::clear_qmap(&hash), &[])?;
    let (mut r, mut j, mut idx, mut pos) = (vec![], vec![], vec![], vec![]);
    for (ri, lists) in reads.iter().enumerate() {
        for (ji, l) in lists.iter().enumerate() {
            for (pi, x) in l.iter().enumerate() {
                r.push(ri as i64);
                j.push(ji as i64);
                idx.push(*x as i64);
                pos.push(pi as i64);
            }
        }
    }
    p.backend
        .append_cols(&compile::qmap_table(&hash), vec![Col::I64(r), Col::I64(j), Col::I64(idx), Col::I64(pos)])?;
    let t = compile::node_table(node, &hash).map_err(internal)?;
    let rows = p.backend.rows(&compile::aggregate(&t, nkeys, &hash), &[Param::Text(v.to_string())], 1)?;
    let mut got: std::collections::HashMap<u32, SqlVal> = rows.into_iter().map(|(c, x)| (c[0], x)).collect();
    for (ri, lists) in reads.into_iter().enumerate() {
        let val = match got.remove(&(ri as u32)) {
            // No row of the node in the read: every cell is blank there.
            None | Some(SqlVal::Blank) => Val::Blank,
            Some(SqlVal::Num(d)) => Val::Num(d),
            Some(SqlVal::Err) => continue,
        };
        ev.agg_memo.insert((node.to_string(), v.to_string(), lists), val);
    }
    Ok(())
}

pub(crate) fn is_loaded(p: &Pushdown, node: &str, v: &str) -> bool {
    p.state.borrow().loaded.contains(&(node.to_string(), v.to_string()))
}
