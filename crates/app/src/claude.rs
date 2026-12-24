//! The connection with Claude: sends a request and tells what arrives.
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

use crate::host::{Message, Outbox};

/// How the user pays for the answers.
#[derive(Clone, PartialEq, Eq)]
pub enum Access {
    /// A key of the Claude Console, which the user wrote.
    Key(String),
    /// What this computer already has: `ANTHROPIC_API_KEY`, or the sign-in of `ant auth login`.
    /// A page of a browser has none.
    SignIn,
}

/// Without the key, so that it never reaches a log.
impl fmt::Debug for Access {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Key(_) => "Key(..)",
            Self::SignIn => "SignIn",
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
    /// The conversation until now, and the tools.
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
            match connect(&call.access) {
                Ok(client) => listen(&client, &call.request, tell).await,
                Err(error) => tell(Heard::Failed(format!("Claude cannot be used: {error}"))),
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
    }
}

/// Sends a request and tells what arrives, until the answer is complete.
pub async fn listen(client: &Client, request: &MessageCreateParams, tell: impl Fn(Heard)) {
    let messages = client.beta().messages();
    let mut stream = match messages.create_stream(request).accumulate().await {
        Ok(stream) => stream,
        Err(error) => return tell(Heard::Failed(explain(&error))),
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
fn explain(error: &CallError) -> String {
    match error {
        CallError::Api(error) => {
            let said = error.message().unwrap_or("no reason given");
            match error.kind() {
                // It has other causes too, such as an organization that refuses browsers.
                ApiErrorKind::Authentication => format!("Claude did not accept the key: {said}"),
                ApiErrorKind::RateLimit => {
                    format!("The limit of your account is reached. Wait a little: {said}")
                }
                ApiErrorKind::Overloaded => "Claude is very busy. Try again soon.".to_owned(),
                _ => format!("Claude refused the request: {said}"),
            }
        }
        CallError::Timeout(_) => "Claude did not answer in time.".to_owned(),
        CallError::Connection(_) => "Claude cannot be reached. Is there a network?".to_owned(),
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
        let request = MessageCreateParams::new("model", [BetaMessageParam::user("hi")], 100);
        let (client, heard) = (server.client(), RefCell::<Vec<Heard>>::default());
        let tell = |news| heard.borrow_mut().push(news);
        let mut task = pin!(listen(&client, &request, tell));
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
        let access = Access::Key("sk-secret".to_owned());
        assert!(!format!("{access:?}").contains("secret"));
    }
}
