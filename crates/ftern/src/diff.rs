//! Workspace & scenario diff (`diff` verb, `ftern diff`): compare two versions (`Fcst` vs
//! `Budget`) or two `as_recorded` instants — returning changed inputs, formula diffs, and
//! measure total impacts sorted by magnitude. Read-only.

use crate::workspace::Workspace;
use ftern_engine::{Engine, Val};
use ftern_types::{Code, Dec, Error, Result};
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, BTreeSet};

fn cell_key(keys: &[(String, String)]) -> String {
    keys.iter().map(|(d, k)| format!("{d}={k}")).collect::<Vec<_>>().join(", ")
}

fn measure_total(e: &Engine, node: &str, version: &str) -> Result<Option<Dec>> {
    let cells = e.cells(node, version)?;
    let mut sum = Dec::ZERO;
    let mut any = false;
    for (_, v) in &cells {
        if let Some(d) = v.num() {
            sum = sum.add(d)?;
            any = true;
        }
    }
    Ok(any.then_some(sum))
}

fn format_dec_for_node(e: &Engine, node: &str, d: Dec) -> String {
    if let Some(ni) = e.model.nodes.get(node)
        && let Some(t) = ftern_engine::value::value_text(&Val::Num(d), &ni.ty.vt, None)
    {
        return t;
    }
    d.to_string()
}

fn node_formula(ni: &ftern_lang::check::NodeInfo) -> String {
    use ftern_lang::check::NodeKind;
    match &ni.kind {
        NodeKind::Measure(m) => ftern_lang::print::expr_text(&m.expr),
        NodeKind::Metric(m) => ftern_lang::print::expr_text(&m.expr),
        NodeKind::Input(i) => i.default.as_ref().map(ftern_lang::print::expr_text).unwrap_or_default(),
    }
}

fn compare_models(left: &Engine, right: &Engine) -> Vec<J> {
    let mut names: BTreeSet<&String> = BTreeSet::new();
    names.extend(left.model.nodes.keys());
    names.extend(right.model.nodes.keys());
    let mut out = Vec::new();
    for n in names {
        match (left.model.nodes.get(n), right.model.nodes.get(n)) {
            (Some(ln), None) => out.push(json!({"node": n, "change": "added", "kind": format!("{:?}", ln.kind)})),
            (None, Some(rn)) => out.push(json!({"node": n, "change": "removed", "kind": format!("{:?}", rn.kind)})),
            (Some(ln), Some(rn)) => {
                let lf = node_formula(ln);
                let rf = node_formula(rn);
                if lf != rf || ln.ty != rn.ty {
                    out.push(json!({
                        "node": n,
                        "change": "modified",
                        "left_formula": lf,
                        "right_formula": rf,
                    }));
                }
            }
            (None, None) => {}
        }
    }
    out
}

impl Workspace {
    /// Compare two versions (`left` vs `right`) or two `as_recorded` instants.
    /// Convention matches `variance_explain_v1`: `delta = left - right`.
    pub fn diff(
        &self,
        left_version: &str,
        right_version: Option<&str>,
        as_recorded_left: Option<&str>,
        as_recorded_right: Option<&str>,
        limit: usize,
    ) -> Result<J> {
        let right_v = right_version.unwrap_or(left_version);

        let left_snap;
        let ws_left = match as_recorded_left {
            Some(ts) => {
                let t = ftern_types::parse_timestamp_us(ts)?;
                left_snap = self.snapshot_at(t)?;
                &left_snap
            }
            None => self,
        };
        let right_snap;
        let ws_right = match as_recorded_right {
            Some(ts) => {
                let t = ftern_types::parse_timestamp_us(ts)?;
                right_snap = self.snapshot_at(t)?;
                &right_snap
            }
            None => self,
        };

        let el = ws_left.engine()?;
        let er = ws_right.engine()?;
        if !el.versions.contains_key(left_version) {
            return Err(Error::new(Code::Name, format!("unknown left version {left_version}")));
        }
        if !er.versions.contains_key(right_v) {
            return Err(Error::new(Code::Name, format!("unknown right version {right_v}")));
        }

        let model_changed = ws_left.model_hash != ws_right.model_hash;
        let model_changes = if model_changed { compare_models(el, er) } else { vec![] };

        // 1. Input diffs (exact Dec; blank != zero).
        let mut input_names: BTreeSet<String> = BTreeSet::new();
        for (n, ni) in &el.model.nodes {
            if ni.is_input() {
                input_names.insert(n.clone());
            }
        }
        for (n, ni) in &er.model.nodes {
            if ni.is_input() {
                input_names.insert(n.clone());
            }
        }

        let mut total_input_changes = 0usize;
        let mut input_changes: Vec<J> = Vec::new();
        for inp in &input_names {
            let l_cells: BTreeMap<Vec<(String, String)>, Val> = if el.model.nodes.contains_key(inp) {
                el.cells(inp, left_version)?.into_iter().collect()
            } else {
                BTreeMap::new()
            };
            let r_cells: BTreeMap<Vec<(String, String)>, Val> = if er.model.nodes.contains_key(inp) {
                er.cells(inp, right_v)?.into_iter().collect()
            } else {
                BTreeMap::new()
            };
            let mut keys: BTreeSet<&Vec<(String, String)>> = BTreeSet::new();
            keys.extend(l_cells.keys());
            keys.extend(r_cells.keys());
            for k in keys {
                let lv = l_cells.get(k).unwrap_or(&Val::Blank);
                let rv = r_cells.get(k).unwrap_or(&Val::Blank);
                if lv == rv {
                    continue;
                }
                total_input_changes += 1;
                if input_changes.len() < limit {
                    let delta = match (lv.num(), rv.num()) {
                        (Some(a), Some(b)) => a.sub(b).ok().map(|d| format_dec_for_node(el, inp, d)),
                        _ => None,
                    };
                    input_changes.push(json!({
                        "input": inp,
                        "cell": cell_key(k),
                        "left": el.node_value_text(inp, k, lv),
                        "right": er.node_value_text(inp, k, rv),
                        "delta": delta,
                    }));
                }
            }
        }

        // 2. Measure total impacts sorted descending by |delta|.
        let mut measure_names: BTreeSet<String> = BTreeSet::new();
        for (n, ni) in &el.model.nodes {
            if !ni.is_input() && !ni.is_metric() {
                measure_names.insert(n.clone());
            }
        }
        for (n, ni) in &er.model.nodes {
            if !ni.is_input() && !ni.is_metric() {
                measure_names.insert(n.clone());
            }
        }

        struct Impact {
            mag: Dec,
            measure: String,
            left: Option<Dec>,
            right: Option<Dec>,
            delta: Option<Dec>,
        }
        let mut impacts_raw: Vec<Impact> = Vec::new();
        for m in &measure_names {
            let lt = if el.model.nodes.contains_key(m) {
                measure_total(el, m, left_version).ok().flatten()
            } else {
                None
            };
            let rt = if er.model.nodes.contains_key(m) {
                measure_total(er, m, right_v).ok().flatten()
            } else {
                None
            };
            if lt == rt {
                continue;
            }
            let delta = match (lt, rt) {
                (Some(a), Some(b)) => a.sub(&b).ok(),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b.neg()),
                (None, None) => None,
            };
            let mag = delta.map(|d| d.abs()).unwrap_or(Dec::ZERO);
            impacts_raw.push(Impact {
                mag,
                measure: m.clone(),
                left: lt,
                right: rt,
                delta,
            });
        }
        impacts_raw.sort_by(|a, b| b.mag.cmp(&a.mag).then_with(|| a.measure.cmp(&b.measure)));
        let total_measure_changes = impacts_raw.len();
        let measure_impacts: Vec<J> = impacts_raw
            .into_iter()
            .take(limit)
            .map(|x| {
                json!({
                    "measure": x.measure,
                    "left": x.left.map(|d| format_dec_for_node(el, &x.measure, d)),
                    "right": x.right.map(|d| format_dec_for_node(er, &x.measure, d)),
                    "delta": x.delta.map(|d| format_dec_for_node(el, &x.measure, d)),
                })
            })
            .collect();

        Ok(json!({
            "summary": {
                "left_version": left_version,
                "right_version": right_v,
                "as_recorded_left": as_recorded_left,
                "as_recorded_right": as_recorded_right,
                "model_changed": model_changed,
                "left_model_hash": ws_left.model_hash,
                "right_model_hash": ws_right.model_hash,
                "input_changes": total_input_changes,
                "measure_changes": total_measure_changes,
                "model_changes": model_changes.len(),
            },
            "model_changes": model_changes,
            "input_changes": input_changes,
            "measure_impacts": measure_impacts,
            "truncated": total_input_changes > input_changes.len() || total_measure_changes > measure_impacts.len(),
        }))
    }
}
