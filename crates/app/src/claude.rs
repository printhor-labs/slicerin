//! The connection with Claude: sends a request and tells what arrives. A server of the user that
//! understands the same interface can take the place of Claude.
//!
//! It uses the official SDK, with `fetch` in the browser and with a thread in the native window.
//! What the conversation is about is not decided here, but in [`chat`](crate::chat).
//!
//! # References
//!
//! - [Messages API](https://platform.claude.com/docs/en/api/messages)
//! - [Requests sent from a browser](https://platform.claude.com/docs/en/manage-claude/authentication#browser-based-applications)

use std::fmt;

use anthropic::error::StreamError;
use anthropic::types::beta::messages::{
    BetaContentBlockDelta, BetaContentBlockStartEventContentBlock, BetaMessage,
    BetaMessageStreamEvent, MessageCreateParams,
};
use anthropic::{ApiErrorKind, CallError, Client, ClientBuilder, ConfigError};
use futures_util::future::{AbortHandle, abortable};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::host::{Message, Outbox};

/// How the user pays for the answers.
#[derive(Clone, PartialEq, Eq)]
pub enum Access {
    /// A key of the Claude Console, which the user wrote.
    Key(String),
    /// What this computer already has: `ANTHROPIC_API_KEY`, or the sign-in of `ant auth login`.
    /// A page of a browser has none.
    SignIn,
    /// Another server, which does not cost anything here.
    Server(Server),
}

/// A server of the user with the Messages API, such as one on their own network.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    address: String,
    key: String,
}

impl Server {
    /// A server at an address such as `http://localhost:8080`, or `None` if that is not one. The
    /// key may be empty. `/v1` or `/docs` at the end, as in the address of its documentation, are
    /// left out.
    pub fn new(address: &str, key: &str) -> Option<Self> {
        let address = address.trim();
        let (scheme, rest) = address.split_once("://").unwrap_or(("http", address));
        let mut rest = rest.trim_end_matches('/');
        for end in ["/v1", "/docs"] {
            rest = rest.strip_suffix(end).unwrap_or(rest);
        }
        let is_valid = ["http", "https"].contains(&scheme)
            && !rest.is_empty()
            && !rest.starts_with(['/', ':'])
            && !rest.contains("://")
            && !rest.contains(|letter: char| letter.is_whitespace() || "?#@".contains(letter));
        is_valid.then(|| Self {
            address: format!("{scheme}://{rest}"),
            key: key.trim().to_owned(),
        })
    }

    /// The address and the key.
    pub fn parts(&self) -> [&str; 2] {
        [&self.address, &self.key]
    }

    /// The name of the computer.
    fn host(&self) -> &str {
        let (_, rest) = self.address.split_once("://").unwrap_or_default();
        let host = rest.split('/').next().unwrap_or_default();
        host.rsplit_once(':').map_or(host, |(host, _)| host)
    }
}

/// Without the key.
impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.address)
    }
}

impl Access {
    /// What the user calls whoever answers: Claude, or the name of the server.
    pub fn name(&self) -> &str {
        match self {
            Self::Key(_) | Self::SignIn => "Claude",
            Self::Server(server) => server.host(),
        }
    }
}

/// Without the key, so that it never reaches a log.
impl fmt::Debug for Access {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Key(_) => "Key(..)",
            Self::SignIn => "SignIn",
            Self::Server(_) => "Server(..)",
        })
    }
}

/// Tells the calls apart, so that what a stopped one still says can be ignored.
pub type CallId = u32;

/// A request to Claude.
#[derive(Debug, Clone)]
pub struct Call {
    /// Which call it is.
    pub id: CallId,
    /// Who pays.
    pub access: Access,
    /// The conversation until now, and the tools. If the name of the model is empty, the server
    /// is asked for one.
    pub request: MessageCreateParams,
}

/// What arrives after a [`Call`].
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    /// The next piece of the answer.
    Text(String),
    /// The next piece of a note about what it is doing.
    Note(String),
    /// It started to write the request for a tool with this name.
    Preparing(String),
    /// The whole answer. Nothing follows.
    Done(Box<BetaMessage>),
    /// It did not work. Nothing follows.
    Failed(String),
}

/// Calls Claude without stopping the interface. What arrives is sent as [`Message::Claude`].
#[derive(Debug)]
pub struct Caller {
    outbox: Outbox,
    current: Option<AbortHandle>,
}

impl Caller {
    /// Creates a caller that sends what it hears to `outbox`.
    pub fn new(outbox: Outbox) -> Self {
        Self {
            outbox,
            current: None,
        }
    }

    /// Starts a call and stops the previous one.
    pub fn call(&mut self, call: Call) {
        self.stop();
        let outbox = self.outbox.clone();
        let (task, handle) = abortable(async move {
            let id = call.id;
            let tell = |heard| outbox.send(Message::Claude(id, heard));
            let who = call.access.name();
            match connect(&call.access) {
                Ok(client) => listen(&client, who, call.request, tell).await,
                Err(error) => tell(Heard::Failed(format!("{who} cannot be used: {error}"))),
            }
        });
        self.current = Some(handle);
        let task = async {
            // The error only says that it was stopped.
            let _ = task.await;
        };
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(task);
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread();
            match { runtime }.enable_all().build() {
                Ok(runtime) => runtime.block_on(task),
                Err(error) => tracing::error!(%error, "cannot call Claude"),
            }
        });
    }

    /// Stops the call, if there is one. This also closes its connection.
    pub fn stop(&mut self) {
        if let Some(current) = self.current.take() {
            current.abort();
        }
    }
}

fn connect(access: &Access) -> Result<Client, ConfigError> {
    match access {
        // The user writes the key into their own page, so nobody else can read it there.
        Access::Key(key) => Client::builder()
            .api_key(key.as_str())
            .dangerously_allow_browser(cfg!(target_arch = "wasm32"))
            .build(),
        Access::SignIn => ClientBuilder::from_env().build(),
        Access::Server(server) => {
            // Nothing of the environment is used, so that no other key goes there.
            let client = Client::builder().base_url(server.address.as_str());
            // Another attempt would wait behind the first one.
            let client = client.max_retries(0);
            let client = if server.key.is_empty() {
                client.without_auth()
            } else {
                client.api_key(server.key.as_str())
            };
            let is_page = cfg!(target_arch = "wasm32");
            client.dangerously_allow_browser(is_page).build()
        }
    }
}

/// The first model of a server that writes text.
async fn first_model(client: &Client) -> Result<Option<String>, CallError> {
    let list: Value = client.get("/v1/models").await?;
    let models = list["data"].as_array().into_iter().flatten();
    // Some servers say what each model is for.
    let mut writers = models.filter(|model| {
        let task = model.get("task").and_then(Value::as_str);
        task.is_none_or(|task| task == "text-generation")
    });
    let id = writers.find_map(|model| model["id"].as_str());
    Ok(id.map(str::to_owned))
}

/// Sends a request to `who` and tells what arrives, until the answer is complete.
pub async fn listen(
    client: &Client,
    who: &str,
    mut request: MessageCreateParams,
    tell: impl Fn(Heard),
) {
    if request.model.as_str().is_empty() {
        match first_model(client).await {
            Ok(Some(model)) => request.model = model.into(),
            Ok(None) => {
                let text = format!("{who} has no model that writes text.");
                return tell(Heard::Failed(text));
            }
            Err(error) => return tell(Heard::Failed(explain(&error, who))),
        }
    }
    let messages = client.beta().messages();
    let mut stream = match messages.create_stream(&request).accumulate().await {
        Ok(stream) => stream,
        Err(error) => return tell(Heard::Failed(explain(&error, who))),
    };
    loop {
        match stream.try_next().await {
            Ok(Some(event)) => {
                if let Some(heard) = news(event) {
                    tell(heard);
                }
            }
            Ok(None) => break,
            Err(error) => return tell(Heard::Failed(explain_stream(&error))),
        }
    }
    tell(match stream.final_message().await {
        Ok(message) => Heard::Done(Box::new(message)),
        Err(error) => Heard::Failed(explain_stream(&error)),
    });
}

/// What an event means to the user.
fn news(event: BetaMessageStreamEvent) -> Option<Heard> {
    match event {
        BetaMessageStreamEvent::ContentBlockStart(start) => match start.content_block {
            BetaContentBlockStartEventContentBlock::ToolUse(tool) => {
                Some(Heard::Preparing(tool.name))
            }
            _ => None,
        },
        BetaMessageStreamEvent::ContentBlockDelta(piece) => match piece.delta {
            BetaContentBlockDelta::Text(piece) => Some(Heard::Text(piece.text)),
            BetaContentBlockDelta::Thinking(piece) => Some(Heard::Note(piece.thinking)),
            _ => None,
        },
        _ => None,
    }
}

/// Says what went wrong and what the user can do.
fn explain(error: &CallError, who: &str) -> String {
    match error {
        CallError::Api(error) => {
            let said = error.message().unwrap_or("no reason given");
            match error.kind() {
                // It has other causes too, such as an organization that refuses browsers.
                ApiErrorKind::Authentication => format!("{who} did not accept the key: {said}"),
                ApiErrorKind::RateLimit => {
                    format!("The limit of your account is reached. Wait a little: {said}")
                }
                ApiErrorKind::Overloaded => format!("{who} is very busy. Try again soon."),
                _ => format!("{who} refused the request: {said}"),
            }
        }
        CallError::Timeout(_) => format!("{who} did not answer in time."),
        CallError::Connection(_) if who == "Claude" => {
            "Claude cannot be reached. Is there a network?".to_owned()
        }
        // A browser does not say which of both it is.
        CallError::Connection(_) => format!(
            "{who} cannot be reached. It has to be running, and to allow requests from other pages \
             (CORS) if this is a browser."
        ),
        _ => format!("The request did not work: {error}"),
    }
}

fn explain_stream(error: &StreamError) -> String {
    match error {
        StreamError::Timeout(_) | StreamError::Connection(_) => {
            "The connection was lost before the answer was complete.".to_owned()
        }
        _ => format!("The answer stopped: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use anthropic::transport::TransportError;
    use anthropic::transport::mock::MockHttpClient;
    use anthropic::types::beta::messages::{BetaMessageParam, BetaToolUseBlockParam};
    use anthropic::types::shared::ErrorType;
    use serde_json::json;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    /// What arrives from a server that is not real, which never makes anyone wait.
    fn heard(server: &MockHttpClient) -> Vec<Heard> {
        heard_from(server, "model")
    }

    fn heard_from(server: &MockHttpClient, model: &str) -> Vec<Heard> {
        let request = MessageCreateParams::new(model, [BetaMessageParam::user("hi")], 100);
        let (client, heard) = (server.client(), RefCell::<Vec<Heard>>::default());
        let tell = |news| heard.borrow_mut().push(news);
        let mut task = pin!(listen(&client, "Claude", request, tell));
        let mut context = Context::from_waker(Waker::noop());
        for _ in 0..1000 {
            if task.as_mut().poll(&mut context) == Poll::Ready(()) {
                return heard.take();
            }
        }
        panic!("it never ends");
    }

    #[test]
    fn an_answer_arrives_in_pieces_and_then_whole() {
        let tool = BetaToolUseBlockParam::builder()
            .id("1")
            .name("list_objects");
        let content = vec![
            anthropic::types::beta::messages::BetaContentBlockParam::text("Let me see."),
            tool.input(json!({ "a": 1 })).build().into(),
        ];
        let answer = BetaMessage::mock(content);
        let server = MockHttpClient::new();
        server.push_message_stream(answer);
        let heard = heard(&server);
        let text: String = heard
            .iter()
            .filter_map(|news| match news {
                Heard::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "Let me see.");
        assert!(heard.contains(&Heard::Preparing("list_objects".to_owned())));
        let Some(Heard::Done(answer)) = heard.last() else {
            panic!("{heard:?}");
        };
        let tool = answer.tool_uses().next().unwrap();
        assert_eq!(tool.input, json!({ "a": 1 }));
    }

    #[test]
    fn problems_are_explained() {
        let said = |prepare: &dyn Fn(&MockHttpClient)| {
            let server = MockHttpClient::new();
            // It tries again by itself when that may help.
            for _ in 0..5 {
                prepare(&server);
            }
            match &heard(&server)[..] {
                [Heard::Failed(text)] => text.clone(),
                other => panic!("{other:?}"),
            }
        };
        let refused = said(&|server| {
            server.push_api_error(401, ErrorType::Authentication, "invalid x-api-key");
        });
        assert_eq!(refused, "Claude did not accept the key: invalid x-api-key");
        let lost = said(&|server| {
            server.push_error(TransportError::connect("no route"));
        });
        assert!(lost.contains("network"), "{lost}");
    }

    #[test]
    fn a_key_never_reaches_a_log() {
        let server = Server::new("cellar:80", "sk-secret").unwrap();
        assert!(!format!("{server:?}").contains("secret"));
        for access in [Access::Key("sk-secret".to_owned()), Access::Server(server)] {
            assert!(!format!("{access:?}").contains("secret"));
        }
    }

    #[test]
    fn a_server_has_an_address_and_a_name() {
        for (text, address, name) in [
            (" http://cellar:1111/docs/ ", "http://cellar:1111", "cellar"),
            ("cellar:1111", "http://cellar:1111", "cellar"),
            (
                "https://ai.example/a/v1",
                "https://ai.example/a",
                "ai.example",
            ),
        ] {
            let server = Server::new(text, " key ").unwrap();
            assert_eq!(
                (server.address.as_str(), server.key.as_str()),
                (address, "key")
            );
            assert_eq!(Access::Server(server).name(), name);
        }
        for text in [
            "",
            "http://",
            "ftp://a",
            "a b",
            "http://me:secret@a",
            "http://ahttp://b",
            "http://:80",
        ] {
            assert_eq!(Server::new(text, ""), None, "{text}");
        }
    }

    #[test]
    fn a_server_is_asked_for_its_model() {
        let server = MockHttpClient::new();
        let models = r#"{"data":[{"id":"vectors","task":"embeddings"},{"id":"small"}]}"#;
        server.push_json(200, models);
        server.push_message_stream(BetaMessage::mock("Hello"));
        let heard = heard_from(&server, "");
        assert!(matches!(heard.last(), Some(Heard::Done(_))), "{heard:?}");
        let requests = server.requests();
        assert_eq!(requests[0].uri.path(), "/v1/models");
        let sent = String::from_utf8_lossy(&requests[1].body).into_owned();
        assert!(sent.contains(r#""model":"small""#), "{sent}");
    }
}
