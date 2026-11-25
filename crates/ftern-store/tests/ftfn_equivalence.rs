//! sql_pushdown_spec §10.3: every `ft_*` function, run through DuckDB (the hi/lo split, the
//! struct form, the macros, blanks and errors as values), equals `ftern_types::Dec` on random
//! operands, including the 38-digit reduction and overflow boundaries.

use duckdb::types::Value as DV;
use ftern_store::Store;
use ftern_types::{Dec, Rounding};

/// xorshift64*: deterministic, no dependency.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const MAX: i128 = 99_999_999_999_999_999_999_999_999_999_999_999_999;

/// A random operand: blank sometimes, otherwise a coefficient of 0..38 digits and a scale
/// of 0..38, with the boundaries over-represented.
fn operand(r: &mut Rng) -> Option<Dec> {
    match r.below(20) {
        0 => return None,
        1 => return Some(Dec::new(MAX, r.below(39) as u8).unwrap()),
        2 => return Some(Dec::new(-MAX, r.below(39) as u8).unwrap()),
        3 => return Some(Dec::new(0, r.below(39) as u8).unwrap()),
        _ => {}
    }
    let digits = r.below(39) as u32;
    let mut c: i128 = 0;
    for _ in 0..digits {
        c = c * 10 + r.below(10) as i128;
    }
    if r.below(2) == 0 {
        c = -c;
    }
    let scale = if r.below(4) == 0 { r.below(39) as u8 } else { r.below(19) as u8 };
    Some(Dec::new(c, scale).unwrap())
}

#[derive(Debug, PartialEq)]
enum Out {
    Blank,
    Err,
    Num(i128, u8),
}

fn out(r: ftern_types::Result<Dec>) -> Out {
    match r {
        Ok(d) => Out::Num(d.coef(), d.scale()),
        Err(_) => Out::Err,
    }
}

/// The native evaluator's rules (eval.rs `add`, `mul`, `div`, `safe_div`, comparisons).
fn native(op: &str, a: Option<Dec>, b: Option<Dec>) -> Out {
    match op {
        "add" | "sub" => match (a, b) {
            (None, None) => Out::Blank,
            (Some(x), None) => Out::Num(x.coef(), x.scale()),
            (None, Some(y)) => {
                let y = if op == "sub" { y.neg() } else { y };
                Out::Num(y.coef(), y.scale())
            }
            (Some(x), Some(y)) => out(if op == "sub" { x.sub(&y) } else { x.add(&y) }),
        },
        "mul" => match (a, b) {
            (Some(x), Some(y)) => out(x.mul(&y)),
            _ => Out::Blank,
        },
        "div" => match (a, b) {
            (Some(x), Some(y)) => out(x.div(&y)),
            _ => Out::Blank,
        },
        "safe_div" => match (a, b) {
            (Some(x), Some(y)) if !y.is_zero() => out(x.div(&y)),
            _ => Out::Blank,
        },
        "coalesce" => match a.or(b) {
            Some(x) => Out::Num(x.coef(), x.scale()),
            None => Out::Blank,
        },
        "round" => match a {
            Some(x) => out(x.round(2, Rounding::HalfAway)),
            None => Out::Blank,
        },
        "neg" => a.map(|x| Out::Num(x.neg().coef(), x.scale())).unwrap_or(Out::Blank),
        "lt" => match (a, b) {
            (Some(x), Some(y)) => Out::Num(i128::from(x < y), 0),
            _ => Out::Blank,
        },
        "eq" => match (a, b) {
            (Some(x), Some(y)) => Out::Num(i128::from(x == y), 0),
            _ => Out::Blank,
        },
        "sum3" => {
            // The ordered fold, with b as the middle and last terms.
            let mut acc: Option<Dec> = None;
            for v in [a, b, b] {
                acc = match (acc, v) {
                    (None, None) => None,
                    (Some(x), None) => Some(x),
                    (None, Some(y)) => Some(y),
                    (Some(x), Some(y)) => match x.add(&y) {
                        Ok(d) => Some(d),
                        Err(_) => return Out::Err,
                    },
                };
            }
            acc.map(|d| Out::Num(d.coef(), d.scale())).unwrap_or(Out::Blank)
        }
        _ => unreachable!(),
    }
}

fn sql(op: &str) -> &'static str {
    match op {
        "add" => "ft_add(a, b)",
        "sub" => "ft_sub(a, b)",
        "mul" => "ft_mul(a, b)",
        "div" => "ft_div(a, b)",
        "safe_div" => "ft_safe_div(a, b, ft_blank())",
        "coalesce" => "ft_coalesce(a, b)",
        "round" => "ft_round(a, 2::UTINYINT, 0::UTINYINT)",
        "neg" => "ft_neg(a)",
        "sum3" => "ft_sum_list(list_value(a, b, b))",
        _ => unreachable!(),
    }
}

fn dv(d: Option<Dec>) -> (DV, DV) {
    match d {
        Some(x) => (DV::HugeInt(x.coef()), DV::UTinyInt(x.scale())),
        None => (DV::Null, DV::Null),
    }
}

#[test]
fn functions_equal_dec() {
    let s = Store::memory().unwrap();
    ftern_store::ftfn::register(&s.conn).unwrap();
    s.conn
        .execute_batch("CREATE TABLE staging.ops (i BIGINT, ac HUGEINT, a_s UTINYINT, bc HUGEINT, b_s UTINYINT)")
        .unwrap();
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let n = 20_000;
    let mut rows = vec![];
    {
        let mut app = s.conn.appender_to_db("ops", "staging").unwrap();
        for i in 0..n {
            let a = operand(&mut r);
            let mut b = operand(&mut r);
            if i % 50 == 0 {
                b = Some(Dec::ZERO);
            }
            let (ac, a_s) = dv(a);
            let (bc, b_s) = dv(b);
            app.append_row(duckdb::params![i as i64, ac, a_s, bc, b_s]).unwrap();
            rows.push((a, b));
        }
        app.flush().unwrap();
    }
    for op in ["add", "sub", "mul", "div", "safe_div", "coalesce", "round", "neg", "sum3", "lt", "eq"] {
        let q = match op {
            "lt" | "eq" => format!(
                "SELECT i, ft_cmp(ft_v(ac, a_s), ft_v(bc, b_s), {}::UTINYINT) FROM staging.ops ORDER BY i",
                if op == "lt" { 2 } else { 0 }
            ),
            _ => format!(
                "SELECT i, ft_c(x)::VARCHAR, ft_s(x) FROM (SELECT i, {} AS x FROM (SELECT i, ft_v(ac, a_s) AS a, ft_v(bc, b_s) AS b FROM staging.ops)) ORDER BY i",
                sql(op)
            ),
        };
        let mut st = s.conn.prepare(&q).unwrap();
        let mut rs = st.query([]).unwrap();
        let mut seen = 0;
        while let Some(row) = rs.next().unwrap() {
            let i: i64 = row.get(0).unwrap();
            let (a, b) = rows[i as usize];
            let want = native(op, a, b);
            let got = if op == "lt" || op == "eq" {
                match row.get::<_, u8>(1).unwrap() {
                    3 => Out::Blank,
                    2 => Out::Err,
                    x => Out::Num(x as i128, 0),
                }
            } else {
                let c: Option<String> = row.get(1).unwrap();
                let sc: Option<u8> = row.get(2).unwrap();
                match (c, sc) {
                    (_, Some(255)) => Out::Err,
                    (Some(c), Some(sc)) => Out::Num(c.parse().unwrap(), sc),
                    _ => Out::Blank,
                }
            };
            assert_eq!(got, want, "{op}({a:?}, {b:?})");
            seen += 1;
        }
        assert_eq!(seen, n);
    }
}

/// A fused kernel (`ft_eval`) gives exactly what the single-operation functions give.
#[test]
fn kernels_equal_single_functions() {
    use ftern_engine::pushdown::compile::Instr;
    let s = Store::memory().unwrap();
    let progs = ftern_store::ftfn::Programs::default();
    ftern_store::ftfn::register_with(&s.conn, &progs).unwrap();
    s.conn
        .execute_batch("CREATE TABLE staging.ops (i BIGINT, ac HUGEINT, a_s UTINYINT, bc HUGEINT, b_s UTINYINT)")
        .unwrap();
    let mut r = Rng(0xD1B5_4A32_D192_ED03);
    {
        let mut app = s.conn.appender_to_db("ops", "staging").unwrap();
        for i in 0..20_000i64 {
            let (ac, a_s) = dv(operand(&mut r));
            let (bc, b_s) = dv(if i % 40 == 0 { Some(Dec::ZERO) } else { operand(&mut r) });
            app.append_row(duckdb::params![i, ac, a_s, bc, b_s]).unwrap();
        }
        app.flush().unwrap();
    }
    let cases: Vec<(Vec<Instr>, &str)> = vec![
        (vec![Instr::Arg(0), Instr::Arg(1), Instr::Add], "ft_add(a, b)"),
        (vec![Instr::Arg(0), Instr::Arg(1), Instr::Sub], "ft_sub(a, b)"),
        (vec![Instr::Arg(0), Instr::Arg(1), Instr::Mul], "ft_mul(a, b)"),
        (vec![Instr::Arg(0), Instr::Arg(1), Instr::Div], "ft_div(a, b)"),
        (
            vec![Instr::Arg(0), Instr::Arg(1), Instr::Blank, Instr::SafeDiv],
            "ft_safe_div(a, b, ft_blank())",
        ),
        (vec![Instr::Arg(0), Instr::Arg(1), Instr::Coalesce], "ft_coalesce(a, b)"),
        (vec![Instr::Arg(0), Instr::Round(2, 0)], "ft_round(a, 2::UTINYINT, 0::UTINYINT)"),
        (
            vec![Instr::Arg(0), Instr::Arg(1), Instr::Mul, Instr::Arg(0), Instr::Add, Instr::Round(4, 1)],
            "ft_round(ft_add(ft_mul(a, b), a), 4::UTINYINT, 1::UTINYINT)",
        ),
        (
            vec![Instr::Arg(0), Instr::Arg(1), Instr::Cmp(4), Instr::Arg(0), Instr::Arg(1), Instr::If(false)],
            "ft_if(ft_cmp(a, b, 4::UTINYINT), a, b, 0::UTINYINT)",
        ),
        (
            vec![Instr::Arg(0), Instr::IsBlank(false), Instr::Arg(1), Instr::Arg(0), Instr::If(true)],
            "ft_if(ft_isblank(a, 0::UTINYINT), b, a, 1::UTINYINT)",
        ),
        (
            vec![Instr::Arg(0), Instr::Arg(1), Instr::Arg(0), Instr::MinOf(3)],
            "ft_min_list(list_value(a, b, a))",
        ),
        (
            vec![Instr::Arg(0), Instr::Arg(1), Instr::Arg(1), Instr::Div, Instr::Guard(1)],
            "ft_guard(a, ft_div(b, b))",
        ),
    ];
    for (id, (prog, single)) in cases.iter().enumerate() {
        progs.write().unwrap().insert(id as u32, std::sync::Arc::new(prog.clone()));
        let q = format!(
            "SELECT count(*) FROM (SELECT ft_eval(ft_int({id}), a, b) AS x, {single} AS y FROM (SELECT ft_v(ac, a_s) AS a, ft_v(bc, b_s) AS b FROM staging.ops)) \
             WHERE ft_c(x) IS DISTINCT FROM ft_c(y) OR ft_s(x) IS DISTINCT FROM ft_s(y)"
        );
        let bad: i64 = s.conn.query_row(&q, [], |r| r.get(0)).unwrap();
        assert_eq!(bad, 0, "kernel {prog:?} differs from {single} on {bad} rows");
    }
}
