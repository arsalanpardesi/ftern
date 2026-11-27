//! Loading a model whose compiled hash is already stored (re-applying the same model) adds no
//! source rows (spec 07: one `source_file` row per model_hash and path). It used to store
//! every file again, so reload read each declaration twice.

use ftern::Workspace;

fn template(name: &str) -> Vec<(String, String)> {
    let (_, _, files) = ftern::templates::TEMPLATES.iter().find(|t| t.0 == name).unwrap();
    files.iter().map(|(p, c)| (p.to_string(), c.to_string())).collect()
}

#[test]
fn loading_the_same_model_twice_is_a_no_op_for_sources() {
    for (name, _, _) in ftern::templates::TEMPLATES {
        let mut ws = Workspace::memory().unwrap();
        let h1 = ws.load_model(template(name)).unwrap();
        let h2 = ws
            .load_model(template(name))
            .unwrap_or_else(|e| panic!("{name}: reloading the same model: {e}"));
        assert_eq!(h1, h2, "{name}");
        ws.reload().unwrap();
        assert_eq!(
            ws.sources,
            {
                let mut f = template(name);
                f.sort();
                f
            },
            "{name}: each source file once"
        );
    }
}
