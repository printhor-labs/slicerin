//! Offers tools to the AI assistant of the browser.
//!
//! A page cannot accept connections, so a client of the Model Context Protocol cannot reach it.
//! With this interface the page registers its tools in the browser instead. It is a draft that has
//! changed its name twice, so a tool is described in the old and in the new way at once: a browser
//! ignores the fields that it does not know.
//!
//! # References
//!
//! - [WebMCP, draft of a W3C community group](https://webmachinelearning.github.io/webmcp/)

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use eframe::wasm_bindgen::{JsCast, JsValue, closure::Closure};
use eframe::web_sys::{self, AbortController, AbortSignal};
use js_sys::{Function, JSON, Promise, Reflect};
use serde_json::json;
use slicerin_app::{Answer, Message, Outbox, RequestId, Tool};
use wasm_bindgen_futures::{JsFuture, spawn_local};

/// Where the browser takes tools, the present name first.
const PLACES: [[&str; 2]; 3] = [
    ["window", "toolManager"],
    ["document", "modelContext"],
    ["navigator", "modelContext"],
];

type Execute = Closure<dyn FnMut(JsValue, JsValue) -> Promise>;

/// The way to the assistant.
pub struct PageTools {
    manager: JsValue,
    register: Function,
    outbox: Outbox,
    calls: Rc<RefCell<Calls>>,
    /// Takes the tools back.
    offered: Option<AbortController>,
    /// They must live as long as an assistant may use them, also after they were taken back.
    executes: Vec<Execute>,
}

/// The requests that wait for an answer.
#[derive(Default)]
struct Calls {
    next: RequestId,
    waiting: HashMap<RequestId, Function>,
}

impl PageTools {
    /// Looks for the interface of the browser.
    pub fn find(outbox: Outbox) -> Option<Self> {
        let window = web_sys::window()?;
        let found = PLACES.iter().find_map(|[owner, name]| {
            let owner = Reflect::get(&window, &(*owner).into()).ok()?;
            let manager = Reflect::get(&owner, &(*name).into()).ok()?;
            let register = Reflect::get(&manager, &"registerTool".into()).ok()?;
            Some((manager, register.dyn_into().ok()?))
        });
        let (manager, register) = found?;
        Some(Self {
            manager,
            register,
            outbox,
            calls: Rc::default(),
            offered: None,
            executes: Vec::new(),
        })
    }

    /// Replaces the tools that are offered.
    pub fn offer(&mut self, tools: &[Tool]) -> Result<(), JsValue> {
        if let Some(offered) = self.offered.take() {
            offered.abort();
        }
        if tools.is_empty() {
            return Ok(());
        }
        let controller = AbortController::new()?;
        let options = js_sys::Object::new();
        Reflect::set(&options, &"signal".into(), &controller.signal())?;
        self.offered = Some(controller);
        for tool in tools {
            let execute = self.execute(tool.name);
            let description = describe(tool, execute.as_ref())?;
            self.executes.push(execute);
            let registered = self.register.call2(&self.manager, &description, &options)?;
            let outbox = self.outbox.clone();
            // Older versions return nothing, and newer ones a promise. It is also rejected when
            // the tool is taken back, and then nobody has to hear about it.
            if let (Ok(registered), Some(signal)) = (
                registered.dyn_into::<Promise>(),
                self.offered.as_ref().map(AbortController::signal),
            ) {
                spawn_local(async move {
                    let result = JsFuture::from(registered).await;
                    if let Err(error) = result.map(drop)
                        && !signal.aborted()
                    {
                        tracing::error!(?error, "a tool was not registered");
                        let text = "The browser did not accept the tools for the assistant.";
                        outbox.send(Message::Failed(text.to_owned()));
                    }
                });
            }
        }
        Ok(())
    }

    /// The function that the browser calls when the assistant uses a tool.
    fn execute(&self, tool: &'static str) -> Execute {
        let (outbox, calls) = (self.outbox.clone(), Rc::clone(&self.calls));
        Closure::new(move |request: JsValue, options: JsValue| {
            let (outbox, calls) = (outbox.clone(), Rc::clone(&calls));
            Promise::new(&mut |resolve, _| {
                let text = JSON::stringify(&request)
                    .ok()
                    .and_then(|text| text.as_string());
                let parsed = text.and_then(|text| serde_json::from_str(&text).ok());
                let id = {
                    let mut calls = calls.borrow_mut();
                    calls.next = calls.next.wrapping_add(1);
                    let id = calls.next;
                    calls.waiting.insert(id, resolve);
                    id
                };
                watch(&options, id, &outbox);
                outbox.send(Message::Asked {
                    id,
                    tool: tool.to_owned(),
                    request: parsed.unwrap_or_default(),
                });
            })
        })
    }

    /// Answers a request. An error is an answer too, because the browser would not tell the
    /// assistant why a promise was rejected.
    pub fn answer(&self, id: RequestId, answer: Answer) -> Result<(), JsValue> {
        let Some(resolve) = self.calls.borrow_mut().waiting.remove(&id) else {
            return Ok(());
        };
        let answer = match answer {
            Ok(result) => json!({ "result": result }),
            Err(problem) => json!({ "problem": problem }),
        };
        resolve.call1(&JsValue::NULL, &JSON::parse(&answer.to_string())?)?;
        Ok(())
    }
}

/// Notices when the assistant does not need the answer any more.
fn watch(options: &JsValue, id: RequestId, outbox: &Outbox) {
    let signal = Reflect::get(options, &"signal".into());
    if let Ok(Ok(signal)) = signal.map(JsCast::dyn_into::<AbortSignal>) {
        let outbox = outbox.clone();
        let aborted = Closure::once_into_js(move || outbox.send(Message::Withdrawn(id)));
        signal.set_onabort(Some(aborted.unchecked_ref()));
    }
}

/// A tool as the browser wants it.
fn describe(tool: &Tool, execute: &JsValue) -> Result<JsValue, JsValue> {
    let output = json!({
        "type": "object",
        "properties": {
            "result": { "description": "What the tool returns, if it worked." },
            "problem": { "type": "string", "description": "Why it did not work." },
        },
    });
    let properties = json!({
        "description": tool.description,
        "inputSchema": tool.request,
        "outputSchema": output,
        "annotations": {
            "readOnlyHint": tool.is_read_only,
            // The names of objects come from files.
            "untrustedContentHint": true,
        },
    });
    let mut described = properties.clone();
    described["name"] = json!(tool.name);
    described["naturalLanguageProperties"] = properties;
    let described = JSON::parse(&described.to_string())?;
    Reflect::set(&described, &"execute".into(), execute)?;
    Ok(described)
}
