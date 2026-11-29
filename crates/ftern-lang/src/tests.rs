use super::*;
use ftern_types::Code;

pub const HEAD: &str = r#"
tern 1.0
model t
calendar Fiscal = monthly(start: 2025-02-01, end: 2027-02-01, fiscal_year_start: Feb)
time Time = Fiscal
unit seat
unit head
dimension Product { members ["Widget", "Gadget"] attribute family: text level Family = family }
dimension Department { members ["Sales", "R&D"] }
version Budget kind budget horizon @FY26
"#;

fn compile_with(body: &str) -> ftern_types::Result<CheckedModel> {
    compile(&[("m.tern".into(), format!("{HEAD}\n{body}"))])
}

#[test]
fn sample_model_checks() {
    let cm = compile(&[("model.tern".into(), crate::parser::tests_sample().into())]).unwrap();
    let heads = cm.node("Heads").unwrap();
    assert_eq!(heads.ty.class, ast::Class::Stock);
    assert!(heads.deps.iter().any(|d| d.node == "Heads" && d.offset < 0));
    let rev = cm.node("RevenueByFamily").unwrap();
    assert_eq!(rev.ty.shape.get("Product"), Some(&Some("Family".to_string())));
    assert_eq!(cm.node("Payroll").unwrap().ty.vt.to_string(), "money<USD>");
    assert_eq!(cm.node("PayrollPerHead").unwrap().ty.vt.to_string(), "money<USD>/head");
}

#[test]
fn replication_is_refused() {
    let e = compile_with("input Revenue: money<USD> over [Product, Time]\ninput Rent: money<USD> over [Time]\nmeasure M = Revenue - Rent").unwrap_err();
    assert_eq!(e.code, Code::Replicate, "{e}");
    assert!(e.fix.is_some());
}

#[test]
fn split_by_intensive_share_is_allowed() {
    compile_with(
        "input Payroll: money<USD> over [Department, Time]\ninput Share: number over [Department, Product]\nmeasure M: money<USD> over [Department, Product, Time] = Payroll * Share",
    )
    .unwrap();
}

#[test]
fn summing_a_price_is_refused() {
    let e = compile_with("input Price: money<USD>/seat over [Product, Time]\nmeasure M = sum(Price over Product)").unwrap_err();
    assert_eq!(e.code, Code::Aggregate);
}

#[test]
fn currency_mismatch() {
    let e = compile_with("input A: money<USD> over [Time]\ninput B: money<EUR> over [Time]\nmeasure M = A + B").unwrap_err();
    assert_eq!(e.code, Code::Currency);
    let e = compile_with("input A: money<USD> over [Time]\nmeasure M = A * A").unwrap_err();
    assert_eq!(e.code, Code::Unit);
}

#[test]
fn same_period_cycle() {
    let e = compile_with("input X: money<USD> over [Time]\nmeasure A: money<USD> over [Time] = B + X\nmeasure B: money<USD> over [Time] = A + X").unwrap_err();
    assert_eq!(e.code, Code::Cycle);
    let e = compile_with("measure A: money<USD> over [Time] = A + 1 USD").unwrap_err();
    assert_eq!(e.code, Code::Cycle);
}

#[test]
fn solve_block_allows_cycle() {
    compile_with(
        "input Rate: number over [Time]\ninput Op: money<USD> over [Time]\nsolve S max_iter 50 tolerance 0.01 USD {\n measure Interest: money<USD> over [Time] = avg_of(prev(Cash, default: 0 USD), Cash) * Rate\n measure Cash: money<USD> over [Time] stock = prev(Cash, default: 0 USD) + Op - Interest\n}",
    )
    .unwrap();
}

#[test]
fn unknown_names_and_units() {
    assert_eq!(compile_with("measure M = Nope * 2").unwrap_err().code, Code::Name);
    assert_eq!(compile_with("input X: quantity<widget> over [Time]").unwrap_err().code, Code::Unit);
    assert_eq!(
        compile_with("input X: money<USD> over [Time]\nmeasure M = X + 3 head").unwrap_err().code,
        Code::Unit
    );
}

#[test]
fn level_alignment() {
    let e = compile_with("input R: money<USD> over [Product, Time]\nmeasure F = sum(R by Product.Family)\nmeasure M = F + R").unwrap_err();
    assert_eq!(e.code, Code::Shape);
}

const FN_HEAD: &str = "input X: money<USD> over [Time]\ninput Y: money<USD> over [Time]\nmeasure R: money<USD> over [Time] = X\n";

fn fn_err(body: &str) -> Code {
    compile_with(&format!("{FN_HEAD}{body}")).map(|_| ()).unwrap_err().code
}

#[test]
fn user_function_rules() {
    // Checked whether used or not.
    assert_eq!(fn_err("fn junk(a: number) -> number = a + nope"), Code::Name);
    // A body sees only its parameters.
    assert_eq!(fn_err("fn peek(a: number) -> number = a + R"), Code::Name);
    // No recursion, direct or mutual.
    assert_eq!(fn_err("fn f(a: number) -> number = f(a)"), Code::Cycle);
    assert_eq!(fn_err("fn f(a: number) -> number = g(a)\nfn g(a: number) -> number = f(a)"), Code::Cycle);
    // Built-in names are reserved; parameters are distinct.
    assert_eq!(fn_err("fn sum(a: number) -> number = a"), Code::Name);
    assert_eq!(fn_err("fn two(a: number, a: number) -> number = a"), Code::Name);
    // The body must give the declared type.
    assert_eq!(fn_err("fn rr(a: number) -> bool = a + 1\nmeasure M: bool over [Time] = rr(1)"), Code::Type);
    // Arity, unknown named parameters, and over/by on user calls.
    assert_eq!(
        fn_err("fn sq(a: number) -> number = a * a\nmeasure M: number over [Time] = sq(1, 2)"),
        Code::Type
    );
    assert_eq!(
        fn_err("fn sq(a: number) -> number = a * a\nmeasure M: number over [Time] = sq(b: 1)"),
        Code::Type
    );
    // Currency variables bind consistently.
    assert_eq!(
        fn_err("input E: money<EUR> over [Time]\nfn add(a: money<C>, b: money<C>) -> money<C> = a + b\nmeasure M = add(X, E)"),
        Code::Currency
    );
    // The checker sees through the body: replication and next() in a recursion.
    assert_eq!(
        fn_err("input P: money<USD> over [Product, Time]\nfn d(a: money<C>, b: money<C>) -> money<C> = a - b\nmeasure M = d(P, X)"),
        Code::Replicate
    );
    assert_eq!(
        fn_err(
            "fn nx(a: money<C>) -> money<C> = next(a, default: a)\nmeasure A: money<USD> over [Time] = prev(B, default: 0 USD)\nmeasure B: money<USD> over [Time] = nx(A)"
        ),
        Code::Cycle
    );
    // Exponential inlining is refused.
    let mut bomb = String::from("fn f0(x: number) -> number = x + x\n");
    for i in 1..20 {
        bomb.push_str(&format!("fn f{i}(x: number) -> number = f{}(f{}(x))\n", i - 1, i - 1));
    }
    assert_eq!(fn_err(&bomb), Code::Domain);
    // Good functions: generic currency, named arguments, nesting, let.
    let cm = compile_with(&format!(
        "{FN_HEAD}fn gm(rev: money<C>, cogs: money<C>) -> number = safe_div(rev - cogs, rev, else: blank)\n\
         fn sq(a: number) -> number = a * a\nfn quad(a: number) -> number = sq(sq(a))\n\
         fn h(a: money<C>) -> money<C> = let b = a * 2 in b + a\n\
         measure M = gm(cogs: Y, rev: X)\nmeasure Q: number over [Time] = quad(2)\nmeasure Hx = h(X)\n"
    ))
    .unwrap();
    assert_eq!(cm.node("M").unwrap().ty.vt.to_string(), "number");
    assert_eq!(cm.node("Hx").unwrap().ty.vt.to_string(), "money<USD>");
    assert!(
        cm.node("Hx").unwrap().deps.iter().any(|d| d.node == "X"),
        "dependencies come from the inlined body"
    );
}

#[test]
fn inlining_is_hygienic_and_by_name() {
    let cm = compile_with(&format!("{FN_HEAD}fn h(a: money<C>) -> money<C> = let b = a * 2 in b + a\nfn g(a: money<C>) -> money<C> = prev(a, default: a)\nmeasure M = let b = Y in h(b)\nmeasure Gx = g(X)\n")).unwrap();
    let call = |n: &str| match &*cm.node(n).unwrap().expr().unwrap().kind {
        ast::ExprKind::Let { body, .. } => body.clone(),
        _ => cm.node(n).unwrap().expr().unwrap().clone(),
    };
    let ast::ExprKind::Call { name, args } = &*call("M").kind else { panic!() };
    let inl = crate::inline::inline_call(&cm.fns[name], args).unwrap();
    let text = crate::print::expr_text(&inl);
    // The function's own `b` is renamed, so the caller's `b` (the argument) is not captured.
    assert!(text.starts_with("let `b#"), "{text}");
    assert!(text.ends_with("+ b"), "{text}");
    // prev(a) reads the argument a period earlier: a dependency with offset −1.
    assert!(cm.node("Gx").unwrap().deps.iter().any(|d| d.node == "X" && d.offset == -1));
}

#[test]
fn parser_limits_and_let_in() {
    // `in` ends a let binding unless the membership is bracketed.
    let e = crate::parse_expr_str("let b = 1 * 2 in b + 1").unwrap();
    assert!(matches!(&*e.kind, ast::ExprKind::Let { .. }));
    assert!(crate::parse_expr_str("let b = (Time in (@FY26)) in b").is_ok());
    assert!(crate::parse_expr_str("Time in @FY26").is_ok());
    // Hostile nesting is an error, not a stack overflow.
    for deep in [
        "(".repeat(10_000) + "1" + &")".repeat(10_000),
        "-".repeat(100_000) + "1",
        "2^".repeat(10_000) + "2",
    ] {
        assert_eq!(crate::parse_expr_str(&deep).unwrap_err().code, Code::Parse);
    }
    let long = vec!["1"; 50_000].join(" + ");
    assert_eq!(crate::parse_expr_str(&long).unwrap_err().code, Code::Parse);
    let fine = vec!["1"; 200].join(" + ");
    assert!(crate::parse_expr_str(&fine).is_ok());
}

#[test]
fn stdlib_registry_matches_the_checker() {
    // Every registered built-in is known to the checker: calling it is never "unknown function".
    for (name, ..) in crate::stdlib::BUILTINS {
        let r = compile_with(&format!("measure Z: number over [Time] = {name}()"));
        if let Err(e) = r {
            assert!(!e.message.contains("unknown function"), "{name} is registered but the checker does not know it");
        }
    }
    // And the generated references match: the public guide/functions.md, and the spec's copy
    // in working copies that have it. A published crate has neither, so each check runs only
    // when its file is there.
    let md = crate::stdlib::markdown();
    for rel in ["/../../guide/functions.md", "/../../spec/stdlib.md"] {
        let path = format!("{}{rel}", env!("CARGO_MANIFEST_DIR"));
        if let Ok(on_disk) = std::fs::read_to_string(&path) {
            assert_eq!(on_disk, md, "{rel} is stale: run `ftern stdlib --markdown > {}`", &rel[7..]);
        }
    }
}
