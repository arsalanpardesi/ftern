//! Runs the conformance corpus (spec 17). Every case must pass, natively and with SQL
//! pushdown (sql_pushdown_spec §10.1): `auto` with every eligible node pushed down, and
//! `shadow`, which also checks every SQL node against native cell by cell.

use ftern::CalcBackend;

fn run(calc: Option<(CalcBackend, u64)>) {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../conformance/corpus");
    let results = ftern_agent::conformance::run_corpus_with(std::path::Path::new(root), calc);
    assert!(results.len() >= 30, "corpus has {} cases", results.len());
    let failed: Vec<_> = results.iter().filter(|r| !r.passed).collect();
    for f in &failed {
        eprintln!("FAIL {} ({calc:?}):\n  {}", f.id, f.failures.join("\n  "));
    }
    assert!(failed.is_empty(), "{} of {} cases failed ({calc:?})", failed.len(), results.len());
}

#[test]
fn corpus() {
    run(None);
}

#[test]
fn corpus_native() {
    run(Some((CalcBackend::Native, 0)));
}

#[test]
fn corpus_with_pushdown() {
    run(Some((CalcBackend::Auto, 0)));
}

#[test]
fn corpus_with_shadow() {
    run(Some((CalcBackend::Shadow, 0)));
}
