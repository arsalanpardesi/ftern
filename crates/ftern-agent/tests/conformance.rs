//! Runs the conformance corpus (spec 17). Every case must pass.

#[test]
fn corpus() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../conformance/corpus");
    let results = ftern_agent::conformance::run_corpus(std::path::Path::new(root));
    assert!(results.len() >= 30, "corpus has {} cases", results.len());
    let failed: Vec<_> = results.iter().filter(|r| !r.passed).collect();
    for f in &failed {
        eprintln!("FAIL {}:\n  {}", f.id, f.failures.join("\n  "));
    }
    assert!(failed.is_empty(), "{} of {} cases failed", failed.len(), results.len());
}
