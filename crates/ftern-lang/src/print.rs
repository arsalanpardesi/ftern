//! Canonical text of expressions (used by explain, errors and `fmt`).

use crate::ast::*;

fn prec(op: BinOp) -> u8 {
    match op {
        BinOp::Or => 1,
        BinOp::And => 2,
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => 3,
        BinOp::Coalesce => 4,
        BinOp::Add | BinOp::Sub => 5,
        BinOp::Mul | BinOp::Div => 6,
        BinOp::Pow => 7,
    }
}

fn op_text(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Pow => "^",
        BinOp::Coalesce => "??",
        BinOp::Eq => "=",
        BinOp::Ne => "!=",
        BinOp::Lt => "<",
        BinOp::Le => "<=",
        BinOp::Gt => ">",
        BinOp::Ge => ">=",
        BinOp::And => "and",
        BinOp::Or => "or",
    }
}

fn name(n: &str) -> String {
    if n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !n.is_empty() && !n.starts_with(|c: char| c.is_ascii_digit()) {
        n.to_string()
    } else {
        format!("`{n}`")
    }
}

fn dims(ds: &[DimRef]) -> String {
    ds.iter()
        .map(|d| {
            let mut s = name(&d.dim);
            if let Some(v) = &d.via {
                s.push_str(&format!(" via {v}"));
            }
            if let Some(l) = &d.level {
                s.push('.');
                s.push_str(&name(l));
            }
            s
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn expr_text(e: &Expr) -> String {
    text(e, 0)
}

fn text(e: &Expr, parent: u8) -> String {
    match &*e.kind {
        ExprKind::Num(d) => d.to_string(),
        ExprKind::Percent(d) => {
            let p = d.mul(&ftern_types::Dec::from_i64(100)).map(|x| x.normalized().to_string()).unwrap_or_default();
            format!("{p}%")
        }
        ExprKind::Money(d, c, per) => {
            if per.is_none() {
                format!("{d} {c}")
            } else {
                format!("{d} {c}/{}", per.denominator().join("/"))
            }
        }
        ExprKind::Qty(d, u) => format!("{d} {u}"),
        ExprKind::Str(s) => format!("{s:?}"),
        ExprKind::Bool(b) => b.to_string(),
        ExprKind::Blank => "blank".into(),
        ExprKind::Date(s) => s.clone(),
        ExprKind::TimeLit(t) => format!("@{t}"),
        ExprKind::DayCount(s) => s.clone(),
        ExprKind::Interval(d, u) => format!("{d} {u}"),
        ExprKind::MemberLit { dim, key } => format!("{dim}.{key:?}"),
        ExprKind::Ref(n) => name(n),
        ExprKind::Attr(b, n) => format!("{}.{}", text(b, 9), name(n)),
        ExprKind::Neg(x) => format!("-{}", text(x, 8)),
        ExprKind::Not(x) => format!("not {}", text(x, 8)),
        ExprKind::Bin(op, a, b) => {
            let p = prec(*op);
            let s = format!("{} {} {}", text(a, p), op_text(*op), text(b, p + 1));
            if p < parent { format!("({s})") } else { s }
        }
        ExprKind::If { arms, else_, lenient } => {
            let mut s = String::from(if *lenient { "if? " } else { "if " });
            for (i, (c, v)) in arms.iter().enumerate() {
                if i > 0 {
                    s.push_str(" elif ");
                }
                s.push_str(&format!("{} then {}", text(c, 0), text(v, 0)));
            }
            s.push_str(&format!(" else {}", text(else_, 0)));
            if parent > 0 { format!("({s})") } else { s }
        }
        ExprKind::Let { binds, body } => {
            let b: Vec<String> = binds.iter().map(|(n, x)| format!("{} = {}", name(n), text(x, 0))).collect();
            format!("let {} in {}", b.join(", "), text(body, 0))
        }
        ExprKind::Call { name: f, args } => {
            let a: Vec<String> = args
                .iter()
                .map(|a| {
                    let mut s = String::new();
                    if let Some(n) = &a.name {
                        s.push_str(&format!("{n}: "));
                    }
                    s.push_str(&text(&a.value, 0));
                    if let Some(o) = &a.over {
                        s.push_str(&format!(" over {}", dims(o)));
                    }
                    if let Some(b) = &a.by {
                        s.push_str(&format!(" by {}", dims(b)));
                    }
                    s
                })
                .collect();
            format!("{f}({})", a.join(", "))
        }
        ExprKind::Index { base, sels, lenient } => {
            let s: Vec<String> = sels
                .iter()
                .map(|s| match (&s.dim, s.is_in) {
                    (Some(d), true) => format!("{d} in {}", text(&s.value, 0)),
                    (Some(d), false) => format!("{d}: {}", text(&s.value, 0)),
                    (None, _) => text(&s.value, 0),
                })
                .collect();
            format!("{}[{}]{}", text(base, 9), s.join(", "), if *lenient { "?" } else { "" })
        }
        ExprKind::IsBlank { e, not } => format!("{} is {}blank", text(e, 3), if *not { "not " } else { "" }),
        ExprKind::In { e, list } => format!("{} in ({})", text(e, 3), list.iter().map(|x| text(x, 0)).collect::<Vec<_>>().join(", ")),
        ExprKind::List(xs) => format!("({})", xs.iter().map(|x| text(x, 0)).collect::<Vec<_>>().join(", ")),
    }
}
