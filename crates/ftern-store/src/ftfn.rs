//! ftern's exact arithmetic as DuckDB scalar functions (sql_pushdown_spec §4).
//!
//! Each function is a thin adapter over `ftern_types::Dec`: the same code the native evaluator
//! calls, so a pushed-down node gets the same digits. They are `VArrowScalar` functions: they
//! see Arrow arrays, so this file has no FFI or raw-pointer code of its own.
//!
//! **Value form.** DuckDB's Arrow bridge does not carry HUGEINT, so inside a query a value is
//! `STRUCT(hi BIGINT, lo UBIGINT, s UTINYINT)`: the 128-bit coefficient split into its signed
//! high and unsigned low 64 bits, and the scale. Scale 254 is blank and scale 255 marks a
//! cell whose evaluation errors (spec §3.5): errors travel as values and never abort the
//! query, so the cell that errors first in the native order can be found afterwards. The
//! `ft_v` / `ft_c` / `ft_s` macros convert to and from the stored `(c HUGEINT, s UTINYINT)`
//! pair, where blank is SQL NULL.
//!
//! A value inside a query is never SQL NULL: DuckDB returns NULL for a NULL argument without
//! calling the function, which would break ftern's blank rules (blank + x = x).
//!
//! Conditions are `UTINYINT`: 0 false, 1 true, 2 error, 3 blank.

use duckdb::Connection;
use duckdb::arrow::array::{Array, ArrayRef, AsArray, Int64Array, ListArray, RecordBatch, StructArray, UInt8Array, UInt64Array};
use duckdb::arrow::buffer::NullBuffer;
use duckdb::arrow::datatypes::{DataType, Field, Fields, Int64Type, UInt8Type, UInt64Type};
use duckdb::vscalar::{ArrowFunctionSignature, VArrowScalar};
use ftern_engine::pushdown::compile::{Instr, Program};
use ftern_types::{Code, Dec, Error, Result, Rounding};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::RwLock;

/// The scale that marks an error value.
pub const ERR_SCALE: u8 = 255;
/// The scale that marks a blank value inside a query.
pub const BLANK_SCALE: u8 = 254;
/// The condition code for blank.
pub const BLANK_COND: u8 = 3;

/// One value as a function sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    Blank,
    Err,
    Num(Dec),
}

pub fn split(c: i128) -> (i64, u64) {
    ((c >> 64) as i64, c as u64)
}

pub fn join(hi: i64, lo: u64) -> i128 {
    ((hi as i128) << 64) | lo as i128
}

pub fn v_fields() -> Fields {
    Fields::from(vec![
        Field::new("hi", DataType::Int64, true),
        Field::new("lo", DataType::UInt64, true),
        Field::new("s", DataType::UInt8, true),
    ])
}

pub fn v_type() -> DataType {
    DataType::Struct(v_fields())
}

struct VCol<'a> {
    arr: &'a StructArray,
    hi: &'a Int64Array,
    lo: &'a UInt64Array,
    s: &'a UInt8Array,
}

type BoxErr = Box<dyn std::error::Error>;

impl<'a> VCol<'a> {
    fn new(a: &'a ArrayRef) -> std::result::Result<VCol<'a>, BoxErr> {
        let arr = a.as_struct_opt().ok_or("ftern value must be a struct")?;
        if arr.num_columns() != 3 {
            return Err("ftern value must have hi, lo, s".into());
        }
        Ok(VCol {
            arr,
            hi: arr.column(0).as_primitive_opt::<Int64Type>().ok_or("hi must be BIGINT")?,
            lo: arr.column(1).as_primitive_opt::<UInt64Type>().ok_or("lo must be UBIGINT")?,
            s: arr.column(2).as_primitive_opt::<UInt8Type>().ok_or("s must be UTINYINT")?,
        })
    }

    fn get(&self, i: usize) -> Cell {
        if self.arr.is_null(i) || self.s.is_null(i) {
            return Cell::Blank;
        }
        let s = self.s.value(i);
        if s == ERR_SCALE {
            return Cell::Err;
        }
        if s == BLANK_SCALE {
            return Cell::Blank;
        }
        if self.hi.is_null(i) || self.lo.is_null(i) {
            return Cell::Blank;
        }
        match Dec::new(join(self.hi.value(i), self.lo.value(i)), s) {
            Ok(d) => Cell::Num(d),
            Err(_) => Cell::Err,
        }
    }
}

/// Collects output values into a struct array.
struct VOut {
    hi: Vec<i64>,
    lo: Vec<u64>,
    s: Vec<u8>,
    valid: Vec<bool>,
}

impl VOut {
    fn new(n: usize) -> VOut {
        VOut {
            hi: Vec::with_capacity(n),
            lo: Vec::with_capacity(n),
            s: Vec::with_capacity(n),
            valid: Vec::with_capacity(n),
        }
    }
    fn push(&mut self, c: Cell) {
        match c {
            Cell::Blank => {
                self.hi.push(0);
                self.lo.push(0);
                self.s.push(BLANK_SCALE);
                self.valid.push(true);
            }
            Cell::Err => {
                self.hi.push(0);
                self.lo.push(0);
                self.s.push(ERR_SCALE);
                self.valid.push(true);
            }
            Cell::Num(d) => {
                let (h, l) = split(d.coef());
                self.hi.push(h);
                self.lo.push(l);
                self.s.push(d.scale());
                self.valid.push(true);
            }
        }
    }
    fn finish(self) -> std::result::Result<ArrayRef, BoxErr> {
        let cols: Vec<ArrayRef> = vec![
            Arc::new(Int64Array::from(self.hi)),
            Arc::new(UInt64Array::from(self.lo)),
            Arc::new(UInt8Array::from(self.s)),
        ];
        Ok(Arc::new(StructArray::try_new(v_fields(), cols, Some(NullBuffer::from(self.valid)))?))
    }
}

fn cols(input: &RecordBatch) -> std::result::Result<Vec<VCol<'_>>, BoxErr> {
    input.columns().iter().map(VCol::new).collect()
}

// ---------- the operations (each mirrors the native evaluator's rule) ----------

/// `+` / `-` (eval.rs `add`): blank acts as 0, blank + blank is blank.
pub fn add(a: Cell, b: Cell, sub: bool) -> Cell {
    match (a, b) {
        (Cell::Err, _) | (_, Cell::Err) => Cell::Err,
        (Cell::Blank, Cell::Blank) => Cell::Blank,
        (Cell::Num(x), Cell::Blank) => Cell::Num(x),
        (Cell::Blank, Cell::Num(y)) => Cell::Num(if sub { y.neg() } else { y }),
        (Cell::Num(x), Cell::Num(y)) => res(if sub { x.sub(&y) } else { x.add(&y) }),
    }
}

/// `*` propagates blank.
pub fn mul(a: Cell, b: Cell) -> Cell {
    match (a, b) {
        (Cell::Err, _) | (_, Cell::Err) => Cell::Err,
        (Cell::Num(x), Cell::Num(y)) => res(x.mul(&y)),
        _ => Cell::Blank,
    }
}

/// `/` propagates blank; division by zero errors.
pub fn div(a: Cell, b: Cell) -> Cell {
    match (a, b) {
        (Cell::Err, _) | (_, Cell::Err) => Cell::Err,
        (Cell::Num(x), Cell::Num(y)) => res(x.div(&y)),
        _ => Cell::Blank,
    }
}

/// `safe_div(a, b, else:)`: `a / b` unless b is zero or blank, then `else`.
pub fn safe_div(a: Cell, b: Cell, d: Cell) -> Cell {
    match (a, b) {
        (Cell::Err, _) | (_, Cell::Err) => Cell::Err,
        (_, Cell::Num(y)) if !y.is_zero() => div(a, b),
        _ => d,
    }
}

fn res(r: Result<Dec>) -> Cell {
    match r {
        Ok(d) => Cell::Num(d),
        Err(_) => Cell::Err,
    }
}

/// A comparison as a condition (0 false, 1 true, 2 error, None blank). `op`: 0 `==`, 1 `!=`,
/// 2 `<`, 3 `<=`, 4 `>`, 5 `>=`. Blank on either side is a blank condition (eval.rs `binary`).
pub fn cmp(a: Cell, b: Cell, op: u8) -> Option<u8> {
    use std::cmp::Ordering::*;
    match (a, b) {
        (Cell::Err, _) | (_, Cell::Err) => Some(2),
        (Cell::Num(x), Cell::Num(y)) => {
            let o = x.cmp(&y);
            Some(u8::from(match op {
                0 => o == Equal,
                1 => o != Equal,
                2 => o == Less,
                3 => o != Greater,
                4 => o == Greater,
                _ => o != Less,
            }))
        }
        _ => None,
    }
}

/// `and` with native short-circuit: false on the left wins over anything on the right.
pub fn and(x: Option<u8>, y: Option<u8>) -> Option<u8> {
    match (x, y) {
        (Some(0), _) => Some(0),
        (Some(2), _) | (_, Some(2)) => Some(2),
        (Some(1), Some(1)) => Some(1),
        (Some(1), Some(0)) => Some(0),
        _ => None,
    }
}

/// `or` with native short-circuit: true on the left wins.
pub fn or(x: Option<u8>, y: Option<u8>) -> Option<u8> {
    match (x, y) {
        (Some(1), _) => Some(1),
        (Some(2), _) | (_, Some(2)) => Some(2),
        (Some(0), Some(0)) => Some(0),
        (Some(0), Some(1)) => Some(1),
        _ => None,
    }
}

pub fn not(x: Option<u8>) -> Option<u8> {
    match x {
        Some(0) => Some(1),
        Some(1) => Some(0),
        Some(_) => Some(2),
        None => None,
    }
}

/// `if c then a else b` (one arm): an error or (unless lenient) blank condition errors.
pub fn if_(c: Option<u8>, a: Cell, b: Cell, lenient: bool) -> Cell {
    match c {
        Some(1) => a,
        Some(0) => b,
        None if lenient => b,
        _ => Cell::Err,
    }
}

/// `a ?? b`: `a` unless it is blank; an error in `a` errors.
pub fn coalesce(a: Cell, b: Cell) -> Cell {
    match a {
        Cell::Blank => b,
        x => x,
    }
}

/// `clamp(x, lo, hi)`: blank bounds are ignored; a blank `x` stays blank.
pub fn clamp(x: Cell, lo: Cell, hi: Cell) -> Cell {
    if [x, lo, hi].contains(&Cell::Err) {
        return Cell::Err;
    }
    let Cell::Num(mut r) = x else { return x };
    if let Cell::Num(l) = lo
        && r < l
    {
        r = l;
    }
    if let Cell::Num(h) = hi
        && r > h
    {
        r = h;
    }
    Cell::Num(r)
}

/// `percent_change(new, old)`: blank when either is blank or `old` is zero.
pub fn pct(a: Cell, b: Cell) -> Cell {
    match (a, b) {
        (Cell::Err, _) | (_, Cell::Err) => Cell::Err,
        (Cell::Num(x), Cell::Num(y)) if !y.is_zero() => res(x.sub(&y).and_then(|d| d.div(&y))),
        _ => Cell::Blank,
    }
}

/// `fx(x, ...)` once the rate is known (fx.rs `convert`): blank `x` is blank; a blank price
/// means the same currency (no conversion); otherwise `x × price`, rounded half-even.
pub fn fx(x: Cell, price: Cell, scale: u8) -> Cell {
    match (x, price) {
        (Cell::Err, _) => Cell::Err,
        (Cell::Blank, _) => Cell::Blank,
        (x, Cell::Blank) => x,
        (_, Cell::Err) => Cell::Err,
        (Cell::Num(a), Cell::Num(p)) => res(a.mul(&p).and_then(|d| d.round(scale, Rounding::HalfEven))),
    }
}

/// The accumulator `x_t = round(x_{t-1} ± f1_t ± f2_t …)` from `base`, in period order, the
/// terms of each period applied left to right as native does (06 §3 rule 2). `fs` holds `k`
/// terms per period; bit `i` of `signs` makes term `i` a subtraction.
pub fn accum(base: Cell, fs: &[Cell], k: usize, signs: u64, round: Option<(u8, Rounding)>) -> Vec<Cell> {
    let mut state = base;
    let mut out = vec![];
    if k == 0 {
        return out;
    }
    for step in fs.chunks(k) {
        for (i, f) in step.iter().enumerate() {
            state = add(state, *f, signs & (1 << i) != 0);
        }
        if let (Cell::Num(d), Some((sc, m))) = (state, round) {
            state = res(d.round(sc, m));
        }
        out.push(state);
    }
    out
}

/// Fold a list in order with `+` (eval.rs `sum_vals`): blank values are skipped by the blank
/// rule, an all-blank list is blank, and an error anywhere errors.
pub fn sum_list(vals: impl Iterator<Item = Cell>) -> Cell {
    let mut acc = Cell::Blank;
    for v in vals {
        acc = add(acc, v, false);
        if acc == Cell::Err {
            return Cell::Err;
        }
    }
    acc
}

/// `min` / `max` over non-blank values in order: the first best value wins ties.
pub fn best_list(vals: impl Iterator<Item = Cell>, max: bool) -> Cell {
    let mut best: Option<Dec> = None;
    for v in vals {
        match v {
            Cell::Err => return Cell::Err,
            Cell::Blank => {}
            Cell::Num(x) => {
                best = Some(match best {
                    None => x,
                    Some(b) if (max && x > b) || (!max && x < b) => x,
                    Some(b) => b,
                })
            }
        }
    }
    best.map(Cell::Num).unwrap_or(Cell::Blank)
}

// ---------- DuckDB registration ----------

macro_rules! binary_fn {
    ($t:ident, $f:expr) => {
        pub struct $t;
        impl VArrowScalar for $t {
            type State = ();
            fn invoke(_: &(), input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
                let c = cols(&input)?;
                let n = input.num_rows();
                let mut out = VOut::new(n);
                for i in 0..n {
                    out.push($f(c[0].get(i), c[1].get(i)));
                }
                out.finish()
            }
            fn signatures() -> Vec<ArrowFunctionSignature> {
                vec![ArrowFunctionSignature::exact(vec![v_type(), v_type()], v_type())]
            }
        }
    };
}

binary_fn!(FtAdd, |a, b| add(a, b, false));
binary_fn!(FtSub, |a, b| add(a, b, true));
binary_fn!(FtMul, mul);
binary_fn!(FtDiv, div);

pub struct FtSafeDiv;
impl VArrowScalar for FtSafeDiv {
    type State = ();
    fn invoke(_: &(), input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
        let c = cols(&input)?;
        let n = input.num_rows();
        let mut out = VOut::new(n);
        for i in 0..n {
            out.push(safe_div(c[0].get(i), c[1].get(i), c[2].get(i)));
        }
        out.finish()
    }
    fn signatures() -> Vec<ArrowFunctionSignature> {
        vec![ArrowFunctionSignature::exact(vec![v_type(), v_type(), v_type()], v_type())]
    }
}

macro_rules! unary_fn {
    ($t:ident, $f:expr) => {
        pub struct $t;
        impl VArrowScalar for $t {
            type State = ();
            fn invoke(_: &(), input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
                let c = cols(&input)?;
                let n = input.num_rows();
                let mut out = VOut::new(n);
                for i in 0..n {
                    out.push(match c[0].get(i) {
                        Cell::Num(d) => $f(d),
                        other => other,
                    });
                }
                out.finish()
            }
            fn signatures() -> Vec<ArrowFunctionSignature> {
                vec![ArrowFunctionSignature::exact(vec![v_type()], v_type())]
            }
        }
    };
}

unary_fn!(FtNeg, |d: Dec| Cell::Num(d.neg()));
unary_fn!(FtAbs, |d: Dec| Cell::Num(d.abs()));
unary_fn!(FtSign, |d: Dec| Cell::Num(Dec::from_i64(d.signum() as i64)));
unary_fn!(FtFloor, |d: Dec| res(d.round(0, Rounding::Floor)));
unary_fn!(FtCeiling, |d: Dec| res(d.round(0, Rounding::Ceiling)));
unary_fn!(FtTrunc, |d: Dec| res(d.round(0, Rounding::Down)));

/// Rounding modes by index: the compiler's table, so the two cannot drift.
pub use ftern_engine::pushdown::compile::ROUNDING_ORDER as ROUNDING_MODES;

/// `ft_round(v, scale UTINYINT, mode UTINYINT)`; the mode is an index into `ROUNDING_MODES`.
pub struct FtRound;
impl VArrowScalar for FtRound {
    type State = ();
    fn invoke(_: &(), input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
        let v = VCol::new(input.column(0))?;
        let scale = input.column(1).as_primitive_opt::<UInt8Type>().ok_or("scale must be UTINYINT")?;
        let mode = input.column(2).as_primitive_opt::<UInt8Type>().ok_or("mode must be UTINYINT")?;
        let n = input.num_rows();
        let mut out = VOut::new(n);
        for i in 0..n {
            let m = ROUNDING_MODES.get(mode.value(i) as usize).copied().ok_or("bad rounding mode")?;
            out.push(match v.get(i) {
                Cell::Num(d) => res(d.round(scale.value(i), m)),
                other => other,
            });
        }
        out.finish()
    }
    fn signatures() -> Vec<ArrowFunctionSignature> {
        vec![ArrowFunctionSignature::exact(vec![v_type(), DataType::UInt8, DataType::UInt8], v_type())]
    }
}

fn u8col(a: &ArrayRef) -> std::result::Result<&UInt8Array, BoxErr> {
    a.as_primitive_opt::<UInt8Type>().ok_or_else(|| "expected UTINYINT".into())
}

fn opt_u8(a: &UInt8Array, i: usize) -> Option<u8> {
    if a.is_null(i) || a.value(i) == BLANK_COND { None } else { Some(a.value(i)) }
}

fn cond_out(v: Vec<Option<u8>>) -> ArrayRef {
    Arc::new(UInt8Array::from(v.into_iter().map(|c| c.unwrap_or(BLANK_COND)).collect::<Vec<u8>>()))
}

/// `ft_cmp(a, b, op UTINYINT) -> UTINYINT` condition.
pub struct FtCmp;
impl VArrowScalar for FtCmp {
    type State = ();
    fn invoke(_: &(), input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
        let a = VCol::new(input.column(0))?;
        let b = VCol::new(input.column(1))?;
        let op = u8col(input.column(2))?;
        Ok(cond_out((0..input.num_rows()).map(|i| cmp(a.get(i), b.get(i), op.value(i))).collect()))
    }
    fn signatures() -> Vec<ArrowFunctionSignature> {
        vec![ArrowFunctionSignature::exact(vec![v_type(), v_type(), DataType::UInt8], DataType::UInt8)]
    }
}

macro_rules! cond2_fn {
    ($t:ident, $f:expr) => {
        pub struct $t;
        impl VArrowScalar for $t {
            type State = ();
            fn invoke(_: &(), input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
                let x = u8col(input.column(0))?;
                let y = u8col(input.column(1))?;
                Ok(cond_out((0..input.num_rows()).map(|i| $f(opt_u8(x, i), opt_u8(y, i))).collect()))
            }
            fn signatures() -> Vec<ArrowFunctionSignature> {
                vec![ArrowFunctionSignature::exact(vec![DataType::UInt8, DataType::UInt8], DataType::UInt8)]
            }
        }
    };
}
cond2_fn!(FtAnd, and);
cond2_fn!(FtOr, or);

pub struct FtNot;
impl VArrowScalar for FtNot {
    type State = ();
    fn invoke(_: &(), input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
        let x = u8col(input.column(0))?;
        Ok(cond_out((0..input.num_rows()).map(|i| not(opt_u8(x, i))).collect()))
    }
    fn signatures() -> Vec<ArrowFunctionSignature> {
        vec![ArrowFunctionSignature::exact(vec![DataType::UInt8], DataType::UInt8)]
    }
}

/// `ft_isblank(v, not UTINYINT) -> UTINYINT`.
pub struct FtIsBlank;
impl VArrowScalar for FtIsBlank {
    type State = ();
    fn invoke(_: &(), input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
        let v = VCol::new(input.column(0))?;
        let neg = u8col(input.column(1))?;
        Ok(cond_out(
            (0..input.num_rows())
                .map(|i| match v.get(i) {
                    Cell::Err => Some(2),
                    c => Some(u8::from((c == Cell::Blank) != (neg.value(i) != 0))),
                })
                .collect(),
        ))
    }
    fn signatures() -> Vec<ArrowFunctionSignature> {
        vec![ArrowFunctionSignature::exact(vec![v_type(), DataType::UInt8], DataType::UInt8)]
    }
}

/// `ft_if(c UTINYINT, a, b, lenient UTINYINT)`.
pub struct FtIf;
impl VArrowScalar for FtIf {
    type State = ();
    fn invoke(_: &(), input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
        let c = u8col(input.column(0))?;
        let a = VCol::new(input.column(1))?;
        let b = VCol::new(input.column(2))?;
        let l = u8col(input.column(3))?;
        let n = input.num_rows();
        let mut out = VOut::new(n);
        for i in 0..n {
            out.push(if_(opt_u8(c, i), a.get(i), b.get(i), l.value(i) != 0));
        }
        out.finish()
    }
    fn signatures() -> Vec<ArrowFunctionSignature> {
        vec![ArrowFunctionSignature::exact(
            vec![DataType::UInt8, v_type(), v_type(), DataType::UInt8],
            v_type(),
        )]
    }
}

binary_fn!(FtCoalesce, coalesce);
binary_fn!(FtPct, pct);

pub struct FtClamp;
impl VArrowScalar for FtClamp {
    type State = ();
    fn invoke(_: &(), input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
        let c = cols(&input)?;
        let n = input.num_rows();
        let mut out = VOut::new(n);
        for i in 0..n {
            out.push(clamp(c[0].get(i), c[1].get(i), c[2].get(i)));
        }
        out.finish()
    }
    fn signatures() -> Vec<ArrowFunctionSignature> {
        vec![ArrowFunctionSignature::exact(vec![v_type(), v_type(), v_type()], v_type())]
    }
}

/// `ft_guard(b1, ..., body)`: the body, unless an earlier value (a `let` binding) errors.
pub struct FtGuard;
impl VArrowScalar for FtGuard {
    type State = ();
    fn invoke(_: &(), input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
        let c = cols(&input)?;
        let n = input.num_rows();
        let mut out = VOut::new(n);
        for i in 0..n {
            let last = c.len() - 1;
            out.push(if c[..last].iter().any(|x| x.get(i) == Cell::Err) {
                Cell::Err
            } else {
                c[last].get(i)
            });
        }
        out.finish()
    }
    fn signatures() -> Vec<ArrowFunctionSignature> {
        vec![ArrowFunctionSignature::variadic(v_type(), v_type())]
    }
}

/// `ft_fx(x, price, scale UTINYINT)`.
pub struct FtFx;
impl VArrowScalar for FtFx {
    type State = ();
    fn invoke(_: &(), input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
        let x = VCol::new(input.column(0))?;
        let p = VCol::new(input.column(1))?;
        let sc = u8col(input.column(2))?;
        let n = input.num_rows();
        let mut out = VOut::new(n);
        for i in 0..n {
            out.push(fx(x.get(i), p.get(i), sc.value(i)));
        }
        out.finish()
    }
    fn signatures() -> Vec<ArrowFunctionSignature> {
        vec![ArrowFunctionSignature::exact(vec![v_type(), v_type(), DataType::UInt8], v_type())]
    }
}

fn v_list_type() -> DataType {
    DataType::List(Arc::new(Field::new("l", v_type(), true)))
}

/// `ft_accum(base, list, k UTINYINT, signs UBIGINT, round_scale UTINYINT (255 = none), mode UTINYINT)`.
pub struct FtAccum;
impl VArrowScalar for FtAccum {
    type State = ();
    fn invoke(_: &(), input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
        let base = VCol::new(input.column(0))?;
        let list: &ListArray = input.column(1).as_list_opt::<i32>().ok_or("expected a list of ftern values")?;
        let values = list.values().clone();
        let vc = VCol::new(&values)?;
        let k = u8col(input.column(2))?;
        let signs = input.column(3).as_primitive_opt::<UInt64Type>().ok_or("signs must be UBIGINT")?;
        let rs = u8col(input.column(4))?;
        let rm = u8col(input.column(5))?;
        let n = input.num_rows();
        let mut out = VOut::new(0);
        let mut offsets: Vec<i32> = vec![0];
        let mut valid = vec![];
        for i in 0..n {
            if list.is_null(i) {
                offsets.push(*offsets.last().expect("offset"));
                valid.push(false);
                continue;
            }
            let (a, b) = (list.value_offsets()[i] as usize, list.value_offsets()[i + 1] as usize);
            let round = if rs.value(i) == ERR_SCALE {
                None
            } else {
                Some((rs.value(i), ROUNDING_MODES.get(rm.value(i) as usize).copied().ok_or("bad rounding mode")?))
            };
            let fs: Vec<Cell> = (a..b).map(|j| vc.get(j)).collect();
            let seq = accum(base.get(i), &fs, k.value(i) as usize, signs.value(i), round);
            for c in &seq {
                out.push(*c);
            }
            offsets.push(offsets.last().expect("offset") + seq.len() as i32);
            valid.push(true);
        }
        let vals = out.finish()?;
        let field = Arc::new(Field::new("l", v_type(), true));
        Ok(Arc::new(ListArray::try_new(
            field,
            duckdb::arrow::buffer::OffsetBuffer::new(offsets.into()),
            vals,
            Some(NullBuffer::from(valid)),
        )?))
    }
    fn signatures() -> Vec<ArrowFunctionSignature> {
        vec![ArrowFunctionSignature::exact(
            vec![v_type(), v_list_type(), DataType::UInt8, DataType::UInt64, DataType::UInt8, DataType::UInt8],
            v_list_type(),
        )]
    }
}

/// The kernels `ft_eval` runs, by id: shared between the backend (which loads them) and the
/// registered function's state.
pub type Programs = Arc<RwLock<HashMap<u32, Arc<Program>>>>;

#[derive(Clone, Copy)]
enum Slot {
    V(Cell),
    C(Option<u8>),
}

fn cond_of(c: Cell) -> Option<u8> {
    // A condition operand travels as `ft_cv(c)`: the code in `lo`, read back exactly.
    match c {
        Cell::Num(d) => match d.coef() {
            0 => Some(0),
            1 => Some(1),
            2 => Some(2),
            _ => None,
        },
        Cell::Blank => None,
        Cell::Err => Some(2),
    }
}

/// Run one kernel over one row. Each instruction is the same function the single-operation
/// UDFs call, so fusing changes no digit.
fn run(prog: &Program, args: &[VCol], i: usize, st: &mut Vec<Slot>) -> std::result::Result<Slot, BoxErr> {
    st.clear();
    let v = |s: Option<Slot>| -> std::result::Result<Cell, BoxErr> {
        match s {
            Some(Slot::V(c)) => Ok(c),
            _ => Err("ft_eval: expected a value".into()),
        }
    };
    let c = |s: Option<Slot>| -> std::result::Result<Option<u8>, BoxErr> {
        match s {
            Some(Slot::C(c)) => Ok(c),
            _ => Err("ft_eval: expected a condition".into()),
        }
    };
    for ins in prog.iter() {
        let out = match ins {
            Instr::Arg(j) => Slot::V(args.get(*j as usize).ok_or("ft_eval: operand")?.get(i)),
            Instr::CArg(j) => Slot::C(cond_of(args.get(*j as usize).ok_or("ft_eval: operand")?.get(i))),
            Instr::Lit(d) => Slot::V(Cell::Num(*d)),
            Instr::Blank => Slot::V(Cell::Blank),
            Instr::CLit(b) => Slot::C(Some(*b)),
            Instr::Add | Instr::Sub | Instr::Mul | Instr::Div | Instr::Coalesce | Instr::Pct => {
                let b = v(st.pop())?;
                let a = v(st.pop())?;
                Slot::V(match ins {
                    Instr::Add => add(a, b, false),
                    Instr::Sub => add(a, b, true),
                    Instr::Mul => mul(a, b),
                    Instr::Div => div(a, b),
                    Instr::Coalesce => coalesce(a, b),
                    _ => pct(a, b),
                })
            }
            Instr::SafeDiv | Instr::Clamp => {
                let d = v(st.pop())?;
                let b = v(st.pop())?;
                let a = v(st.pop())?;
                Slot::V(if matches!(ins, Instr::SafeDiv) { safe_div(a, b, d) } else { clamp(a, b, d) })
            }
            Instr::Neg | Instr::Abs | Instr::Sign | Instr::Floor | Instr::Ceiling | Instr::Trunc => {
                let a = v(st.pop())?;
                Slot::V(match a {
                    Cell::Num(d) => match ins {
                        Instr::Neg => Cell::Num(d.neg()),
                        Instr::Abs => Cell::Num(d.abs()),
                        Instr::Sign => Cell::Num(Dec::from_i64(d.signum() as i64)),
                        Instr::Floor => res(d.round(0, Rounding::Floor)),
                        Instr::Ceiling => res(d.round(0, Rounding::Ceiling)),
                        _ => res(d.round(0, Rounding::Down)),
                    },
                    other => other,
                })
            }
            Instr::Round(sc, m) => {
                let a = v(st.pop())?;
                let mode = ROUNDING_MODES.get(*m as usize).copied().ok_or("bad rounding mode")?;
                Slot::V(match a {
                    Cell::Num(d) => res(d.round(*sc, mode)),
                    other => other,
                })
            }
            Instr::Fx(sc) => {
                let p = v(st.pop())?;
                let a = v(st.pop())?;
                Slot::V(fx(a, p, *sc))
            }
            Instr::Cmp(op) => {
                let b = v(st.pop())?;
                let a = v(st.pop())?;
                Slot::C(cmp(a, b, *op))
            }
            Instr::And | Instr::Or => {
                let y = c(st.pop())?;
                let x = c(st.pop())?;
                Slot::C(if matches!(ins, Instr::And) { and(x, y) } else { or(x, y) })
            }
            Instr::Not => Slot::C(not(c(st.pop())?)),
            Instr::IsBlank(neg) => {
                let a = v(st.pop())?;
                Slot::C(match a {
                    Cell::Err => Some(2),
                    x => Some(u8::from((x == Cell::Blank) != *neg)),
                })
            }
            Instr::If(lenient) => {
                let b = v(st.pop())?;
                let a = v(st.pop())?;
                let k = c(st.pop())?;
                Slot::V(if_(k, a, b, *lenient))
            }
            Instr::Guard(n) => {
                let body = v(st.pop())?;
                let mut err = false;
                for _ in 0..*n {
                    err |= v(st.pop())? == Cell::Err;
                }
                Slot::V(if err { Cell::Err } else { body })
            }
            Instr::MinOf(n) | Instr::MaxOf(n) => {
                let k = *n as usize;
                if st.len() < k {
                    return Err("ft_eval: stack".into());
                }
                let vals: Vec<Cell> = st
                    .drain(st.len() - k..)
                    .map(|s| match s {
                        Slot::V(c) => c,
                        Slot::C(_) => Cell::Err,
                    })
                    .collect();
                Slot::V(best_list(vals.into_iter(), matches!(ins, Instr::MaxOf(_))))
            }
        };
        st.push(out);
    }
    match st.pop() {
        Some(s) if st.is_empty() => Ok(s),
        _ => Err("ft_eval: malformed program".into()),
    }
}

fn eval_batch(progs: &Programs, input: &RecordBatch, cond: bool) -> std::result::Result<ArrayRef, BoxErr> {
    let all = cols(input)?;
    let (id_col, args) = all.split_first().ok_or("ft_eval needs a program")?;
    let n = input.num_rows();
    let reg = progs.read().map_err(|_| "ft_eval: registry poisoned")?;
    let mut cur: Option<(u32, Arc<Program>)> = None;
    let mut st = Vec::with_capacity(16);
    let mut out = VOut::new(if cond { 0 } else { n });
    let mut codes = Vec::with_capacity(if cond { n } else { 0 });
    for i in 0..n {
        let id = match id_col.get(i) {
            Cell::Num(d) => d.coef() as u32,
            _ => return Err("ft_eval: bad program id".into()),
        };
        let prog = match &cur {
            Some((k, p)) if *k == id => p.clone(),
            _ => {
                let p = reg.get(&id).cloned().ok_or("ft_eval: unknown program")?;
                cur = Some((id, p.clone()));
                p
            }
        };
        match run(&prog, args, i, &mut st)? {
            Slot::V(c) if !cond => out.push(c),
            Slot::C(c) if cond => codes.push(c.unwrap_or(BLANK_COND)),
            _ => return Err("ft_eval: result of the wrong kind".into()),
        }
    }
    if cond { Ok(Arc::new(UInt8Array::from(codes))) } else { out.finish() }
}

/// `ft_eval(ft_int(id), operands...)`: a fused pointwise kernel returning a value.
pub struct FtEval;
impl VArrowScalar for FtEval {
    type State = Programs;
    fn invoke(state: &Programs, input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
        eval_batch(state, &input, false)
    }
    fn signatures() -> Vec<ArrowFunctionSignature> {
        vec![ArrowFunctionSignature::variadic(v_type(), v_type())]
    }
}

/// `ft_evalc(ft_int(id), operands...)`: a fused kernel returning a condition.
pub struct FtEvalC;
impl VArrowScalar for FtEvalC {
    type State = Programs;
    fn invoke(state: &Programs, input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
        eval_batch(state, &input, true)
    }
    fn signatures() -> Vec<ArrowFunctionSignature> {
        vec![ArrowFunctionSignature::variadic(v_type(), DataType::UInt8)]
    }
}

fn list_fn(input: &RecordBatch, f: impl Fn(&mut dyn Iterator<Item = Cell>) -> Cell) -> std::result::Result<ArrayRef, BoxErr> {
    let list: &ListArray = input.column(0).as_list_opt::<i32>().ok_or("expected a list of ftern values")?;
    let values = list.values().clone();
    let vc = VCol::new(&values)?;
    let n = input.num_rows();
    let mut out = VOut::new(n);
    for i in 0..n {
        if list.is_null(i) {
            out.push(Cell::Blank);
            continue;
        }
        let (a, b) = (list.value_offsets()[i] as usize, list.value_offsets()[i + 1] as usize);
        let mut it = (a..b).map(|j| vc.get(j));
        out.push(f(&mut it));
    }
    out.finish()
}

fn list_sig() -> Vec<ArrowFunctionSignature> {
    vec![ArrowFunctionSignature::exact(
        vec![DataType::List(Arc::new(Field::new("l", v_type(), true)))],
        v_type(),
    )]
}

/// `ft_sum_list(list)`: the native fold, for groups whose fast integer sum could leave 38
/// digits (the order then matters, so the list is built in native iteration order).
pub struct FtSumList;
impl VArrowScalar for FtSumList {
    type State = ();
    fn invoke(_: &(), input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
        list_fn(&input, |it| sum_list(it))
    }
    fn signatures() -> Vec<ArrowFunctionSignature> {
        list_sig()
    }
}

pub struct FtMinList;
impl VArrowScalar for FtMinList {
    type State = ();
    fn invoke(_: &(), input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
        list_fn(&input, |it| best_list(it, false))
    }
    fn signatures() -> Vec<ArrowFunctionSignature> {
        list_sig()
    }
}

pub struct FtMaxList;
impl VArrowScalar for FtMaxList {
    type State = ();
    fn invoke(_: &(), input: RecordBatch) -> std::result::Result<ArrayRef, BoxErr> {
        list_fn(&input, |it| best_list(it, true))
    }
    fn signatures() -> Vec<ArrowFunctionSignature> {
        list_sig()
    }
}

/// Macros that convert between the stored pair and the in-query struct. Constant text.
const MACROS: &str = r#"
CREATE OR REPLACE TEMP MACRO ft_v(c, s) AS CASE
  WHEN s IS NULL OR s = 254 THEN struct_pack(hi := 0::BIGINT, lo := 0::UBIGINT, s := 254::UTINYINT)
  WHEN s = 255 THEN struct_pack(hi := 0::BIGINT, lo := 0::UBIGINT, s := 255::UTINYINT)
  ELSE struct_pack(hi := (c::HUGEINT >> 64)::BIGINT, lo := (c::HUGEINT & 18446744073709551615::HUGEINT)::UBIGINT, s := s::UTINYINT) END;
CREATE OR REPLACE TEMP MACRO ft_hl(h, l, s) AS CASE
  WHEN s IS NULL OR s = 254 THEN struct_pack(hi := 0::BIGINT, lo := 0::UBIGINT, s := 254::UTINYINT)
  WHEN s = 255 THEN struct_pack(hi := 0::BIGINT, lo := 0::UBIGINT, s := 255::UTINYINT)
  ELSE struct_pack(hi := h::BIGINT, lo := l::UBIGINT, s := s::UTINYINT) END;
CREATE OR REPLACE TEMP MACRO ft_c(v) AS CASE
  WHEN v IS NULL OR v.s >= 254 THEN NULL
  ELSE v.hi::HUGEINT * 18446744073709551616::HUGEINT + v.lo::HUGEINT END;
CREATE OR REPLACE TEMP MACRO ft_s(v) AS CASE WHEN v IS NULL OR v.s = 254 THEN NULL ELSE v.s END;
CREATE OR REPLACE TEMP MACRO ft_err() AS struct_pack(hi := 0::BIGINT, lo := 0::UBIGINT, s := 255::UTINYINT);
CREATE OR REPLACE TEMP MACRO ft_blank() AS struct_pack(hi := 0::BIGINT, lo := 0::UBIGINT, s := 254::UTINYINT);
CREATE OR REPLACE TEMP MACRO ft_iserr(v) AS coalesce(v.s = 255, false);
CREATE OR REPLACE TEMP MACRO ft_isval(v) AS coalesce(v.s < 254, false);
CREATE OR REPLACE TEMP MACRO ft_lit(h, l, s) AS struct_pack(hi := h::BIGINT, lo := l::UBIGINT, s := s::UTINYINT);
CREATE OR REPLACE TEMP MACRO ft_int(i) AS ft_v(i::HUGEINT, 0::UTINYINT);
CREATE OR REPLACE TEMP MACRO ft_cv(c) AS struct_pack(hi := 0::BIGINT, lo := c::UBIGINT, s := 0::UTINYINT);
"#;

fn reg(e: duckdb::Error) -> Error {
    Error::new(Code::Internal, format!("registering ftern SQL functions: {e}"))
}

/// Register the function library and macros on a connection, with an empty kernel
/// registry. Use [`register_with`] to share the registry with a backend.
pub fn register(conn: &Connection) -> Result<()> {
    register_with(conn, &Programs::default())
}

/// Register the function library, the macros, and `ft_eval` over a kernel registry.
pub fn register_with(conn: &Connection, progs: &Programs) -> Result<()> {
    conn.register_scalar_function_with_state::<FtEval>("ft_eval", progs).map_err(reg)?;
    conn.register_scalar_function_with_state::<FtEvalC>("ft_evalc", progs).map_err(reg)?;
    conn.register_scalar_function::<FtAdd>("ft_add").map_err(reg)?;
    conn.register_scalar_function::<FtSub>("ft_sub").map_err(reg)?;
    conn.register_scalar_function::<FtMul>("ft_mul").map_err(reg)?;
    conn.register_scalar_function::<FtDiv>("ft_div").map_err(reg)?;
    conn.register_scalar_function::<FtSafeDiv>("ft_safe_div").map_err(reg)?;
    conn.register_scalar_function::<FtNeg>("ft_neg").map_err(reg)?;
    conn.register_scalar_function::<FtAbs>("ft_abs").map_err(reg)?;
    conn.register_scalar_function::<FtSign>("ft_sign").map_err(reg)?;
    conn.register_scalar_function::<FtFloor>("ft_floor").map_err(reg)?;
    conn.register_scalar_function::<FtCeiling>("ft_ceiling").map_err(reg)?;
    conn.register_scalar_function::<FtTrunc>("ft_trunc").map_err(reg)?;
    conn.register_scalar_function::<FtRound>("ft_round").map_err(reg)?;
    conn.register_scalar_function::<FtCmp>("ft_cmp").map_err(reg)?;
    conn.register_scalar_function::<FtSumList>("ft_sum_list").map_err(reg)?;
    conn.register_scalar_function::<FtMinList>("ft_min_list").map_err(reg)?;
    conn.register_scalar_function::<FtMaxList>("ft_max_list").map_err(reg)?;
    conn.register_scalar_function::<FtAnd>("ft_and").map_err(reg)?;
    conn.register_scalar_function::<FtOr>("ft_or").map_err(reg)?;
    conn.register_scalar_function::<FtNot>("ft_not").map_err(reg)?;
    conn.register_scalar_function::<FtIsBlank>("ft_isblank").map_err(reg)?;
    conn.register_scalar_function::<FtIf>("ft_if").map_err(reg)?;
    conn.register_scalar_function::<FtCoalesce>("ft_coalesce").map_err(reg)?;
    conn.register_scalar_function::<FtPct>("ft_pct").map_err(reg)?;
    conn.register_scalar_function::<FtClamp>("ft_clamp").map_err(reg)?;
    conn.register_scalar_function::<FtGuard>("ft_guard").map_err(reg)?;
    conn.register_scalar_function::<FtFx>("ft_fx").map_err(reg)?;
    conn.register_scalar_function::<FtAccum>("ft_accum").map_err(reg)?;
    conn.execute_batch(MACROS).map_err(reg)?;
    Ok(())
}
