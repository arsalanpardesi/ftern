//! The crate embeds a mirror of `addin/dist/` (crates.io packages only the crate's own
//! directory). In the repository, each embedded asset must match the add-in build output.

#[test]
fn embedded_addin_matches_dist() {
    let dist = format!("{}/../../addin/dist", env!("CARGO_MANIFEST_DIR"));
    if !std::path::Path::new(&dist).is_dir() {
        return; // built from a published crate: there is no addin/ to compare against
    }
    for (name, _, embedded) in ftern_agent::addin::FILES {
        let canonical = std::fs::read(format!("{dist}/{name}")).unwrap();
        assert!(canonical == *embedded, "addin/dist/{name} changed: run python3 scripts/sync_embedded.py");
    }
}
