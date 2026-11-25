// Node resolves N-API symbols when it loads the addon (napi-build sets the link flags).
fn main() {
    napi_build::setup();
}
