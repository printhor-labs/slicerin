//! Answers the messages of a client.

use std::cell::Cell;
use std::fmt;

use serde_json::{Value, json};
use slicerin_engine::{Effect, ForgetTool, GUIDE, Monitor, Operation, Session, ToolLibrary};

use crate::files::Files;
use crate::protocol::{LEGACY_VERSIONS, Message, Problem, VERSION, identity, response};
use crate::tools::Content;
use crate::viewer::{self, Viewer};
use crate::{resources, tools};

/// What a model should know about files and printing with this server, after [`GUIDE`].
const PRINTING: &str = "\
To print, a usual order is: `list_files`, `import_file`, `inspect_object` and `draw_objects` to understand the \
part; `suggest_orientations` and `compare_alternatives` to decide, with time, material and supports \
from real plans; then `place_object`, `lay_object` or `adjust_settings` to change the document; \
`plan_objects`, `draw_layer` to look at the result, and `save_gcode`. Read the diagnostics of a plan \
and tell the user about them. Every change can be undone with `undo_change`. `save_job_file` keeps \
the result, so that it can be repeated without AI.";

/// What a model should know if the client can show the view in 3D.
const SHOWING: &str = "\
The user sees nothing of the document by itself. After you made or changed an object, call `show_model` \
once, when it is ready for the user, and not after each step. After a plan, call it with the plan, so that the \
user can look at the layers or at the path. You do not see that view: check your work with \
`draw_objects` and `draw_layer` before.";

/// What a model should know before it uses the tools.
fn instructions(has_viewer: bool) -> String {
    if has_viewer {
        format!("{GUIDE}\n{PRINTING}\n{SHOWING}")
    } else {
        format!("{GUIDE}\n{PRINTING}")
    }
}

/// How long a client may keep the lists, in milliseconds. Those of tools never change while the
/// server runs, but it may be replaced by a newer one.
const TOOLS_LAST_MS: u32 = 3_600_000;

/// The name of the question to the user.
const APPROVAL: &str = "approval";

/// The way back to the client while a request is being answered.
pub trait Link {
    /// Sends a notification.
    fn notify(&self, message: &Value);

    /// Whether the client does not want the answer any more.
    fn is_cancelled(&self) -> bool;
}

/// Ignores notifications and never cancels.
impl Link for () {
    fn notify(&self, _: &Value) {}
    fn is_cancelled(&self) -> bool {
        false
    }
}

/// What happens before work of the user is thrown away. Other changes can be undone, and never
/// need a confirmation here. Most clients ask before any change anyway.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Approval {
    /// The user must confirm it. If the client cannot ask, it is not done.
    #[default]
    Ask,
    /// It is done at once.
    Given,
}

/// Offers a document to a client.
pub struct Server {
    session: Session,
    files: Option<Box<dyn Files>>,
    approval: Approval,
    /// Whether the client started with the handshake of older revisions.
    is_legacy: bool,
    /// The view in 3D, if the host has its page.
    viewer: Option<Viewer>,
    /// Whether the client said in the handshake that it can show it.
    can_show: bool,
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("Server")
            .field("approval", &self.approval)
            .field("is_legacy", &self.is_legacy)
            .finish_non_exhaustive()
    }
}

impl Server {
    /// Starts with an empty document. Without files, there are no tools for them.
    pub fn new(files: Option<Box<dyn Files>>, approval: Approval) -> Self {
        Self {
            session: Session::default(),
            files,
            approval,
            is_legacy: false,
            viewer: None,
            can_show: false,
        }
    }

    /// Also offers a view in 3D to clients that can show pages in the conversation. `page` is the HTML of
    /// the viewer, which has everything in one file.
    #[must_use]
    pub fn with_viewer(mut self, page: String) -> Self {
        self.viewer = Some(Viewer::new(page));
        self
    }

    /// Starts with the tools that the user keeps between projects.
    #[must_use]
    pub fn with_tools(mut self, tools: ToolLibrary) -> Self {
        self.session.use_tools(tools);
        self
    }

    /// The tools that the user keeps. The host stores them when they change.
    pub fn tools(&self) -> &ToolLibrary {
        self.session.tools()
    }

    /// Whether the client that sent a message gets the view in 3D.
    fn shows(&self, message: &Message) -> bool {
        self.viewer.is_some() && (self.can_show || viewer::is_possible(message.capabilities()))
    }

    /// Answers a message, or returns nothing if it needs no answer.
    ///
    /// Requests are answered one after another, so a client cannot start more work than one
    /// request at a time.
    pub fn answer(&mut self, text: &str, link: &dyn Link) -> Option<Value> {
        let message = match Message::parse(text) {
            Ok(message) => message,
            Err((id, problem)) => return Some(response(id, Err(problem))),
        };
        // Notifications are about requests, which the host follows.
        let id = message.id.clone()?;
        let outcome = self.result(message, link);
        (!link.is_cancelled()).then(|| response(Some(id), outcome))
    }

    fn result(&mut self, message: Message, link: &dyn Link) -> Result<Value, Problem> {
        if message.method == "initialize" {
            return self.initialize(&message);
        }
        if message.has_version() || !self.is_legacy {
            message.check_version()?;
        }
        let shows = self.shows(&message);
        match message.method.as_str() {
            "server/discover" => Ok(json!({
                "supportedVersions": [VERSION],
                "capabilities": capabilities(),
                "instructions": instructions(shows),
                "ttlMs": TOOLS_LAST_MS,
                "cacheScope": "public",
            })),
            "tools/list" => Ok(json!({
                "tools": tools::list(self.files.is_some(), shows),
                "ttlMs": TOOLS_LAST_MS,
                "cacheScope": "public",
            })),
            "tools/call" => self.call(message, link),
            "resources/list" => Ok(json!({
                "resources": resources::list(&mut self.session)?,
                "ttlMs": 0,
                "cacheScope": "private",
            })),
            "resources/templates/list" => Ok(json!({
                "resourceTemplates": [],
                "ttlMs": TOOLS_LAST_MS,
                "cacheScope": "public",
            })),
            "resources/read" => Ok(json!({
                "contents": match (message.text("uri")?, &self.viewer) {
                    (viewer::URI, Some(viewer)) => viewer.read(),
                    (uri, _) => resources::read(&mut self.session, uri)?,
                },
                "ttlMs": 0,
                "cacheScope": "private",
            })),
            "ping" if self.is_legacy => Ok(json!({})),
            method => Err(Problem::method(method)),
        }
    }

    /// The handshake of older clients. A version that is not known gets the latest one of them,
    /// and the client decides whether to continue.
    fn initialize(&mut self, message: &Message) -> Result<Value, Problem> {
        let requested = message.text("protocolVersion")?;
        let known = LEGACY_VERSIONS.iter().find(|known| **known == requested);
        self.is_legacy = true;
        self.can_show = viewer::is_possible(message.params.get("capabilities"));
        Ok(json!({
            "protocolVersion": known.unwrap_or(&LEGACY_VERSIONS[0]),
            "capabilities": capabilities(),
            "serverInfo": identity(),
            "instructions": instructions(self.shows(message)),
        }))
    }

    fn call(&mut self, mut message: Message, link: &dyn Link) -> Result<Value, Problem> {
        let name = message.text("name")?.to_owned();
        let shows = self.shows(&message);
        let effect = tools::effect(&name, self.files.is_some(), shows);
        let effect = effect.ok_or_else(|| Problem::params(format!("Unknown tool: {name}")))?;
        let arguments = match message.params.remove("arguments") {
            None => serde_json::Map::new(),
            Some(Value::Object(arguments)) => arguments,
            Some(_) => return Err(Problem::params("`arguments` must be an object")),
        };
        let is_forgetting = name == ForgetTool::NAME;
        if effect == Effect::Destructive
            && self.approval == Approval::Ask
            && (is_forgetting || !self.session.is_untouched())
        {
            match answer_of_user(&message) {
                Some("accept") => {}
                Some(_) => return Ok(failed("the user did not allow it")),
                None if message.can_ask_user() => return Ok(question(&name)),
                None if is_forgetting => {
                    return Ok(failed(
                        "this cannot be undone, and this client cannot ask the user. The user can \
                         remove tools in the file with the library",
                    ));
                }
                None => {
                    return Ok(failed(
                        "this replaces the document and cannot be undone, and this client cannot \
                         ask the user. Remove the objects one by one instead, which can be undone",
                    ));
                }
            }
        }
        let progress = Progress {
            link,
            token: message.progress_token(),
            sent: Cell::new(0.0),
        };
        if let Some(viewer) = self.viewer.as_mut().filter(|_| shows)
            && let Some(done) = tools::view(&self.session, viewer, &name, &arguments)
        {
            return Ok(done.map_or_else(|error| failed(&error), succeeded));
        }
        let files = self.files.as_deref_mut();
        let done = tools::call(&mut self.session, files, &name, arguments, &progress);
        Ok(done.map_or_else(|error| failed(&error), succeeded))
    }
}

fn capabilities() -> Value {
    let page = json!({ "mimeTypes": [viewer::PAGE] });
    json!({ "tools": {}, "resources": {}, "extensions": { viewer::EXTENSION: page } })
}

fn failed(problem: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": problem }], "isError": true })
}

fn succeeded(contents: Vec<Content>) -> Value {
    let mut result = json!({ "isError": false });
    let mut blocks = Vec::new();
    for content in contents {
        blocks.push(match content {
            Content::Text(text) => json!({ "type": "text", "text": text }),
            Content::Picture(data) => {
                json!({ "type": "image", "data": data, "mimeType": "image/png" })
            }
            Content::Structured(value) => {
                // As text too, for clients that only read that.
                let text = value.to_string();
                result["structuredContent"] = value;
                json!({ "type": "text", "text": text })
            }
        });
    }
    result["content"] = Value::Array(blocks);
    result
}

/// Asks the client to ask its user.
fn question(tool: &str) -> Value {
    json!({
        "resultType": "input_required",
        "inputRequests": {
            APPROVAL: {
                "method": "elicitation/create",
                "params": {
                    "mode": "form",
                    "message": if tool == ForgetTool::NAME {
                        "Remove a tool from your library in Slicerin? This cannot be undone.".to_owned()
                    } else {
                        format!(
                            "`{tool}` replaces the document in Slicerin. Its objects, settings and \
                             history will be lost. Continue?"
                        )
                    },
                    "requestedSchema": { "type": "object", "properties": {} },
                },
            },
        },
    })
}

/// What the user answered, if they were asked.
fn answer_of_user(message: &Message) -> Option<&str> {
    let answer = message.params.get("inputResponses")?.get(APPROVAL)?;
    Some(answer.get("action").and_then(Value::as_str).unwrap_or(""))
}

/// Tells the client how much is done.
struct Progress<'a> {
    link: &'a dyn Link,
    token: Option<&'a Value>,
    sent: Cell<f64>,
}

impl Monitor for Progress<'_> {
    fn progress(&self, share: f64) {
        /// Fewer messages are enough to follow it.
        const STEP: f64 = 0.02;
        if let Some(token) = self.token.filter(|_| share >= self.sent.get() + STEP) {
            self.sent.set(share);
            self.link.notify(&json!({
                "jsonrpc": "2.0",
                "method": "notifications/progress",
                "params": { "progressToken": token, "progress": share, "total": 1.0 },
            }));
        }
    }

    fn is_cancelled(&self) -> bool {
        self.link.is_cancelled()
    }
}
