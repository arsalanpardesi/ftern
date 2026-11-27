//! Export to `.xlsx` (spec 14 §8): query results, statements and input templates. Exports
//! hold values, never formulas: an export never pretends to be a live model. Each carries a
//! header block (model hash, versions, as_recorded, export time) so a sheet can always be
//! traced back to the workspace state it came from.

use crate::import::col_name;
use ftern::Workspace;
use ftern_lang::{Ccy, VT};
use ftern_ops::SVal;
use ftern_types::{Code, Dec, Error, Result, Rounding};
use rust_xlsxwriter::{DataValidation, Format, FormatBorder, Formula, Workbook, Worksheet, XlsxError};
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::path::Path;

pub const TEMPLATE_KEY_SHEET: &str = "_ftern_template";
pub const EXACT_SHEET: &str = "_ftern_exact";
pub const LINEAGE_SHEET: &str = "_ftern_lineage";
/// The most cells a template grid may hold.
pub const MAX_TEMPLATE_CELLS: usize = 1_000_000;

fn x(e: XlsxError) -> Error {
    Error::new(Code::Io, format!("xlsx: {e}"))
}

/// Significant digits of a decimal (trailing zeros ignored).
fn significant_digits(d: &Dec) -> usize {
    let n = d.normalized();
    n.coef().unsigned_abs().to_string().trim_start_matches('0').len().max(1)
}

/// The binding boundary (spec 03 §1): a decimal with at most 15 significant digits converts
/// to a double and back unchanged, so it is written as a number. Anything longer is written
/// as text, so no digit is ever lost.
fn as_excel_number(d: &Dec) -> Option<f64> {
    if significant_digits(d) > 15 {
        return None;
    }
    d.to_string().parse::<f64>().ok()
}

/// A unitless ratio (a statement metric such as a margin) is not an amount. Past 15
/// significant digits (division gives 18 places), it is rounded half-even to 15 for display
/// (spec 14 §8), so Excel shows a number and the line's format applies. The exact value is
/// still kept in `_ftern_exact`. A ratio whose integer part alone has more than 15 digits
/// is not rounded (`None`): it is written as exact text.
fn excel_ratio(d: &Dec) -> Option<Dec> {
    if significant_digits(d) <= 15 {
        return Some(*d);
    }
    let s = d.to_string();
    let s = s.trim_start_matches('-');
    let (int, frac) = s.split_once('.').unwrap_or((s, ""));
    let int_digits = int.trim_start_matches('0').len();
    if int_digits > 15 {
        return None;
    }
    let keep = if int_digits == 0 {
        frac.len() - frac.trim_start_matches('0').len() + 15
    } else {
        15 - int_digits
    };
    d.rescale((keep as u8).min(d.scale()), Rounding::HalfEven).ok()
}

/// A number format for a value type: currency minor units and the unit label.
fn num_format(vt: &VT, unit_label: Option<&str>) -> String {
    match vt {
        VT::Num { ccy: Some(c), unit } => {
            let code = match c {
                Ccy::Static(s) => s.clone(),
                _ => unit_label.unwrap_or("").to_string(),
            };
            let minor = ftern_types::currency::iso_minor(&code).unwrap_or(2) as usize;
            let dec = if minor == 0 { String::new() } else { format!(".{}", "0".repeat(minor)) };
            let per = if unit.is_none() {
                String::new()
            } else {
                format!("/{}", unit.denominator().join("/"))
            };
            format!("#,##0{dec} \"{code}{per}\";-#,##0{dec} \"{code}{per}\"")
        }
        VT::Num { ccy: None, unit } if !unit.is_none() => format!("#,##0.########\" {unit}\""),
        _ => "General".into(),
    }
}

struct Writer {
    exact: Worksheet,
    exact_row: u32,
}

impl Writer {
    fn new() -> Result<Writer> {
        let mut exact = Worksheet::new();
        exact.set_name(EXACT_SHEET).map_err(x)?;
        exact.write_string(0, 0, "sheet").map_err(x)?;
        exact.write_string(0, 1, "cell").map_err(x)?;
        exact.write_string(0, 2, "exact value").map_err(x)?;
        exact.set_hidden(true);
        Ok(Writer { exact, exact_row: 1 })
    }

    /// Write a unitless ratio: a number rounded to 15 significant digits (see `excel_ratio`),
    /// recorded exactly like an amount.
    fn ratio(&mut self, ws: &mut Worksheet, sheet: &str, r: u32, c: u16, d: &Dec, fmt: &Format) -> Result<()> {
        match excel_ratio(d).as_ref().and_then(as_excel_number) {
            Some(f) => ws.write_number_with_format(r, c, f, fmt).map_err(x)?,
            None => ws.write_string_with_format(r, c, d.to_string(), fmt).map_err(x)?,
        };
        self.record(sheet, r, c, d)
    }

    fn record(&mut self, sheet: &str, r: u32, c: u16, d: &Dec) -> Result<()> {
        self.exact.write_string(self.exact_row, 0, sheet).map_err(x)?;
        self.exact
            .write_string(self.exact_row, 1, format!("{}{}", col_name(c as usize), r + 1))
            .map_err(x)?;
        self.exact.write_string(self.exact_row, 2, d.to_string()).map_err(x)?;
        self.exact_row += 1;
        Ok(())
    }

    /// Write an amount: a number when exact, else text; always recorded exactly.
    fn amount(&mut self, ws: &mut Worksheet, sheet: &str, r: u32, c: u16, d: &Dec, fmt: &Format) -> Result<()> {
        match as_excel_number(d) {
            Some(f) => ws.write_number_with_format(r, c, f, fmt).map_err(x)?,
            None => ws.write_string_with_format(r, c, d.to_string(), fmt).map_err(x)?,
        };
        self.record(sheet, r, c, d)
    }
}

fn header_block(ws: &mut Worksheet, title: &str, rows: &[(&str, String)]) -> Result<u32> {
    let bold = Format::new().set_bold();
    ws.write_string_with_format(0, 0, title, &bold).map_err(x)?;
    let grey = Format::new().set_font_color(rust_xlsxwriter::Color::Gray);
    for (i, (k, v)) in rows.iter().enumerate() {
        ws.write_string_with_format(i as u32 + 1, 0, *k, &grey).map_err(x)?;
        ws.write_string_with_format(i as u32 + 1, 1, v, &grey).map_err(x)?;
    }
    Ok(rows.len() as u32 + 2)
}

fn now_text() -> String {
    ftern_types::format_timestamp_us(ftern_store::now_us())
}

fn stamp(ws: &Workspace) -> String {
    ws.as_recorded.map(ftern_types::format_timestamp_us).unwrap_or_else(|| "current".into())
}

/// Export a Tern query's result: values with number formats from each column's type.
pub fn query(ws: &Workspace, text: &str, versions: &[String], path: &Path) -> Result<J> {
    let e = ws.engine()?;
    let q = e.query(text, versions)?;
    let shown = ftern::json::query_json(&q, usize::MAX, e);
    let mut wb = Workbook::new();
    let mut sheet = Worksheet::new();
    sheet.set_name("Query").map_err(x)?;
    let vs: Vec<String> = q
        .rows
        .iter()
        .map(|r| r.version.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let top = header_block(
        &mut sheet,
        "ftern query export (values, not formulas)",
        &[
            ("query", text.to_string()),
            ("versions", vs.join(", ")),
            ("model_hash", ws.model_hash.clone().unwrap_or_default()),
            ("as_recorded", stamp(ws)),
            ("exported_at", now_text()),
        ],
    )?;
    let bold = Format::new().set_bold().set_border_bottom(FormatBorder::Thin);
    let mut c = 0u16;
    sheet.write_string_with_format(top, c, "version", &bold).map_err(x)?;
    for d in q.dims.iter().chain(q.exprs.iter()) {
        c += 1;
        sheet.write_string_with_format(top, c, d, &bold).map_err(x)?;
    }
    let mut w = Writer::new()?;
    let first_page = shown["first_page"].as_array().cloned().unwrap_or_default();
    for (i, row) in q.rows.iter().enumerate() {
        let r = top + 1 + i as u32;
        sheet.write_string(r, 0, &row.version).map_err(x)?;
        for (j, k) in row.keys.iter().enumerate() {
            sheet.write_string(r, 1 + j as u16, k).map_err(x)?;
        }
        for (j, (v, ty)) in row.vals.iter().zip(&q.types).enumerate() {
            let col = (1 + q.dims.len() + j) as u16;
            let label = first_page
                .get(i)
                .and_then(|o| o.get(&q.exprs[j]))
                .and_then(|s| s.as_str())
                .and_then(|s| s.split_once(' ').map(|p| p.1.to_string()));
            // A ratio is not an amount: unitless (a margin) or per unit (USD/head), shown at
            // 15 significant digits (spec 14 §8). Money and quantities stay exact or text.
            let ratio =
                matches!(&ty.vt, VT::Num { ccy: None, unit } if unit.is_none()) || matches!(&ty.vt, VT::Num { unit, .. } if !unit.denominator().is_empty());
            match v {
                ftern_engine::Val::Num(d) if ratio => w.ratio(
                    &mut sheet,
                    "Query",
                    r,
                    col,
                    d,
                    &Format::new().set_num_format(num_format(&ty.vt, label.as_deref())),
                )?,
                ftern_engine::Val::Num(d) => w.amount(
                    &mut sheet,
                    "Query",
                    r,
                    col,
                    d,
                    &Format::new().set_num_format(num_format(&ty.vt, label.as_deref())),
                )?,
                ftern_engine::Val::Blank => {}
                other => {
                    sheet.write_string(r, col, e.display_val(other)).map_err(x)?;
                }
            }
        }
    }
    sheet.set_freeze_panes(top + 1, 0).map_err(x)?;
    for i in 0..=c {
        sheet.set_column_width(i, 16).map_err(x)?;
    }
    wb.push_worksheet(sheet);
    wb.push_worksheet(w.exact);
    wb.save(path).map_err(x)?;
    Ok(json!({"rows": q.rows.len(), "to": path.display().to_string()}))
}

/// Run a statement operator (income_statement_v1, balance_sheet_v1, cash_flow_indirect_v1,
/// cash_flow_direct_v1, cash_forecast_v1, trial_balance_v1) and lay it out: subtotal rows in
/// bold, lines indented, and a hidden `_ftern_lineage` sheet with the run id and lineage.
pub fn statement(ws: &mut Workspace, op: &str, args: &J, path: &Path) -> Result<J> {
    if !matches!(
        op,
        "income_statement_v1" | "balance_sheet_v1" | "cash_flow_indirect_v1" | "cash_flow_direct_v1" | "cash_forecast_v1" | "trial_balance_v1"
    ) {
        return Err(Error::new(Code::Type, format!("{op} is not a statement operator")));
    }
    let (run_id, r) = ws.run(op, args)?;
    let mut wb = Workbook::new();
    let mut sheet = Worksheet::new();
    let title = match op {
        "income_statement_v1" => "Income statement",
        "balance_sheet_v1" => "Balance sheet",
        "cash_flow_indirect_v1" => "Cash flow (indirect)",
        "cash_flow_direct_v1" => "Cash flow (direct)",
        "cash_forecast_v1" => "Cash forecast",
        _ => "Trial balance",
    };
    sheet.set_name(title).map_err(x)?;
    let top = header_block(
        &mut sheet,
        &format!("{title} (values, not formulas)"),
        &[
            ("operator", op.to_string()),
            ("arguments", ftern_store::canon(args)),
            ("run_id", run_id.clone()),
            ("identity_ok", r.identity_ok.to_string()),
            ("status", r.status.as_str().to_string()),
            ("model_hash", ws.model_hash.clone().unwrap_or_default()),
            ("as_recorded", stamp(ws)),
            ("exported_at", now_text()),
        ],
    )?;
    let head = Format::new().set_bold().set_border_bottom(FormatBorder::Thin);
    // `subtotal` and `format` direct the layout; they are not shown as columns.
    let shown_cols: Vec<&String> = r.columns.iter().filter(|c| !matches!(c.as_str(), "subtotal" | "format")).collect();
    for (i, c) in shown_cols.iter().enumerate() {
        sheet.write_string_with_format(top, i as u16, c.as_str(), &head).map_err(x)?;
    }
    let sub_col = r.columns.iter().position(|c| c == "subtotal");
    let fmt_col = r.columns.iter().position(|c| c == "format");
    let mut w = Writer::new()?;
    let sheet_name = title.to_string();
    let plain = Format::new();
    for (i, row) in r.rows.iter().enumerate() {
        let rr = top + 1 + i as u32;
        let sub = sub_col.is_some_and(|c| matches!(row.get(c), Some(SVal::Bool(true))));
        let percent = fmt_col.is_some_and(|c| matches!(row.get(c), Some(SVal::Text(f)) if f == "percent"));
        let text_fmt = if sub {
            Format::new().set_bold().set_border_top(FormatBorder::Thin)
        } else {
            Format::new().set_indent(1)
        };
        let mut c = 0u16;
        for (j, v) in row.iter().enumerate() {
            if Some(j) == sub_col || Some(j) == fmt_col {
                continue;
            }
            match v {
                SVal::Money(d, ccy) => {
                    let mut f = Format::new().set_num_format(num_format(
                        &VT::Num {
                            ccy: Some(Ccy::Static(ccy.clone())),
                            unit: ftern_types::UnitSig::default(),
                        },
                        None,
                    ));
                    if sub {
                        f = f.set_bold().set_border_top(FormatBorder::Thin);
                    }
                    w.amount(&mut sheet, &sheet_name, rr, c, d, &f)?;
                }
                // A metric line: a ratio, shown as a percent when the model declares it.
                SVal::Num(d) => {
                    let f = Format::new().set_num_format(if percent { "0.0%" } else { "0.00" });
                    w.ratio(&mut sheet, &sheet_name, rr, c, d, &f)?
                }
                SVal::Int(n) => {
                    sheet.write_number(rr, c, *n as i32).map_err(x)?;
                }
                SVal::Null => {}
                other => {
                    sheet
                        .write_string_with_format(rr, c, other.to_string(), if j == 0 { &text_fmt } else { &plain })
                        .map_err(x)?;
                }
            }
            c += 1;
        }
    }
    // Summary below the table.
    let mut rr = top + r.rows.len() as u32 + 2;
    sheet.write_string_with_format(rr, 0, "summary", &head).map_err(x)?;
    for (k, v) in &r.summary {
        rr += 1;
        sheet.write_string(rr, 0, k).map_err(x)?;
        match v {
            SVal::Money(d, ccy) => w.amount(
                &mut sheet,
                &sheet_name,
                rr,
                1,
                d,
                &Format::new().set_num_format(num_format(
                    &VT::Num {
                        ccy: Some(Ccy::Static(ccy.clone())),
                        unit: ftern_types::UnitSig::default(),
                    },
                    None,
                )),
            )?,
            other => {
                sheet.write_string(rr, 1, other.to_string()).map_err(x)?;
            }
        }
    }
    sheet.set_column_width(0, 34).map_err(x)?;
    for i in 1..8 {
        sheet.set_column_width(i, 18).map_err(x)?;
    }
    let mut lin = Worksheet::new();
    lin.set_name(LINEAGE_SHEET).map_err(x)?;
    lin.set_hidden(true);
    for (i, h) in ["run_id", "output_key", "source_kind", "source_key", "contribution", "role", "note"]
        .iter()
        .enumerate()
    {
        lin.write_string(0, i as u16, *h).map_err(x)?;
    }
    for (i, l) in r.lineage.iter().enumerate() {
        let rr = i as u32 + 1;
        lin.write_string(rr, 0, &run_id).map_err(x)?;
        lin.write_string(rr, 1, &l.output_key).map_err(x)?;
        lin.write_string(rr, 2, &l.source_kind).map_err(x)?;
        lin.write_string(rr, 3, &l.source_key).map_err(x)?;
        if let Some((d, ccy)) = &l.contribution {
            lin.write_string(rr, 4, format!("{d} {ccy}")).map_err(x)?;
        }
        lin.write_string(rr, 5, &l.role).map_err(x)?;
        if let Some(n) = &l.note {
            lin.write_string(rr, 6, n).map_err(x)?;
        }
    }
    wb.push_worksheet(sheet);
    wb.push_worksheet(lin);
    wb.push_worksheet(w.exact);
    wb.save(path).map_err(x)?;
    Ok(json!({"run_id": run_id, "rows": r.rows.len(), "identity_ok": r.identity_ok, "to": path.display().to_string()}))
}

/// An input template: a grid (members down, periods of the version's horizon across) or, for
/// an input without Time, a table. Pre-filled with the current values; member columns carry
/// drop-down lists; everything but the value cells is protected; and a hidden key block makes
/// the import back unambiguous (`import::import_template`).
pub fn input_template(ws: &Workspace, input: &str, version: &str, path: &Path) -> Result<J> {
    let e = ws.engine()?;
    let node = e
        .model
        .nodes
        .get(input)
        .ok_or_else(|| Error::new(Code::Name, format!("unknown input {input}")))?;
    if !node.is_input() {
        return Err(Error::new(Code::Type, format!("{input} is a measure; templates are for inputs")));
    }
    let vi = e
        .versions
        .get(version)
        .ok_or_else(|| Error::new(Code::Name, format!("unknown version {version}")))?;
    let dims: Vec<String> = e.shape_dims(input).iter().map(|(d, _)| e.data.dims[*d as usize].name.clone()).collect();
    let time = e.model.time_dim.clone();
    let row_dims: Vec<String> = dims.iter().filter(|d| **d != time).cloned().collect();
    let across = dims.contains(&time).then(|| time.clone());
    let cal = e.model.calendar();
    let periods: Vec<String> = (vi.horizon.0..vi.horizon.1).map(|i| cal.periods[i].key.clone()).collect();
    // Row combinations of the non-time dimensions, in member order.
    let mut combos: Vec<Vec<String>> = vec![vec![]];
    for d in &row_dims {
        let dd = e.data.dim(d).ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {d}")))?;
        let mut next = vec![];
        for c in &combos {
            for m in &dd.members {
                let mut n = c.clone();
                n.push(m.key.clone());
                next.push(n);
            }
        }
        combos = next;
    }
    let width = if across.is_some() { periods.len() } else { 1 };
    if combos.len().saturating_mul(width) > MAX_TEMPLATE_CELLS {
        return Err(Error::new(
            Code::Domain,
            format!("the template would hold more than {MAX_TEMPLATE_CELLS} cells"),
        ));
    }
    let sheet_name = "Input";
    let mut sheet = Worksheet::new();
    sheet.set_name(sheet_name).map_err(x)?;
    let top = header_block(
        &mut sheet,
        &format!("ftern input template: {input} in {version} (edit the white cells, then `ftern import` this file)"),
        &[
            ("input", input.to_string()),
            ("type", format!("{} over {}", node.ty.vt, ftern_lang::types::shape_text(&node.ty.shape))),
            ("version", version.to_string()),
            ("model_hash", ws.model_hash.clone().unwrap_or_default()),
            ("exported_at", now_text()),
        ],
    )?;
    let locked = Format::new()
        .set_bold()
        .set_border_bottom(FormatBorder::Thin)
        .set_background_color(rust_xlsxwriter::Color::Silver);
    let keyfmt = Format::new().set_background_color(rust_xlsxwriter::Color::Silver);
    let value_fmt = Format::new().set_unlocked().set_num_format(num_format(&node.ty.vt, None));
    for (i, d) in row_dims.iter().enumerate() {
        sheet.write_string_with_format(top, i as u16, d, &locked).map_err(x)?;
    }
    let first = row_dims.len() as u16;
    let headers: Vec<String> = if across.is_some() { periods.clone() } else { vec![input.to_string()] };
    for (j, h) in headers.iter().enumerate() {
        sheet.write_string_with_format(top, first + j as u16, h, &locked).map_err(x)?;
    }
    let mut w = Writer::new()?;
    for (i, combo) in combos.iter().enumerate() {
        let r = top + 1 + i as u32;
        for (j, k) in combo.iter().enumerate() {
            sheet.write_string_with_format(r, j as u16, k, &keyfmt).map_err(x)?;
        }
        for (j, h) in headers.iter().enumerate() {
            let mut cell: BTreeMap<String, String> = row_dims.iter().cloned().zip(combo.iter().cloned()).collect();
            if across.is_some() {
                cell.insert(time.clone(), h.clone());
            }
            let c = first + j as u16;
            match e.value_at(input, version, &cell)? {
                ftern_engine::Val::Num(d) => w.amount(&mut sheet, sheet_name, r, c, &d, &value_fmt)?,
                _ => {
                    sheet.write_blank(r, c, &value_fmt).map_err(x)?;
                }
            }
        }
    }
    // Drop-down lists of member keys, from a hidden sheet (no 255-character limit).
    let mut lists = Worksheet::new();
    lists.set_name("_ftern_lists").map_err(x)?;
    lists.set_hidden(true);
    for (i, d) in row_dims.iter().enumerate() {
        let dd = e.data.dim(d).expect("dimension");
        lists.write_string(0, i as u16, d).map_err(x)?;
        for (k, m) in dd.members.iter().enumerate() {
            lists.write_string(k as u32 + 1, i as u16, &m.key).map_err(x)?;
        }
        if !combos.is_empty() && !dd.members.is_empty() {
            let col = col_name(i);
            let dv = DataValidation::new().allow_list_formula(Formula::new(format!("=_ftern_lists!${col}$2:${col}${}", dd.members.len() + 1)));
            sheet
                .add_data_validation(top + 1, i as u16, top + combos.len() as u32, i as u16, &dv)
                .map_err(x)?;
        }
    }
    sheet.set_freeze_panes(top + 1, first).map_err(x)?;
    for i in 0..(first + headers.len() as u16) {
        sheet.set_column_width(i, 14).map_err(x)?;
    }
    sheet.protect();
    let mut key = Worksheet::new();
    key.set_name(TEMPLATE_KEY_SHEET).map_err(x)?;
    key.set_hidden(true);
    let kv: Vec<(&str, String)> = vec![
        ("kind", "input_template".into()),
        ("sheet", sheet_name.into()),
        ("header_row", (top + 1).to_string()),
        ("input", input.into()),
        ("version", version.into()),
        ("layout", if across.is_some() { "grid".into() } else { "table".into() }),
        ("rows", row_dims.join(",")),
        ("columns", across.clone().unwrap_or_default()),
        ("value", if across.is_some() { String::new() } else { input.to_string() }),
        ("model_hash", ws.model_hash.clone().unwrap_or_default()),
    ];
    for (i, (k, v)) in kv.iter().enumerate() {
        key.write_string(i as u32, 0, *k).map_err(x)?;
        if !v.is_empty() {
            key.write_string(i as u32, 1, v).map_err(x)?;
        }
    }
    let mut wb = Workbook::new();
    wb.push_worksheet(sheet);
    wb.push_worksheet(lists);
    wb.push_worksheet(key);
    wb.push_worksheet(w.exact);
    wb.save(path).map_err(x)?;
    Ok(json!({"input": input, "version": version, "rows": combos.len(), "columns": headers.len(), "to": path.display().to_string()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratios_round_to_15_significant_digits_for_display() {
        let r = |s: &str| excel_ratio(&Dec::parse(s).unwrap()).map(|d| d.to_string());
        // Values worked out by hand (half-even at the 15th significant digit).
        assert_eq!(r("0.256410256410256410").as_deref(), Some("0.256410256410256"));
        assert_eq!(r("0.000123456789012345678").as_deref(), Some("0.000123456789012346"));
        assert_eq!(r("12.3456789012345678901").as_deref(), Some("12.3456789012346"));
        assert_eq!(r("-0.283422459893048128").as_deref(), Some("-0.283422459893048"));
        // Already short enough: unchanged.
        assert_eq!(r("0.25").as_deref(), Some("0.25"));
        // An integer part alone past 15 digits is never rounded: it stays exact text.
        assert_eq!(r("1234567890123456789.5"), None);
    }

    #[test]
    fn exact_numbers_only() {
        assert!(as_excel_number(&Dec::parse("1234567.89").unwrap()).is_some());
        assert!(as_excel_number(&Dec::parse("123456789012345").unwrap()).is_some());
        assert!(as_excel_number(&Dec::parse("1234567890123456").unwrap()).is_none());
        assert!(as_excel_number(&Dec::parse("0.333333333333333333").unwrap()).is_none());
        assert!(
            as_excel_number(&Dec::parse("100.000000000000000000").unwrap()).is_some(),
            "trailing zeros are not significant"
        );
        assert_eq!(
            num_format(
                &VT::Num {
                    ccy: Some(Ccy::Static("JPY".into())),
                    unit: ftern_types::UnitSig::default()
                },
                None
            ),
            "#,##0 \"JPY\";-#,##0 \"JPY\""
        );
    }
}
