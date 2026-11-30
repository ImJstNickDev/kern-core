use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn schema(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("schemas")
        .join(name);
    let doc: Value =
        serde_json::from_slice(&std::fs::read(path).expect("versioned KAPI schema")).unwrap();
    jsonschema::meta::validate(&doc).unwrap();
    doc
}

#[test]
fn stdio_frames_and_method_results_validate_against_the_published_contract() {
    let request = jsonschema::validator_for(&schema("kapi-v1.request.schema.json")).unwrap();
    let result_schema = schema("kapi-v1.response.schema.json");
    let response = jsonschema::validator_for(&result_schema).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut server = Command::new(env!("CARGO_BIN_EXE_kern"));
    server.args(["api", "serve", "--stdio"]).env("HOME", dir);
    for kind in ["DATA", "STATE", "CACHE", "CONFIG"] {
        server.env(format!("XDG_{kind}_HOME"), dir.join(kind));
    }
    let mut child = server
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    for (method, params, valid) in [
        ("system.version", json!({}), true),
        ("system.health", json!({}), true),
        ("system.capabilities", json!({}), true),
        ("config.get", json!({}), true),
        ("packages.search", json!({"query":"hello","limit":1}), true),
        ("packages.list", json!({"repo":"none","cursor":"7"}), true),
        ("repositories.list", json!({}), true),
        ("shims.list", json!({}), true),
        ("updates.list", json!({}), true),
        (
            "transactions.plan",
            json!({"action":"config.set","params":{"key":"network.timeout_seconds","value":2}}),
            true,
        ),
        ("packages.search", json!({"limit":1001}), false),
        ("packages.search", json!({"cursor":"no"}), false),
        ("packages.info", json!({}), false),
        ("system.gc", json!({}), false),
        (
            "transactions.plan",
            json!({"action":"packages.install","params":{"id":"a","branch":"main","version":"1.0"}}),
            false,
        ),
        (
            "transactions.plan",
            json!({"action":"repositories.add","params":{"auth":"local"}}),
            false,
        ),
        (
            "transactions.apply",
            json!({"plan_id":"not-reviewed","approvals":["not-an-approval"]}),
            false,
        ),
    ] {
        let q = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        assert_eq!(request.is_valid(&q), valid, "{q}");
        writeln!(input, "{q}").unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let r: Value = serde_json::from_str(&line).unwrap();
        assert!(response.is_valid(&r), "{q}: {r}");
        if valid {
            let specific =
                json!({"$defs":result_schema["$defs"],"$ref":format!("#/$defs/{method}")});
            let validator = jsonschema::validator_for(&specific).unwrap();
            assert!(validator.is_valid(&r["result"]), "{method}: {r}");
            assert!(
                !validator.is_valid(&json!({"bogus":true})),
                "{method} missing required fields"
            );
        } else {
            assert!(
                matches!(r["error"]["code"].as_i64(), Some(-32602 | -32601)),
                "{q}: {r}"
            );
        }
    }
    drop(input);
    assert!(child.wait().unwrap().success());
}
