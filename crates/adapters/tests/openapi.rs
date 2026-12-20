//! The `OpenAPI` document of the controller API is generated from the code and committed: this test
//! fails when the file is stale, and `just openapi` rewrites it.

use std::path::Path;

use aegis_adapters::api::controller_document;

const COMMITTED: &str = include_str!("../../../docs/openapi/controller-v1.json");
const FILE: &str = "../../docs/openapi/controller-v1.json";

#[test]
fn the_committed_document_is_what_the_code_generates() {
    let json = controller_document().to_pretty_json().unwrap();
    assert!(
        COMMITTED == format!("{json}\n"),
        "docs/openapi/controller-v1.json is stale: run `just openapi` and commit it"
    );
}

#[test]
#[ignore = "writes docs/openapi/controller-v1.json; run it with `just openapi`"]
fn write_the_document() {
    let json = controller_document().to_pretty_json().unwrap();
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE);
    std::fs::write(file, format!("{json}\n")).unwrap();
}
