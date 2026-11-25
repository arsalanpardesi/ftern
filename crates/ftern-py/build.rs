// An extension module resolves Python's symbols when the interpreter loads it
// (`-undefined dynamic_lookup` on macOS), so a plain `cargo build` links too.
fn main() {
    pyo3_build_config::add_extension_module_link_args();
}
