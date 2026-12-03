//! Zero-copy Arrow interchange (spec 14 §6): convert Tern query results and operator runs
//! directly into Arrow `RecordBatch`es with exact `Decimal128(38, scale)` columns (no JSON,
//! no floats), and bulk-import Arrow batches into `staging.*` tables.

use crate::workspace::Workspace;
use ftern_engine::{Engine, Val, value::value_text};
use ftern_lang::types::{Ccy, VT};
use ftern_store::arrow::array::{ArrayRef, BooleanArray, Date32Array, Decimal128Array, StringArray};
use ftern_store::arrow::datatypes::{DataType, Field, Schema, SchemaRef};
use ftern_store::arrow::record_batch::RecordBatch;
use ftern_types::{Code, Date, Dec, Error, Result};
use serde_json::Value as J;
use std::collections::HashMap;
use std::sync::Arc;

/// How monetary and quantity columns are represented in Arrow output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ArrowMoneyMode {
    /// Exact `Decimal128(38, scale)` column with `ftern:currency` / `ftern:unit` field metadata.
    #[default]
    Decimal,
    /// Exact `Decimal128(38, scale)` column plus a `<col>_unit` Utf8 column for per-row units/currencies.
    Triple,
    /// Canonical exact text (`"1200.00 USD"`, `"40 seat"`) as `Utf8`.
    Text,
}

impl ArrowMoneyMode {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "decimal" => Ok(Self::Decimal),
            "triple" => Ok(Self::Triple),
            "text" => Ok(Self::Text),
            other => Err(Error::new(
                Code::Type,
                format!("unknown money_as {other:?}: use \"decimal\", \"triple\" or \"text\""),
            )),
        }
    }
}

const MAX_DEC128: i128 = 99_999_999_999_999_999_999_999_999_999_999_999_999;

fn resolve_dep_ccy(e: &Engine, vt: &VT, ctx: &ftern_engine::eval::Ctx) -> Option<String> {
    if let VT::Num {
        ccy: Some(Ccy::Dep(dn, attr)), ..
    } = vt
    {
        let did = e.data.dim_id(dn)?;
        let mid = match ctx.get(did)? {
            ftern_engine::eval::Bind::Leaf(m) => *m,
            _ => return None,
        };
        e.member_attr(did, mid, attr).ok().map(|v| e.display_val(&v))
    } else {
        None
    }
}

fn unit_label(vt: &VT, ccy_here: Option<&str>) -> Option<String> {
    match vt {
        VT::Num { ccy: Some(c), unit } => {
            let code = match c {
                Ccy::Static(s) => s.as_str(),
                _ => ccy_here.unwrap_or(""),
            };
            let denom = if unit.is_none() {
                String::new()
            } else {
                format!("/{}", unit.denominator().join("/"))
            };
            let s = format!("{code}{denom}").trim().to_string();
            (!s.is_empty()).then_some(s)
        }
        VT::Num { ccy: None, unit } if !unit.is_none() => Some(unit.to_string()),
        _ => None,
    }
}

/// Align a slice of `Option<Dec>` to a single `Decimal128(38, max_scale)` array without any
/// rounding. Returns `None` if extreme mixed scales would overflow 38 digits.
fn build_decimal_array(vals: &[Option<Dec>]) -> Option<(u8, ArrayRef)> {
    let max_scale = vals.iter().flatten().map(|d| d.scale()).max().unwrap_or(0);
    if max_scale > 38 {
        return None;
    }
    let mut scaled: Vec<Option<i128>> = Vec::with_capacity(vals.len());
    for v in vals {
        match v {
            None => scaled.push(None),
            Some(d) => {
                let diff = (max_scale - d.scale()) as u32;
                let factor = 10_i128.checked_pow(diff)?;
                let c = d.coef().checked_mul(factor)?;
                if c.abs() > MAX_DEC128 {
                    return None;
                }
                scaled.push(Some(c));
            }
        }
    }
    let arr = Decimal128Array::from(scaled).with_precision_and_scale(38, max_scale as i8).ok()?;
    Some((max_scale, Arc::new(arr)))
}

fn decimal_metadata(vt: &VT) -> HashMap<String, String> {
    let mut meta = HashMap::new();
    if let VT::Num { ccy, unit } = vt {
        if let Some(Ccy::Static(c)) = ccy {
            meta.insert("ftern:currency".into(), c.clone());
        } else if let Some(Ccy::Dep(d, a)) = ccy {
            meta.insert("ftern:currency".into(), format!("{d}.{a}"));
        }
        if !unit.is_none() {
            meta.insert("ftern:unit".into(), unit.to_string());
        }
    }
    meta
}

fn parse_canonical_amount(s: &str) -> Option<(Dec, Option<String>)> {
    let mut parts = s.splitn(2, ' ');
    let head = parts.next()?;
    let dec = Dec::parse(head).ok()?;
    let tail = parts.next().map(str::trim).filter(|t| !t.is_empty()).map(String::from);
    Some((dec, tail))
}

impl Workspace {
    /// Run a Tern query and return an exact Arrow `RecordBatch` directly from the engine
    /// (no JSON serialization, no floats). Blanks become Arrow nulls.
    pub fn query_arrow(&self, text: &str, versions: &[String], as_recorded: Option<&str>, money_as: ArrowMoneyMode) -> Result<RecordBatch> {
        let parsed = ftern_lang::parse_query(text)?;
        let at = match (parsed.as_recorded.as_deref(), as_recorded) {
            (Some(x), Some(y)) if ftern_types::parse_timestamp_us(x)? != ftern_types::parse_timestamp_us(y)? => {
                return Err(Error::new(Code::Type, "the query text and the as_recorded argument name different instants"));
            }
            (Some(x), _) | (None, Some(x)) => Some(ftern_types::parse_timestamp_us(x)?),
            (None, None) => None,
        };
        let view;
        let ws = match at {
            Some(t) if self.as_recorded != Some(t) => {
                view = self.snapshot_at(t)?;
                &view
            }
            _ => self,
        };
        let e = ws.engine()?;
        let qr = e.query(text, versions)?;

        let mut fields: Vec<Field> = Vec::new();
        let mut arrays: Vec<ArrayRef> = Vec::new();

        // 1. version column
        fields.push(Field::new("version", DataType::Utf8, false));
        let ver_arr: StringArray = qr.rows.iter().map(|r| Some(r.version.as_str())).collect();
        arrays.push(Arc::new(ver_arr));

        // 2. dimension columns
        for (di, dname) in qr.dims.iter().enumerate() {
            fields.push(Field::new(dname, DataType::Utf8, false));
            let arr: StringArray = qr.rows.iter().map(|r| Some(r.keys[di].as_str())).collect();
            arrays.push(Arc::new(arr));
        }

        let epoch = Date::from_ymd(1970, 1, 1).expect("epoch");

        // 3. expression columns
        for (ei, ename) in qr.exprs.iter().enumerate() {
            let vt = &qr.types[ei].vt;
            match vt {
                VT::Num { ccy, unit } => {
                    if money_as == ArrowMoneyMode::Text {
                        fields.push(Field::new(ename, DataType::Utf8, true));
                        let arr: StringArray = qr
                            .rows
                            .iter()
                            .map(|r| {
                                let here = resolve_dep_ccy(e, vt, &r.ctx);
                                value_text(&r.vals[ei], vt, here.as_deref())
                            })
                            .collect();
                        arrays.push(Arc::new(arr));
                    } else {
                        let decs: Vec<Option<Dec>> = qr
                            .rows
                            .iter()
                            .map(|r| match &r.vals[ei] {
                                Val::Num(d) => Some(*d),
                                _ => None,
                            })
                            .collect();
                        if let Some((scale, arr)) = build_decimal_array(&decs) {
                            let mut field = Field::new(ename, DataType::Decimal128(38, scale as i8), true);
                            let meta = decimal_metadata(vt);
                            if !meta.is_empty() {
                                field = field.with_metadata(meta);
                            }
                            fields.push(field);
                            arrays.push(arr);
                        } else {
                            // Mixed extreme scales exceeding 38 digits: keep exact canonical text.
                            fields.push(Field::new(ename, DataType::Utf8, true));
                            let arr: StringArray = qr
                                .rows
                                .iter()
                                .map(|r| {
                                    let here = resolve_dep_ccy(e, vt, &r.ctx);
                                    value_text(&r.vals[ei], vt, here.as_deref())
                                })
                                .collect();
                            arrays.push(Arc::new(arr));
                        }
                        if money_as == ArrowMoneyMode::Triple && (ccy.is_some() || !unit.is_none()) {
                            fields.push(Field::new(format!("{ename}_unit"), DataType::Utf8, true));
                            let uarr: StringArray = qr
                                .rows
                                .iter()
                                .map(|r| {
                                    if r.vals[ei].is_blank() {
                                        None
                                    } else {
                                        let here = resolve_dep_ccy(e, vt, &r.ctx);
                                        unit_label(vt, here.as_deref())
                                    }
                                })
                                .collect();
                            arrays.push(Arc::new(uarr));
                        }
                    }
                }
                VT::Bool => {
                    fields.push(Field::new(ename, DataType::Boolean, true));
                    let arr: BooleanArray = qr
                        .rows
                        .iter()
                        .map(|r| match &r.vals[ei] {
                            Val::Bool(b) => Some(*b),
                            _ => None,
                        })
                        .collect();
                    arrays.push(Arc::new(arr));
                }
                VT::Date => {
                    fields.push(Field::new(ename, DataType::Date32, true));
                    let arr: Date32Array = qr
                        .rows
                        .iter()
                        .map(|r| match &r.vals[ei] {
                            Val::Date(d) => Some(epoch.days_until(d)),
                            _ => None,
                        })
                        .collect();
                    arrays.push(Arc::new(arr));
                }
                _ => {
                    fields.push(Field::new(ename, DataType::Utf8, true));
                    let arr: StringArray = qr
                        .rows
                        .iter()
                        .map(|r| match &r.vals[ei] {
                            Val::Blank => None,
                            v => Some(e.display_val(v)),
                        })
                        .collect();
                    arrays.push(Arc::new(arr));
                }
            }
        }

        let schema = Arc::new(Schema::new(fields));
        RecordBatch::try_new(schema, arrays).map_err(|e| Error::new(Code::Internal, format!("arrow batch: {e}")))
    }

    /// Return all detail rows of a completed operator run as an Arrow `RecordBatch`.
    /// Uniform numeric/monetary columns become exact `Decimal128(38, scale)`.
    pub fn run_arrow(&self, run_id: &str, columns: &[String]) -> Result<RecordBatch> {
        let rows = self.run_detail(run_id, 0, 10_000_000)?;
        let ncols = columns.len();
        if ncols == 0 {
            return Ok(RecordBatch::new_empty(Arc::new(Schema::empty())));
        }
        let mut fields: Vec<Field> = Vec::with_capacity(ncols);
        let mut arrays: Vec<ArrayRef> = Vec::with_capacity(ncols);

        for (ci, cname) in columns.iter().enumerate() {
            let cells: Vec<&J> = rows.iter().map(|r| r.as_array().and_then(|a| a.get(ci)).unwrap_or(&J::Null)).collect();

            // Check if all non-null cells are booleans.
            let any_non_null = cells.iter().any(|v| !v.is_null());
            if any_non_null && cells.iter().all(|v| v.is_null() || v.is_boolean()) {
                fields.push(Field::new(cname, DataType::Boolean, true));
                let arr: BooleanArray = cells.iter().map(|v| v.as_bool()).collect();
                arrays.push(Arc::new(arr));
                continue;
            }

            // Check if all non-null cells are exact canonical amounts with a uniform currency/unit.
            let mut decs: Vec<Option<Dec>> = Vec::with_capacity(cells.len());
            let mut unit_seen: Option<Option<String>> = None;
            let mut all_dec = any_non_null;
            for v in &cells {
                if v.is_null() {
                    decs.push(None);
                    continue;
                }
                let parsed = match v {
                    J::String(s) => parse_canonical_amount(s),
                    J::Number(n) => n.as_i64().map(|i| (Dec::from_i64(i), None)),
                    _ => None,
                };
                match parsed {
                    Some((d, u)) => {
                        match &unit_seen {
                            None => unit_seen = Some(u),
                            Some(prev) if prev != &u => {
                                all_dec = false;
                                break;
                            }
                            _ => {}
                        }
                        decs.push(Some(d));
                    }
                    None => {
                        all_dec = false;
                        break;
                    }
                }
            }

            if all_dec && let Some((scale, arr)) = build_decimal_array(&decs) {
                let mut field = Field::new(cname, DataType::Decimal128(38, scale as i8), true);
                if let Some(Some(u)) = unit_seen {
                    let mut meta = HashMap::new();
                    if u.len() == 3 && u.bytes().all(|b| b.is_ascii_uppercase()) {
                        meta.insert("ftern:currency".into(), u);
                    } else {
                        meta.insert("ftern:unit".into(), u);
                    }
                    field = field.with_metadata(meta);
                }
                fields.push(field);
                arrays.push(arr);
                continue;
            }

            // Default: exact Utf8 string column.
            fields.push(Field::new(cname, DataType::Utf8, true));
            let arr: StringArray = cells
                .iter()
                .map(|v| match v {
                    J::Null => None,
                    J::String(s) => Some(s.clone()),
                    other => Some(other.to_string()),
                })
                .collect();
            arrays.push(Arc::new(arr));
        }

        let schema = Arc::new(Schema::new(fields));
        RecordBatch::try_new(schema, arrays).map_err(|e| Error::new(Code::Internal, format!("arrow batch: {e}")))
    }

    /// Bulk-import Arrow record batches into a `staging.<table>` table (spec 14 §6, host only).
    /// Recorded in the audit log; never touches canonical `ftern*` tables.
    pub fn import_arrow(&mut self, into: &str, schema: &SchemaRef, batches: &[RecordBatch]) -> Result<usize> {
        self.writable()?;
        let (target, count) = self.store.import_arrow_staging(into, schema, batches)?;
        let hash = ftern_store::sha256_hex(&format!("{target}:{count}:{}", schema.fields().len()));
        self.store.audit(&self.actor, "import_arrow", &target, &hash)?;
        Ok(count)
    }
}
