//! The messages of the protocol.

use serde_json::{Map, Value, json};

/// The revision of the protocol that is used without a handshake.
pub const VERSION: &str = "2026-07-28";

/// Older revisions, which start with a handshake. The first one is the latest.
pub const LEGACY_VERSIONS: [&str; 2] = ["2025-11-25", "2025-06-18"];

/// Where a request says its version, and what the client can do.
const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
/// Where an answer says who gives it.
const SERVER_KEY: &str = "io.modelcontextprotocol/serverInfo";

/// An error of the protocol itself. What a model can correct is a result instead.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub code: i32,
    pub message: String,
    /// In a box, because it is rare and large.
    pub data: Option<Box<Value>>,
}

impl Problem {
    pub fn parse() -> Self {
        Self::new(-32700, "the message is not JSON")
    }

    pub fn request(message: impl Into<String>) -> Self {
        Self::new(-32600, message)
    }

    pub fn method(name: &str) -> Self {
        Self::new(-32601, format!("there is no method `{name}`"))
    }

    pub fn params(message: impl Into<String>) -> Self {
        Self::new(-32602, message)
    }

    fn version(requested: &str) -> Self {
        Self {
            data: Some(Box::new(
                json!({ "supported": [VERSION], "requested": requested }),
            )),
            ..Self::new(-32022, "Unsupported protocol version")
        }
    }

    fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }
}

/// A request that expects an answer, or a notification without `id`.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub id: Option<Value>,
    pub method: String,
    pub params: Map<String, Value>,
}

impl Message {
    /// Reads a message. With an error comes the identifier, if it could be read.
    ///
    /// # References
    ///
    /// - [JSON-RPC 2.0](https://www.jsonrpc.org/specification)
    pub fn parse(text: &str) -> Result<Self, (Option<Value>, Problem)> {
        let value: Value = serde_json::from_str(text).map_err(|_| (None, Problem::parse()))?;
        let Value::Object(mut fields) = value else {
            return Err((None, Problem::request("a message must be an object")));
        };
        let id = fields.remove("id");
        if id.as_ref().is_some_and(|id| !is_identifier(id)) {
            let problem = Problem::request("`id` must be a string or an integer");
            return Err((None, problem));
        }
        let wrong = |message: &str| Err((id.clone(), Problem::request(message)));
        if fields.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return wrong("`jsonrpc` must be \"2.0\"");
        }
        let Some(Value::String(method)) = fields.remove("method") else {
            return wrong("`method` must be a string");
        };
        let params = match fields.remove("params") {
            None => Map::new(),
            Some(Value::Object(params)) => params,
            Some(_) => return wrong("`params` must be an object"),
        };
        Ok(Self { id, method, params })
    }

    fn meta(&self, key: &str) -> Option<&Value> {
        self.params.get("_meta")?.get(key)
    }

    /// Checks the version that a request without a handshake must have.
    pub fn check_version(&self) -> Result<(), Problem> {
        match self.meta(VERSION_KEY) {
            Some(Value::String(version)) if version == VERSION => {}
            Some(Value::String(version)) => return Err(Problem::version(version)),
            _ => {
                let text = format!(
                    "`_meta` needs `{VERSION_KEY}`, such as {VERSION}. Older clients start with \
                     `initialize`"
                );
                return Err(Problem::params(text));
            }
        }
        let is_object = self.meta(CAPABILITIES_KEY).is_some_and(Value::is_object);
        is_object
            .then_some(())
            .ok_or_else(|| Problem::params(format!("`_meta` needs `{CAPABILITIES_KEY}`")))
    }

    /// Whether the message says its version, so it does not depend on a handshake.
    pub fn has_version(&self) -> bool {
        self.meta(VERSION_KEY).is_some()
    }

    /// What the client can do, if the message says it.
    pub fn capabilities(&self) -> Option<&Value> {
        self.meta(CAPABILITIES_KEY)
    }

    /// Whether the client can ask its user to confirm something.
    pub fn can_ask_user(&self) -> bool {
        let capabilities = self.meta(CAPABILITIES_KEY);
        let asking = capabilities.and_then(|capabilities| capabilities.get("elicitation"));
        // Without any mode, it is the one with a form.
        let modes = asking.and_then(Value::as_object);
        modes.is_some_and(|modes| modes.is_empty() || modes.contains_key("form"))
    }

    /// Where to send the progress, if the client wants it.
    pub fn progress_token(&self) -> Option<&Value> {
        self.meta("progressToken").filter(|id| is_identifier(id))
    }

    /// A parameter that must be a text.
    pub fn text(&self, name: &str) -> Result<&str, Problem> {
        let text = self.params.get(name).and_then(Value::as_str);
        text.ok_or_else(|| Problem::params(format!("`{name}` must be a string")))
    }
}

fn is_identifier(value: &Value) -> bool {
    value.is_string() || value.is_i64() || value.is_u64()
}

/// Who the server is.
pub fn identity() -> Value {
    json!({
        "name": "slicerin",
        "title": "Slicerin",
        "version": env!("CARGO_PKG_VERSION"),
    })
}

/// The answer to a request.
pub fn response(id: Option<Value>, outcome: Result<Value, Problem>) -> Value {
    let mut message = Map::from_iter([("jsonrpc".to_owned(), json!("2.0"))]);
    if let Some(id) = id {
        message.insert("id".to_owned(), id);
    }
    match outcome {
        Ok(mut result) => {
            if let Value::Object(fields) = &mut result {
                let complete = || json!("complete");
                fields.entry("resultType").or_insert_with(complete);
                let meta = json!({ SERVER_KEY: identity() });
                fields.insert("_meta".to_owned(), meta);
            }
            message.insert("result".to_owned(), result);
        }
        Err(Problem {
            code,
            message: text,
            data,
        }) => {
            let mut error = json!({ "code": code, "message": text });
            if let (Some(data), Value::Object(fields)) = (data, &mut error) {
                fields.insert("data".to_owned(), *data);
            }
            message.insert("error".to_owned(), error);
        }
    }
    Value::Object(message)
}
