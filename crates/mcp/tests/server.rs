//! Conversations with the server, without a transport.

#![allow(clippy::unwrap_used)] // Also in the helpers, which clippy does not see as tests.

use std::cell::{Cell, RefCell};

use serde_json::{Value, json};
use slicerin_mcp::{Approval, FileError, Files, Link, Memory, Server, VERSION};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

const GATE: &[u8] = include_bytes!("../../../fixtures/gate.stl");

/// Files that the test can look at while the server has them.
#[derive(Clone, Default)]
struct Shared(std::rc::Rc<RefCell<Memory>>);

impl Files for Shared {
    fn list(&self) -> Result<Vec<String>, FileError> {
        self.0.borrow().list()
    }
    fn read(&self, name: &str) -> Result<Vec<u8>, FileError> {
        self.0.borrow().read(name)
    }
    fn create(&mut self, name: &str, content: &[u8]) -> Result<(), FileError> {
        self.0.borrow_mut().create(name, content)
    }
}

struct Client {
    server: Server,
    files: Shared,
    capabilities: Value,
}

impl Client {
    fn new() -> Self {
        let files = Shared::default();
        files.0.borrow_mut().create("gate.stl", GATE).unwrap();
        Self {
            server: Server::new(Some(Box::new(files.clone())), Approval::Ask),
            files,
            capabilities: json!({}),
        }
    }

    fn message(&self, method: &str, mut params: Value) -> String {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": VERSION,
            "io.modelcontextprotocol/clientCapabilities": self.capabilities,
            "progressToken": "p",
        });
        json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string()
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let message = self.message(method, params);
        self.server.answer(&message, &()).unwrap()
    }

    /// The result of a tool, which may be an error for the model.
    fn call(&mut self, name: &str, arguments: Value) -> Value {
        let params = json!({ "name": name, "arguments": arguments });
        let mut answer = self.request("tools/call", params);
        assert!(answer.get("error").is_none(), "{answer}");
        answer["result"].take()
    }

    fn use_tool(&mut self, name: &str, arguments: Value) -> Value {
        let mut result = self.call(name, arguments);
        assert_eq!(result["isError"], false, "{name}: {result}");
        result["structuredContent"].take()
    }

    fn refusal(&mut self, name: &str, arguments: Value) -> String {
        let result = self.call(name, arguments);
        assert_eq!(result["isError"], true, "{name}: {result}");
        result["content"][0]["text"].as_str().unwrap().to_owned()
    }
}

#[test]
fn a_part_is_improved_and_sliced() {
    let mut client = Client::new();
    let files = client.use_tool("list_files", json!({}));
    assert_eq!(files["files"], json!(["gate.stl"]));
    let added = client.use_tool("import_file", json!({ "file": "gate.stl" }));
    let object = added["objects"][0]["object"].clone();

    let found = client.use_tool("suggest_orientations", json!({ "object": object }));
    let placement = &found["suggestions"][0]["placement"];
    let settings =
        json!({ "process": { "supports": true, "support_skip_bridges": false, "walls": 3 } });
    let request = json!({ "alternatives": [
        { "name": "as it is", "settings": settings },
        { "name": "turned", "settings": settings,
          "placements": [{ "object": object, "placement": placement }] },
    ]});
    let compared = client.use_tool("compare_alternatives", request);
    let supports = |index: usize| {
        let needs = &compared["alternatives"][index]["needs"];
        needs["support_mm3"].as_f64().unwrap()
    };
    assert!(supports(0) > supports(1));

    let place = json!({ "object": object, "placement": placement });
    client.use_tool("place_object", place);
    client.use_tool("adjust_settings", json!({ "changes": settings }));
    let plan = client.use_tool("plan_objects", json!({}))["plan"].clone();
    let picture = client.call(
        "draw_layer",
        json!({ "plan": plan, "layer": 1, "size": 128 }),
    );
    assert_eq!(picture["content"][0]["type"], "image");
    assert_eq!(picture["content"][0]["mimeType"], "image/png");
    assert!(picture.get("structuredContent").is_none());
    let request = json!({ "plan": plan, "file": "gate.gcode" });
    let saved = client.use_tool("save_gcode", request);
    assert!(saved["report"]["duration_s"].as_f64().unwrap() > 0.0);
    client.use_tool("save_job_file", json!({ "file": "gate.json" }));

    // Repeating the job without the server gives the same G-code.
    use slicerin_engine::{Bytes, JobFile, OpenJob, PlanObjects, Session, WriteGcode};
    let files = client.files.0.borrow();
    let job: JobFile = serde_json::from_slice(&files.0["gate.json"]).unwrap();
    let models = vec![Bytes(GATE.to_vec())];
    let mut session = Session::default();
    session.run(&OpenJob { job, files: models }, &()).unwrap();
    let plan = session.run(&PlanObjects::default(), &()).unwrap().plan;
    let again = session.run(&WriteGcode { plan }, &()).unwrap().text;
    assert_eq!(again.as_bytes(), files.0["gate.gcode"]);
}

#[test]
fn wrong_requests_are_explained() {
    let mut client = Client::new();
    let error = client.refusal("import_file", json!({ "file": "other.stl" }));
    assert!(error.contains("list_files"), "{error}");
    let error = client.refusal("import_file", json!({ "name": "gate.stl" }));
    assert!(error.contains("`name`"), "{error}");
    client.use_tool("import_file", json!({ "file": "gate.stl" }));
    let error = client.refusal("inspect_object", json!({ "object": 9 }));
    assert!(error.contains("the document has 1"), "{error}");
    let hot = json!({ "material": { "nozzle_temperature_c": 900 } });
    let error = client.refusal("adjust_settings", json!({ "changes": hot }));
    assert!(error.contains("to 500"), "{error}");
    let error = client.refusal("save_gcode", json!({ "plan": 1, "file": "a.gcode" }));
    assert!(error.contains("nothing was planned"), "{error}");

    // The content of a file does not go through a conversation, and there is no way around the
    // tools that verify.
    for name in ["write_gcode", "import_model", "open_job", "nonsense"] {
        let answer = client.request("tools/call", json!({ "name": name }));
        assert_eq!(answer["error"]["code"], -32602, "{answer}");
    }
}

#[test]
fn no_unsafe_plan_is_saved() {
    let mut client = Client::new();
    client.use_tool("import_file", json!({ "file": "gate.stl" }));
    // Outside of the bed.
    let placement = json!({ "offset_mm": [500.0, 0.0] });
    client.use_tool(
        "place_object",
        json!({ "object": 1, "placement": placement }),
    );
    let planned = client.call("plan_objects", json!({}));
    if planned["isError"] == false {
        let plan = &planned["structuredContent"]["plan"];
        let request = json!({ "plan": plan, "file": "a.gcode" });
        let error = client.refusal("save_gcode", request);
        assert!(error.contains("not safe"), "{error}");
        let uri = format!("slicerin://plans/{plan}/gcode");
        let answer = client.request("resources/read", json!({ "uri": uri }));
        let error = answer["error"]["message"].as_str().unwrap();
        assert!(error.contains("not safe"), "{error}");
    }
    assert_eq!(client.files.0.borrow().0.len(), 1);
}

#[test]
fn the_user_decides_before_work_is_lost() {
    let mut client = Client::new();
    client.use_tool("create_document", json!({})); // Nothing can be lost yet.
    client.use_tool("import_file", json!({ "file": "gate.stl" }));
    let error = client.refusal("create_document", json!({}));
    assert!(error.contains("cannot ask"), "{error}");

    client.capabilities = json!({ "elicitation": {} });
    let asked = client.call("create_document", json!({}));
    assert_eq!(asked["resultType"], "input_required");
    let question = &asked["inputRequests"]["approval"];
    assert_eq!(question["method"], "elicitation/create");

    for (action, left) in [("decline", 1), ("cancel", 1), ("accept", 0)] {
        let params = json!({
            "name": "create_document",
            "inputResponses": { "approval": { "action": action } },
        });
        let answer = client.request("tools/call", params);
        assert_eq!(answer["result"]["isError"], left == 1, "{answer}");
        let list = client.use_tool("list_objects", json!({}));
        assert_eq!(list["objects"].as_array().unwrap().len(), left);
    }
}

#[test]
fn the_server_describes_itself() {
    let mut client = Client::new();
    let discovered = client.request("server/discover", json!({}));
    let result = &discovered["result"];
    assert_eq!(result["supportedVersions"], json!([VERSION]));
    assert_eq!(result["resultType"], "complete");
    let identity = &result["_meta"]["io.modelcontextprotocol/serverInfo"];
    assert_eq!(identity["name"], "slicerin");

    let listed = client.request("tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    let instructions = result["instructions"].as_str().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    let mentioned = instructions.split('`').skip(1).step_by(2);
    // It also names the parts of the settings, and the profile for a printer.
    let settings = json!(slicerin_engine::Settings::default());
    let is_setting = |name: &str| settings.get(name).is_some() || name == "printer";
    for name in mentioned.filter(|name| *name != "_deg" && !is_setting(name)) {
        assert!(names.contains(&name), "`{name}` is not a tool");
    }
    for tool in tools {
        assert_eq!(tool["inputSchema"]["type"], "object", "{}", tool["name"]);
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        assert!(tool["description"].is_string());
    }
    let hint = |name: &str, hint: &str| {
        let mut tools = tools.iter();
        let tool = tools.find(|tool| tool["name"] == name).unwrap();
        tool["annotations"][hint].as_bool().unwrap()
    };
    assert!(hint("inspect_object", "readOnlyHint"));
    assert!(!hint("place_object", "readOnlyHint"));
    assert!(!hint("place_object", "destructiveHint"));
    assert!(hint("open_job_file", "destructiveHint"));

    let mut without = Server::new(None, Approval::Ask);
    let message = client.message("tools/list", json!({}));
    let listed = without.answer(&message, &()).unwrap();
    let count = listed["result"]["tools"].as_array().unwrap().len();
    assert_eq!(count + 9, tools.len());
}

#[test]
fn the_document_can_be_read_as_resources() {
    let mut client = Client::new();
    client.use_tool("import_file", json!({ "file": "gate.stl" }));
    let plan = client.use_tool("plan_objects", json!({}))["plan"].clone();
    let listed = client.request("resources/list", json!({}));
    let resources = listed["result"]["resources"].as_array().unwrap();
    assert_eq!(resources.len(), 4);
    for resource in resources {
        let uri = &resource["uri"];
        let read = client.request("resources/read", json!({ "uri": uri }));
        let content = &read["result"]["contents"][0];
        assert_eq!(content["mimeType"], resource["mimeType"]);
        assert!(!content["text"].as_str().unwrap().is_empty());
    }
    for wrong in [
        "file:///etc/passwd",
        "slicerin://objects/x",
        "slicerin://plans/1",
    ] {
        let read = client.request("resources/read", json!({ "uri": wrong }));
        assert_eq!(read["error"]["code"], -32602, "{wrong}");
    }
    assert_eq!(plan, 1);
}

#[test]
fn versions_and_malformed_messages() {
    let mut client = Client::new();
    let mut code = |text: &str| {
        let answer = client.server.answer(text, &()).unwrap();
        answer["error"]["code"].as_i64().unwrap()
    };
    assert_eq!(code("{"), -32700);
    assert_eq!(code("[]"), -32600);
    assert_eq!(code(r#"{"id":null,"jsonrpc":"2.0","method":"x"}"#), -32600);
    assert_eq!(code(r#"{"id":1,"method":"x"}"#), -32600);
    assert_eq!(
        code(r#"{"id":1,"jsonrpc":"2.0","method":"tools/list"}"#),
        -32602
    );
    let nested = "[".repeat(100_000);
    assert_eq!(code(&nested), -32700);

    let answer = client.request("nonsense", json!({}));
    assert_eq!(answer["error"]["code"], -32601);
    let message = client.message("tools/list", json!({}));
    let old = message.replace(VERSION, "1900-01-01");
    let answer = client.server.answer(&old, &()).unwrap();
    assert_eq!(answer["error"]["code"], -32022);
    assert_eq!(answer["error"]["data"]["supported"], json!([VERSION]));
    let note = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    assert_eq!(client.server.answer(note, &()), None);
}

#[test]
fn older_clients_start_with_a_handshake() {
    let mut client = Client::new();
    let mut ask = |method: &str, params: Value| {
        let text = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        client.server.answer(&text.to_string(), &()).unwrap()
    };
    let hello = |version: &str| json!({ "protocolVersion": version, "capabilities": {} });
    let answer = ask("initialize", hello("2025-06-18"));
    assert_eq!(answer["result"]["protocolVersion"], "2025-06-18");
    let answer = ask("initialize", hello("2024-01-01"));
    assert_eq!(answer["result"]["protocolVersion"], "2025-11-25");
    assert!(ask("ping", json!({})).get("result").is_some());
    let answer = ask("tools/call", json!({ "name": "list_objects" }));
    assert_eq!(answer["result"]["isError"], false);
}

/// Cancels when it has heard enough.
struct Impatient {
    heard: RefCell<Vec<f64>>,
    patience: Cell<usize>,
}

impl Link for Impatient {
    fn notify(&self, message: &Value) {
        assert_eq!(message["params"]["progressToken"], "p");
        let progress = message["params"]["progress"].as_f64().unwrap();
        self.heard.borrow_mut().push(progress);
    }
    fn is_cancelled(&self) -> bool {
        self.heard.borrow().len() >= self.patience.get()
    }
}

#[test]
fn long_work_tells_its_progress_and_can_be_cancelled() {
    let mut client = Client::new();
    client.use_tool("import_file", json!({ "file": "gate.stl" }));
    let link = Impatient {
        heard: RefCell::default(),
        patience: Cell::new(usize::MAX),
    };
    let message = client.message("tools/call", json!({ "name": "plan_objects" }));
    assert!(client.server.answer(&message, &link).is_some());
    let heard = link.heard.take();
    assert!(heard.len() > 1);
    assert!(heard.windows(2).all(|pair| pair[0] < pair[1]));

    link.patience.set(1);
    assert_eq!(client.server.answer(&message, &link), None);
    // The earlier plan is still there.
    client.use_tool("verify_plan", json!({ "plan": 1 }));
}

#[test]
fn a_part_is_made_and_an_imported_one_is_drilled() {
    let mut client = Client::new();
    let recipe = json!({
        "parameters": { "length": 40, "hole": 4.4 },
        "steps": [
            { "name": "plate", "do": { "add": {
                "shape": { "box": { "size_mm": ["length", 20, 4] } }
            } } },
            { "name": "holes", "do": { "remove": {
                "shape": { "cylinder": { "radius_mm": "hole / 2", "height_mm": 6 } },
                "at_mm": ["length / 2 - 6", 0, -1],
                "repeat": [{ "mirror": { "normal": [1, 0, 0] } }]
            } } }
        ]
    });
    let request = json!({ "name": "plate", "recipe": recipe });
    let made = client.use_tool("create_object", request);
    let object = made["object"].clone();
    let checked = client.use_tool("check_object", json!({ "object": object }));
    assert_eq!(checked["is_ready"], true, "{checked}");
    let edit = json!({ "object": object, "parameters": { "length": 60 } });
    let edited = client.use_tool("edit_object", edit);
    assert_eq!(edited["measurements"]["size_mm"], json!([60.0, 20.0, 4.0]));
    let wrong = json!({ "object": object, "parameters": { "length": null } });
    let text = client.refusal("edit_object", wrong);
    assert!(text.contains("`length`"), "{text}");

    let added = client.use_tool("import_file", json!({ "file": "gate.stl" }));
    let gate = added["objects"][0]["object"].clone();
    let found = client.use_tool("get_recipe", json!({ "object": gate }));
    let middle = |axis: usize| {
        let side = |name: &str| found[name][axis].as_f64().unwrap();
        side("min_mm").midpoint(side("max_mm"))
    };
    let hole = json!({ "name": "hole", "do": { "remove": {
        "shape": { "cylinder": { "radius_mm": 1, "height_mm": 500 } },
        "at_mm": [middle(0), middle(1), -250]
    } } });
    let edit = json!({ "object": gate, "steps": [{ "put": { "step": hole } }] });
    let drilled = client.use_tool("edit_object", edit);
    assert!(drilled["steps"][1]["volume_change_mm3"].as_f64().unwrap() < -1.0);
    assert_eq!(drilled["measurements"]["is_closed"], true);
    let picture = client.call("draw_objects", json!({}));
    assert_eq!(picture["content"][0]["type"], "image");
    client.use_tool("plan_objects", json!({}));
}

#[test]
#[allow(clippy::disallowed_methods)] // The last digits do not matter here.
fn a_scan_becomes_a_model_for_other_programs() {
    let mut client = Client::new();
    let mut text = String::new();
    for index in 0..1500 {
        let z = 1.0 - (2.0 * f64::from(index) + 1.0) / 1500.0;
        let (sin, cos) = (2.399_963_229_728_653 * f64::from(index)).sin_cos();
        let round = (1.0 - z * z).sqrt();
        let [x, y, z] = [round * cos, round * sin, z].map(|side| 10.0 * side);
        text.push_str(&format!("{x} {y} {z}\n"));
    }
    let content = text.into_bytes();
    client
        .files
        .0
        .borrow_mut()
        .0
        .insert("ball.xyz".to_owned(), content);
    client.use_tool("import_file", json!({ "file": "ball.xyz", "unit_mm": 2 }));
    let named = json!({ "object": 1, "name": "ball" });
    client.use_tool("rename_object", named);
    let found = client.use_tool("inspect_object", json!({ "object": 1 }));
    assert_eq!(found["scans"][0]["points"], 1500);

    let saved = client.use_tool("save_model", json!({ "file": "ball.3mf" }));
    assert!(saved["bytes"].as_u64().unwrap() > 1000);
    let error = client.refusal("save_model", json!({ "file": "ball.3mf" }));
    assert!(error.contains("already"), "{error}");
    let error = client.refusal("save_model", json!({ "file": "ball.step" }));
    assert!(error.contains(".3mf"), "{error}");
    let again = client.use_tool("import_file", json!({ "file": "ball.3mf" }));
    assert_eq!(again["objects"][0]["name"], "ball");
    let copy = client.use_tool("inspect_object", json!({ "object": 2 }));
    assert_eq!(copy["triangles"], found["triangles"]);
}

#[test]
fn a_failure_is_saved_for_a_report() {
    let mut client = Client::new();
    client.use_tool("import_file", json!({ "file": "gate.stl" }));
    let nothing = client.refusal("save_failure", json!({ "file": "case.zip" }));
    assert!(
        !client
            .files
            .list()
            .unwrap()
            .contains(&"case.zip".to_owned()),
        "{nothing}"
    );
    // The skirt around the part leaves the bed.
    let placement = json!({ "offset_mm": [98, 0] });
    client.use_tool(
        "place_object",
        json!({ "object": 1, "placement": placement }),
    );
    let refused = client.refusal("save_failure", json!({ "file": "case.txt" }));
    assert!(refused.contains(".zip"), "{refused}");
    client.use_tool("save_failure", json!({ "file": "case.zip" }));
    let content = client.files.read("case.zip").unwrap();
    assert!(content.starts_with(b"PK"));
}

#[test]
fn photos_need_the_sheet() {
    let mut client = Client::new();
    let saved = client.use_tool("save_photo_sheet", json!({ "file": "sheet.pdf" }));
    let advice = saved["instructions"].as_str().unwrap();
    assert!(advice.contains("actual size"), "{advice}");
    let photo = include_bytes!("../../../fixtures/photos/00.jpg").to_vec();
    {
        let mut files = client.files.0.borrow_mut();
        assert!(files.0["sheet.pdf"].starts_with(b"%PDF-1.4"));
        files.0.insert("0.jpg".to_owned(), photo);
    }
    let error = client.refusal("import_file", json!({ "file": "0.jpg" }));
    assert!(error.contains("at least 6 are needed"), "{error}");
    let found = client.use_tool("check_photo_files", json!({ "files": ["0.jpg"] }));
    assert_eq!(found["photos"][0]["verdict"], "good");
    assert_eq!(found["next"], "go_around");
}

/// What a client says that can show pages in the conversation.
fn with_pages() -> Value {
    let page = json!({ "mimeTypes": ["text/html;profile=mcp-app"] });
    json!({ "extensions": { "io.modelcontextprotocol/ui": page } })
}

/// The names of the tools that a client gets.
fn tool_names(client: &mut Client) -> Vec<String> {
    let tools = client.request("tools/list", json!({}))["result"]["tools"].take();
    let names = tools.as_array().unwrap().iter();
    names
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn a_client_with_pages_shows_the_scene() {
    use base64::Engine as _;
    use std::io::Read as _;

    let mut client = Client::new();
    client.server = client.server.with_viewer("<!DOCTYPE html>".to_owned());
    // A client that says nothing about pages does not hear of them.
    assert!(!tool_names(&mut client).contains(&"show_model".to_owned()));
    client.capabilities = with_pages();
    let tools = client.request("tools/list", json!({}))["result"]["tools"].take();
    let tool = |name: &str| {
        let mut tools = tools.as_array().unwrap().iter();
        tools.find(|tool| tool["name"] == name).unwrap()["_meta"]["ui"].clone()
    };
    let uri = tool("show_model")["resourceUri"].clone();
    assert_eq!(tool("read_view")["visibility"], json!(["app"]));
    let page = client.request("resources/read", json!({ "uri": uri }));
    let page = &page["result"]["contents"][0];
    assert_eq!(page["mimeType"], "text/html;profile=mcp-app");
    assert_eq!(page["text"], "<!DOCTYPE html>");

    let error = client.refusal("show_model", json!({}));
    assert!(error.contains("import"), "{error}");
    client.use_tool("import_file", json!({ "file": "gate.stl" }));
    let parts = client.use_tool("show_model", json!({}));
    assert!(parts.get("layers").is_none());
    client.use_tool("plan_objects", json!({}));
    let shown = client.use_tool("show_model", json!({ "plan": 1 }));
    assert_eq!(shown["objects"], json!(["gate.stl"]));
    // The earlier view further up in the conversation still shows what it did.
    for view in [parts, shown] {
        let mut packed = Vec::new();
        for part in 0..view["parts"].as_u64().unwrap() {
            let request = json!({ "view": view["view"], "part": part });
            let answer = client.call("read_view", request);
            let text = answer["content"][0]["text"].as_str().unwrap();
            assert!(text.len() < 150_000, "Claude would put it somewhere else");
            packed.extend(
                base64::engine::general_purpose::STANDARD
                    .decode(text)
                    .unwrap(),
            );
        }
        let mut bytes = Vec::new();
        flate2::read::GzDecoder::new(&packed[..])
            .read_to_end(&mut bytes)
            .unwrap();
        let scene = slicerin_engine::Scene::from_bytes(&bytes).unwrap();
        assert_eq!(scene.parts.len(), 1);
        let layers = scene.plan.map(|plan| json!(plan.summary.layers));
        assert_eq!(layers.as_ref(), view.get("layers"));
    }
    let request = json!({ "view": "0123456789abcdef", "part": 0 });
    let error = client.refusal("read_view", request);
    assert!(error.contains("not kept"), "{error}");
}

#[test]
fn an_older_client_says_in_the_handshake_that_it_shows_pages() {
    for (capabilities, expected) in [(with_pages(), true), (json!({}), false)] {
        let mut server = Server::new(None, Approval::Ask).with_viewer("<!DOCTYPE html>".to_owned());
        let mut ask = |method: &str, params: Value| {
            let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
            server.answer(&message.to_string(), &()).unwrap()["result"].take()
        };
        let hello = json!({ "protocolVersion": "2025-06-18", "capabilities": capabilities });
        let hello = ask("initialize", hello);
        let instructions = hello["instructions"].as_str().unwrap();
        assert_eq!(instructions.contains("show_model"), expected);
        let tools = ask("tools/list", json!({})).to_string();
        assert_eq!(tools.contains("show_model"), expected);
        assert_eq!(tools.contains("read_view"), expected);
    }
}

#[test]
fn a_tool_is_only_forgotten_if_the_user_agrees() {
    let mut client = Client::new();
    client.use_tool("keep_tool", json!({ "name": "6 mm", "place": "cutter" }));
    let error = client.refusal("forget_tool", json!({ "name": "6 mm" }));
    assert!(error.contains("cannot ask"), "{error}");
    let list = client.use_tool("list_tools", json!({}));
    assert_eq!(list["tools"][0]["tool"]["cutter"]["number"], 1);
    client.capabilities = json!({ "elicitation": {} });
    let asked = client.call("forget_tool", json!({ "name": "6 mm" }));
    let question = asked["inputRequests"]["approval"]["params"]["message"].as_str();
    assert!(question.unwrap().contains("Remove a tool"));
}

/// What is wrong with a value for its JSON Schema. It knows what the schemas of the tools use.
fn mismatch(value: &Value, schema: &Value, root: &Value, place: &str) -> Option<String> {
    let wrong = |what: &str| Some(format!("{place}: {what}: {value}"));
    if let Some(name) = schema["$ref"].as_str() {
        let target = root.pointer(name.trim_start_matches('#')).unwrap();
        return mismatch(value, target, root, place);
    }
    for list in ["anyOf", "oneOf"] {
        if let Some(options) = schema[list].as_array() {
            let mut options = options.iter();
            if !options.any(|option| mismatch(value, option, root, place).is_none()) {
                return wrong("fits none of the options");
            }
        }
    }
    let kind = match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_f64() => "number",
        Value::Number(_) => "integer",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    };
    let is_kind = |name: &Value| name == kind || (name == "number" && kind == "integer");
    let is_right = match &schema["type"] {
        Value::Null => true,
        Value::Array(names) => names.iter().any(is_kind),
        name => is_kind(name),
    };
    if !is_right {
        return wrong("has another type");
    }
    if schema["enum"]
        .as_array()
        .is_some_and(|all| !all.contains(value))
        || schema.get("const").is_some_and(|only| only != value)
    {
        return wrong("is not one of the names");
    }
    if let Value::Object(fields) = value {
        let required = schema["required"].as_array();
        let mut required = required.into_iter().flatten().filter_map(Value::as_str);
        if let Some(name) = required.find(|name| !fields.contains_key(*name)) {
            return Some(format!("{place}: `{name}` is missing"));
        }
        return fields.iter().find_map(|(name, field)| {
            let known = schema["properties"].get(name);
            let other = schema
                .get("additionalProperties")
                .filter(|other| other.is_object());
            mismatch(field, known.or(other)?, root, &format!("{place}.{name}"))
        });
    }
    let items = schema.get("items").zip(value.as_array());
    let (schema, items) = items?;
    items
        .iter()
        .find_map(|item| mismatch(item, schema, root, &format!("{place}[]")))
}

/// Uses each tool at least once, as a client does, and compares the answers with the schemas that the
/// server publishes. A new operation needs a place here.
#[test]
fn every_tool_works_and_answers_as_it_says() {
    let mut client = Client::new();
    client.capabilities = json!({ "elicitation": {} });
    let listed = client.request("tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().unwrap().clone();
    let mut left: Vec<String> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect();
    let boxed = |size: [f64; 3], at: [f64; 3]| json!({ "shape": { "box": { "size_mm": size } }, "at_mm": at });
    let recipe = json!({ "steps": [
        { "name": "plate", "do": { "add": boxed([30.0, 20.0, 6.0], [0.0; 3]) } },
        { "name": "hole", "do": { "remove": {
            "shape": { "cylinder": { "radius_mm": 3, "height_mm": 9 } }, "at_mm": [0, 0, -1] } } }
    ] });
    let step =
        json!({ "name": "slot", "do": { "remove": boxed([4.0, 4.0, 9.0], [10.0, 0.0, -1.0]) } });
    let calls = [
        ("list_files", json!({})),
        ("create_document", json!({})),
        (
            "create_object",
            json!({ "name": "plate", "recipe": recipe }),
        ),
        ("import_file", json!({ "file": "gate.stl" })),
        ("list_objects", json!({})),
        ("rename_object", json!({ "object": 2, "name": "door" })),
        ("inspect_object", json!({ "object": 1 })),
        ("check_object", json!({ "object": 1 })),
        ("section_object", json!({ "object": 1, "layer": 3 })),
        ("draw_objects", json!({ "size": 128 })),
        ("suggest_orientations", json!({ "object": 1 })),
        (
            "place_object",
            json!({ "object": 2, "placement": { "offset_mm": [50, 0] } }),
        ),
        (
            "turn_object",
            json!({ "object": 2, "axis": [0, 0, 1], "angle_rad": 1.5 }),
        ),
        ("lay_object", json!({ "object": 2, "down": [0, 0, -1] })),
        ("list_overhangs", json!({ "object": 1 })),
        (
            "choose_supports",
            json!({ "object": 1, "choice": { "all": {} } }),
        ),
        ("undo_change", json!({})),
        ("arrange_objects", json!({})),
        ("get_recipe", json!({ "object": 1 })),
        ("list_edges", json!({ "object": 1 })),
        ("list_faces", json!({ "object": 1 })),
        ("list_holes", json!({ "object": 1 })),
        (
            "select",
            json!({ "object": 1, "what": "hole", "at_mm": [3, 0, 3] }),
        ),
        ("get_selection", json!({})),
        ("draw_objects", json!({ "size": 128 })),
        (
            "edit_selection",
            json!({ "action": { "plug": { "clearance_mm": 0.2 } } }),
        ),
        (
            "select",
            json!({ "object": 1, "what": "surface", "at_mm": [-9, 5, 6] }),
        ),
        (
            "edit_selection",
            json!({ "action": { "move": { "distance_mm": 1 } } }),
        ),
        (
            "select",
            json!({ "object": 1, "what": "ring", "at_mm": [15, 9, 3] }),
        ),
        (
            "edit_selection",
            json!({ "action": { "chamfer": { "distance_mm": 0.5 } } }),
        ),
        (
            "select",
            json!({ "object": 1, "what": "loop", "at_mm": [3.5, 0, 7] }),
        ),
        ("clear_selection", json!({})),
        (
            "edit_object",
            json!({ "object": 1, "steps": [{ "put": { "step": step } }] }),
        ),
        ("copy_object", json!({ "object": 1 })),
        (
            "combine_objects",
            json!({ "objects": [3, 4], "how": "unite", "name": "both" }),
        ),
        (
            "cut_object",
            json!({ "object": 1, "with": { "plane": { "at_mm": [5, 0, 0], "normal": [1, 0, 0] } } }),
        ),
        ("undo_change", json!({})),
        ("redo_change", json!({})),
        ("undo_change", json!({})),
        (
            "split_object",
            json!({ "object": 1, "axis": "x", "at_mm": [5] }),
        ),
        ("remove_object", json!({ "object": 2 })),
        ("get_settings", json!({})),
        (
            "adjust_settings",
            json!({ "changes": { "process": { "walls": 2 } } }),
        ),
        (
            "change_settings",
            json!({ "settings": slicerin_engine::Settings::default() }),
        ),
        ("keep_tool", json!({ "name": "6 mm", "place": "cutter" })),
        ("use_tool", json!({ "name": "6 mm" })),
        ("list_tools", json!({})),
        ("undo_change", json!({})),
        (
            "compare_alternatives",
            json!({ "alternatives": [{ "name": "now" }] }),
        ),
        ("arrange_objects", json!({})),
        ("plan_objects", json!({})),
        ("draw_layer", json!({ "plan": 1, "layer": 1, "size": 128 })),
        ("verify_plan", json!({ "plan": 1 })),
        ("save_gcode", json!({ "plan": 1, "file": "a.gcode" })),
        ("save_model", json!({ "file": "a.3mf" })),
        ("save_job", json!({})),
        ("save_job_file", json!({ "file": "a.json" })),
        ("save_photo_sheet", json!({ "file": "sheet.pdf" })),
    ];
    for (name, request) in calls {
        let tool = tools.iter().find(|tool| tool["name"] == name);
        let tool = tool.unwrap_or_else(|| panic!("there is no `{name}`"));
        let input = &tool["inputSchema"];
        assert_eq!(mismatch(&request, input, input, name), None);
        let result = client.call(name, request);
        assert_eq!(result["isError"], false, "{name}: {result}");
        if let Some(schema) = tool.get("outputSchema") {
            let answer = &result["structuredContent"];
            assert_eq!(mismatch(answer, schema, schema, name), None);
        }
        left.retain(|other| other != name);
    }
    // What throws something away needs the word of the user.
    for (name, arguments) in [
        ("forget_tool", json!({ "name": "6 mm" })),
        ("open_job_file", json!({ "file": "a.json" })),
    ] {
        let params = json!({
            "name": name, "arguments": arguments,
            "inputResponses": { "approval": { "action": "accept" } },
        });
        let answer = client.request("tools/call", params);
        assert_eq!(answer["result"]["isError"], false, "{answer}");
        left.retain(|other| other != name);
    }
    let after = client.use_tool("list_objects", json!({}));
    assert!(after["objects"].as_array().unwrap().len() > 1);
    // They need photos or a failure, and have tests of their own.
    let elsewhere = ["check_photo_files", "save_failure"];
    left.retain(|name| !elsewhere.contains(&name.as_str()));
    assert_eq!(left, Vec::<String>::new(), "no test uses these tools");
}
