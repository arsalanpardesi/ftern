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
