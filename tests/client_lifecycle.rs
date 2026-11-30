use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::process::Command;

fn lifecycle(client: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let trace_path = tmp.path().join("transcript.json");
    let output = Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/client_lifecycle.py"
        ))
        .args([env!("CARGO_BIN_EXE_kern"), client])
        .arg(&trace_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    if client == "rpc" {
        let request_doc: Value =
            serde_json::from_str(include_str!("../schemas/kapi-v1.request.schema.json")).unwrap();
        let response_doc: Value =
            serde_json::from_str(include_str!("../schemas/kapi-v1.response.schema.json")).unwrap();
        let request_validator = jsonschema::validator_for(&request_doc).unwrap();
        let response_validator = jsonschema::validator_for(&response_doc).unwrap();
        let mut methods = BTreeMap::new();
        let frames: Vec<(Value, Value)> =
            serde_json::from_slice(&std::fs::read(trace_path).unwrap()).unwrap();
        for (request, response) in frames {
            assert!(request_validator.is_valid(&request), "{request}");
            assert!(
                response_validator.is_valid(&response),
                "{request}: {response}"
            );
            if let Some(result) = response.get("result") {
                let method = request["method"].as_str().unwrap();
                let validator = methods.entry(method.to_owned()).or_insert_with(|| {
                    jsonschema::validator_for(
                        &json!({"$defs":response_doc["$defs"],"$ref":format!("#/$defs/{method}")}),
                    )
                    .unwrap()
                });
                if let Err(e) = validator.validate(result) {
                    panic!("{method}: {e} at {}", e.instance_path());
                }
            }
        }
    }
}
#[test]
fn cli_hello_lifecycle() {
    lifecycle("cli");
}
#[test]
fn rpc_hello_lifecycle() {
    lifecycle("rpc");
}
#[test]
fn tui_hello_lifecycle() {
    lifecycle("tui");
}
