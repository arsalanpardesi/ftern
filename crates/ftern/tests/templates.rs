//! Every sector template (`ftern init --template`) is a working three-statement model: it
//! loads, evaluates on its default assumptions with no failing checks, and its plan postings
//! give an income statement, a balance sheet that balances, and a cash flow that ties.

use ftern::{Workspace, read_model_dir};
use serde_json::json;

const TEMPLATES: &[&str] = &["saas", "retail", "manufacturing", "services", "real_estate", "lending", "healthcare", "energy"];

#[test]
fn every_sector_template_ties() {
    for t in TEMPLATES {
        let dir = format!("{}/../../examples/{t}", env!("CARGO_MANIFEST_DIR"));
        let files = read_model_dir(&dir).unwrap();
        assert!(files.iter().any(|(p, _)| p == "functions.tern"), "{t}: sector functions ship with the template");
        let mut ws = Workspace::memory().unwrap();
        ws.load_model(files.clone()).unwrap_or_else(|e| panic!("{t}: {e}"));
        // The formatter leaves templates as they are.
        assert_eq!(ftern_lang::fmt::format_files(&files).unwrap(), files, "{t} is not canonically formatted");
        let e = ws.engine().unwrap();
        assert!(!e.model.fns.is_empty(), "{t}: defines sector functions");
        let rep = ws.recalc(&["Budget".to_string()]).unwrap();
        assert!(rep.cells > 0, "{t}: evaluates");
        for c in &rep.checks {
            assert!(c.failed.is_empty(), "{t}: check {} fails on the default assumptions", c.name);
        }
        let run = |ws: &mut Workspace, op: &str, a: serde_json::Value| ws.run(op, &a).unwrap_or_else(|e| panic!("{t} {op}: {e}")).1;
        let pp = run(&mut ws, "plan_postings_v1", json!({"version": "Budget", "book": "mgmt"}));
        assert!(pp.identity_ok && !pp.rows.is_empty(), "{t}: plan postings");
        let is = run(
            &mut ws,
            "income_statement_v1",
            json!({"book": "mgmt", "from": "2026-01", "to": "2026-12", "version": "Budget"}),
        );
        assert!(is.identity_ok, "{t}: income statement ties to the ledger");
        let bs = run(&mut ws, "balance_sheet_v1", json!({"book": "mgmt", "period": "2026-12", "version": "Budget"}));
        assert!(bs.identity_ok, "{t}: assets = liabilities + equity");
        // The statement ties on its face (spec 10 §2): unclosed earnings sit inside equity, so
        // the presented LiabilitiesAndEquity line equals Assets. Every amount line has one scale.
        let line = |name: &str| {
            bs.rows
                .iter()
                .find(|r| matches!(&r[0], ftern_ops::SVal::Text(n) if n == name))
                .map(|r| r[1].clone())
        };
        assert_eq!(line("LiabilitiesAndEquity"), line("Assets"), "{t}: the presented balance sheet ties");
        assert!(line("UnclosedEarnings").is_none(), "{t}: unclosed earnings are shown inside equity");
        let scales: std::collections::BTreeSet<u8> = bs
            .rows
            .iter()
            .filter_map(|r| if let ftern_ops::SVal::Money(d, _) = &r[1] { Some(d.scale()) } else { None })
            .collect();
        assert_eq!(scales.len(), 1, "{t}: one presentation scale, got {scales:?}");
        let cf = run(
            &mut ws,
            "cash_flow_indirect_v1",
            json!({"book": "mgmt", "from": "2026-01", "to": "2026-12", "version": "Budget", "strict": true}),
        );
        assert!(cf.identity_ok, "{t}: cash flow ties to the change in cash");
        // Statement rows say how they are shown (spec 10 §2): the computed totals are
        // subtotals, every amount has one scale, and there is no unnamed bucket.
        assert_eq!(cf.columns, ["line", "amount", "subtotal", "format"], "{t}: cash-flow columns");
        let sub = |name: &str| {
            cf.rows
                .iter()
                .find(|r| matches!(&r[0], ftern_ops::SVal::Text(n) if n == name))
                .map(|r| r[2].clone())
        };
        assert_eq!(sub("CashFromOperations"), Some(ftern_ops::SVal::Bool(true)), "{t}");
        assert_eq!(sub("NetChangeInCash"), Some(ftern_ops::SVal::Bool(true)), "{t}");
        assert!(sub("Other").is_none(), "{t}: no Other line");
        let cf_scales: std::collections::BTreeSet<u8> = cf
            .rows
            .iter()
            .filter_map(|r| if let ftern_ops::SVal::Money(d, _) = &r[1] { Some(d.scale()) } else { None })
            .collect();
        assert_eq!(cf_scales.len(), 1, "{t}: one cash-flow scale, got {cf_scales:?}");
        // Every metric evaluates at year grain.
        let e = ws.engine().unwrap();
        for (n, ni) in &e.model.nodes {
            if ni.is_metric() {
                let q = e.query(&format!("query {n} where Time = @FY26"), &["Budget".to_string()]);
                assert!(q.is_ok(), "{t}: metric {n}: {:?}", q.err());
            }
        }
    }
}

/// The crate embeds mirrors of `examples/<sector>/` (crates.io packages only the crate's own
/// directory). In the repository, each mirror must match its canonical file.
#[test]
fn embedded_templates_match_examples() {
    let examples = format!("{}/../../examples", env!("CARGO_MANIFEST_DIR"));
    if !std::path::Path::new(&examples).is_dir() {
        return; // built from a published crate: there is no examples/ to compare against
    }
    for (name, _, files) in ftern::templates::TEMPLATES {
        for (file, embedded) in *files {
            let canonical = std::fs::read_to_string(format!("{examples}/{name}/{file}")).unwrap();
            assert_eq!(&canonical, embedded, "examples/{name}/{file} changed: run python3 scripts/sync_embedded.py");
        }
    }
}

// ---- Templates as a first-class feature (spec 14 §4.1): the library, paths, manifests and
// the template test.

use ftern::templates::{self as tpl, Source};
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("ftern-tpl-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn s(p: &Path) -> String {
    p.to_string_lossy().to_string()
}

const MANIFEST: &str = "description = \"House retail\"\n[test]\nversion = \"Budget\"\nbook = \"mgmt\"\nfrom = \"2026-01\"\nto = \"2026-12\"\n";

#[test]
fn every_builtin_passes_the_template_test() {
    for (name, _, _) in tpl::TEMPLATES {
        let t = tpl::resolve(name, None).unwrap();
        assert_eq!(t.source, Source::Builtin);
        let rep = tpl::test(&t).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(rep.passed.iter().any(|p| p.starts_with("balance_sheet_v1")), "{name}: tie test ran");
    }
}

#[test]
fn library_round_trip() {
    let root = scratch("lib");
    let lib = root.join("lib");
    let model = root.join("model");
    tpl::instantiate(&tpl::resolve("retail", None).unwrap(), &s(&model)).unwrap();
    std::fs::write(model.join("template.toml"), MANIFEST).unwrap();
    std::fs::create_dir_all(model.join("data")).unwrap();
    std::fs::write(model.join("data/tb.csv"), "period,account,balance\n").unwrap();
    // Left behind: a workspace, a binary, hidden files.
    std::fs::write(model.join("plan.ftern"), "not copied").unwrap();
    std::fs::write(model.join("blob.bin"), "not copied").unwrap();
    std::fs::write(model.join(".secret.tern"), "not copied").unwrap();

    let dest = tpl::add("house", &model, None, &lib, false).unwrap();
    assert_eq!(dest, lib.join("house"));
    let (all, skipped) = tpl::list(Some(&lib)).unwrap();
    assert!(skipped.is_empty(), "{skipped:?}");
    let house = all.iter().find(|t| t.name == "house").unwrap();
    assert_eq!(house.description, "House retail");
    assert_eq!(all.iter().filter(|t| t.source == Source::Builtin).count(), tpl::TEMPLATES.len());

    let t = tpl::resolve("house", Some(&lib)).unwrap();
    let paths: Vec<&str> = t.files.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(paths, ["data/tb.csv", "functions.tern", "model.tern"]);
    assert_eq!(t.test.as_ref().unwrap().book, "mgmt");
    tpl::test(&t).unwrap();

    // A new model from the library template; the manifest is not copied.
    let m1 = root.join("m1");
    tpl::instantiate(&t, &s(&m1)).unwrap();
    assert!(m1.join("data/tb.csv").exists() && !m1.join("template.toml").exists());
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(read_model_dir(&s(&m1)).unwrap()).unwrap();
    // Instantiating again refuses to overwrite.
    assert!(tpl::instantiate(&t, &s(&m1)).is_err());

    // A name is taken until replaced; --replace swaps it whole.
    assert!(tpl::add("house", &model, None, &lib, false).is_err());
    tpl::add("house", &model, Some("v2"), &lib, true).unwrap();
    assert_eq!(tpl::resolve("house", Some(&lib)).unwrap().description, "v2");
    assert!(!lib.join(".house.new").exists() && !lib.join(".house.old").exists());

    // A path works without the library.
    assert!(matches!(tpl::resolve(&s(&model), None).unwrap().source, Source::Path(_)));

    tpl::remove("house", &lib).unwrap();
    assert!(tpl::resolve("house", Some(&lib)).is_err());
    assert!(tpl::remove("house", &lib).is_err());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn builtins_are_reserved() {
    let root = scratch("reserved");
    let lib = root.join("lib");
    let model = root.join("model");
    tpl::instantiate(&tpl::resolve("saas", None).unwrap(), &s(&model)).unwrap();
    assert_eq!(tpl::add("saas", &model, None, &lib, true).unwrap_err().code, ftern_types::Code::Name);
    assert_eq!(tpl::remove("saas", &lib).unwrap_err().code, ftern_types::Code::Name);
    // A directory planted in the library under a built-in name never shadows it.
    std::fs::create_dir_all(lib.join("saas")).unwrap();
    std::fs::write(lib.join("saas/model.tern"), "broken").unwrap();
    assert_eq!(tpl::resolve("saas", Some(&lib)).unwrap().source, Source::Builtin);
    let (_, skipped) = tpl::list(Some(&lib)).unwrap();
    assert_eq!(skipped.len(), 1);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn bad_templates_are_refused() {
    let root = scratch("bad");
    let lib = root.join("lib");
    // A model that does not type-check is never added or instantiated.
    let broken = root.join("broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("model.tern"), "tern 1.0\nmodel x\ninput A: nonsense\n").unwrap();
    assert!(tpl::add("broken", &broken, None, &lib, false).is_err());
    assert!(!lib.join("broken").exists());
    let t = tpl::resolve(&s(&broken), None).unwrap();
    assert!(tpl::instantiate(&t, &s(&root.join("out"))).is_err());
    assert!(!root.join("out").exists());
    // No .tern files.
    let empty = root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    std::fs::write(empty.join("notes.md"), "hi").unwrap();
    assert!(tpl::resolve(&s(&empty), None).is_err());
    // Invalid names never touch the file system.
    for bad in ["../escape", "a/b", "Upper", ""] {
        assert!(tpl::add(bad, &broken, None, &lib, false).is_err(), "{bad}");
        assert!(tpl::remove(bad, &lib).is_err(), "{bad}");
    }
    // A bad manifest is an error, not ignored.
    let typo = root.join("typo");
    tpl::instantiate(&tpl::resolve("saas", None).unwrap(), &s(&typo)).unwrap();
    std::fs::write(typo.join("template.toml"), "descripton = \"x\"\n").unwrap();
    assert_eq!(tpl::resolve(&s(&typo), None).unwrap_err().code, ftern_types::Code::Parse);
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(unix)]
#[test]
fn symlinks_are_refused() {
    let root = scratch("link");
    let model = root.join("model");
    tpl::instantiate(&tpl::resolve("saas", None).unwrap(), &s(&model)).unwrap();
    let outside = root.join("outside.tern");
    std::fs::write(&outside, "# a file outside the template").unwrap();
    std::os::unix::fs::symlink(&outside, model.join("linked.tern")).unwrap();
    let e = tpl::resolve(&s(&model), None).unwrap_err();
    assert!(e.message.contains("symbolic link"), "{e}");
    assert!(tpl::add("linked", &model, None, &root.join("lib"), false).is_err());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_failing_tie_test_is_an_error() {
    let mut t = tpl::resolve("saas", None).unwrap();
    t.test.as_mut().unwrap().book = "no_such_book".into();
    assert!(tpl::test(&t).is_err());
}
