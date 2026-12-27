//! The program as a client starts it. The client is the official SDK, so both sides do not share
//! the same misunderstanding of the protocol.

#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used)] // Also in the helpers, which clippy does not see as tests.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;
use rmcp::transport::TokioChildProcess;
use serde_json::{Value, json};

const PROGRAM: &str = env!("CARGO_BIN_EXE_slicerin-mcp");

fn folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("slicerin-{name}-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let model = include_bytes!("../../../fixtures/gate.stl");
    fs::write(folder.join("gate.stl"), model).unwrap();
    folder
}

#[tokio::test]
async fn the_official_client_can_use_it() {
    let folder = folder("official");
    let mut command = tokio::process::Command::new(PROGRAM);
    command.arg("--folder").arg(&folder);
    let client = ().serve(TokioChildProcess::new(command).unwrap()).await.unwrap();
    let tools = client.list_all_tools().await.unwrap();
    assert!(tools.iter().any(|tool| tool.name == "compare_alternatives"));

    let mut results = Vec::new();
    for (name, arguments) in [
        ("import_file", json!({ "file": "gate.stl" })),
        ("draw_objects", json!({ "size": 64 })),
        ("plan_objects", json!({})),
        ("save_gcode", json!({ "plan": 1, "file": "gate.gcode" })),
    ] {
        let arguments = arguments.as_object().unwrap().clone();
        let request = CallToolRequestParams::new(name).with_arguments(arguments);
        let result = client.call_tool(request).await.unwrap();
        assert_ne!(result.is_error, Some(true), "{name}: {result:?}");
        results.push(result);
    }
    let resources = client.list_all_resources().await.unwrap();
    assert_eq!(resources.len(), 4);
    client.cancel().await.unwrap();
    let gcode = fs::read_to_string(folder.join("gate.gcode")).unwrap();
    assert!(gcode.contains("G28"));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_cancelled_request_gets_no_answer() {
    let folder = folder("cancelled");
    let mut child = Command::new(PROGRAM)
        .arg("--folder")
        .arg(&folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut answers = BufReader::new(child.stdout.take().unwrap()).lines();
    let call = |id: u32, name: &str, arguments: Value| {
        json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
            "name": name,
            "arguments": arguments,
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": slicerin_mcp::VERSION,
                "io.modelcontextprotocol/clientCapabilities": {},
            },
        }})
    };
    let cancel = json!({
        "jsonrpc": "2.0",
        "method": "notifications/cancelled",
        "params": { "requestId": 2 },
    });
    // All at once, so that the second request is still waiting or running.
    let variants = json!([{ "name": "a" }, { "name": "b" }, { "name": "c" }, { "name": "d" }]);
    let messages = [
        call(1, "import_file", json!({ "file": "gate.stl" })),
        call(
            2,
            "compare_alternatives",
            json!({ "alternatives": variants }),
        ),
        cancel,
        call(3, "list_objects", json!({})),
    ];
    let text: String = messages
        .iter()
        .map(|message| format!("{message}\n"))
        .collect();
    input.write_all(text.as_bytes()).unwrap();
    let mut next = || -> Value {
        let line = answers.next().unwrap().unwrap();
        serde_json::from_str(&line).unwrap()
    };
    assert_eq!(next()["id"], 1);
    assert_eq!(next()["id"], 3);

    // A message that is too long is an error, and the next one is answered.
    let long = "x".repeat(5 * 1024 * 1024);
    writeln!(input, "{long}\n{}", call(4, "list_objects", json!({}))).unwrap();
    assert_eq!(next()["error"]["code"], -32700);
    assert_eq!(next()["id"], 4);

    // It ends when the client goes away.
    drop(input);
    assert!(child.wait().unwrap().success());
    fs::remove_dir_all(folder).unwrap();
}

/// Starts the program, uses one tool and returns the answer.
fn use_once(folder: &PathBuf, name: &str, arguments: &Value) -> Value {
    let mut child = Command::new(PROGRAM)
        .arg("--folder")
        .arg(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut answers = BufReader::new(child.stdout.take().unwrap()).lines();
    let hello = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } } });
    let call = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
        "name": name, "arguments": arguments } });
    writeln!(input, "{hello}\n{call}").unwrap();
    answers.next().unwrap().unwrap();
    let answer = serde_json::from_str(&answers.next().unwrap().unwrap()).unwrap();
    drop(input);
    child.wait().unwrap();
    answer
}

#[test]
fn tools_are_still_there_after_a_restart() {
    let folder = folder("tools");
    let keep = json!({ "name": "6 mm", "place": "cutter" });
    let kept = use_once(&folder, "keep_tool", &keep);
    assert_eq!(kept["result"]["isError"], false, "{kept}");
    assert!(folder.join("slicerin-tools.json").exists());
    let list = use_once(&folder, "list_tools", &json!({}));
    assert_eq!(
        list["result"]["structuredContent"]["tools"][0]["name"],
        "6 mm"
    );
    fs::remove_dir_all(folder).unwrap();
}
