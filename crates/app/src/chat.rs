//! The conversation with Claude, without any drawing or network. A server of the user can take the
//! place of Claude: it gets fewer and simpler tools ([`simple`](crate::simple)).
//!
//! Claude answers, or asks for tools. Each tool is an operation on the document. Its result goes
//! back, and so on until there is nothing left to do. The interface asks [`Chat::take_call`] and
//! [`Chat::take_tool`] for what has to happen next, and brings back what came of it.
//!
//! The history only grows, because Claude checks that its earlier thoughts are still where they
//! were. A turn that failed is cut off at its beginning.
//!
//! # References
//!
//! - [Tool use](https://platform.claude.com/docs/en/agents-and-tools/tool-use/overview)

use std::collections::VecDeque;

use anthropic::types::beta::messages::{
    BetaBase64ImageSource, BetaBase64ImageSourceMediaType, BetaCacheControl,
    BetaCompact20260112Edit, BetaContentBlock, BetaContextManagementConfig, BetaEffortLevel,
    BetaFallbacksParam, BetaImageBlockParam, BetaMessage, BetaMessageParam, BetaOutputConfig,
    BetaStopReason, BetaTextBlockParam, BetaThinkingConfigAdaptive, BetaThinkingDisplayMode,
    BetaTool, BetaToolInputSchema, BetaToolResultBlockParam, BetaToolResultBlockParamContentItem,
    BetaToolUseBlock, MessageCreateParams,
};
use serde_json::Value;
use slicerin_engine::{GUIDE, Operation as _, RecipeResponse, UndoChange};

use crate::assistant::{self, Answer};
use crate::claude::{Access, Call, CallId, Heard};
use crate::simple::{self, Workbench};

/// The model.
const MODEL: &str = "claude-opus-5-6";

/// The longest answer, in tokens, including thoughts and requests for tools.
const LONGEST_ANSWER: i64 = 64_000;

/// How often Claude may use tools before the user has to say something, because each time costs.
const MOST_ROUNDS: usize = 60;

/// The longest result of a tool, in bytes. A longer one would fill the conversation.
const LONGEST_RESULT: usize = 100_000;

/// The longest answer of a server of the user, in tokens. A small model that writes more than this
/// repeats itself.
const LONGEST_OF_SERVER: i64 = 2000;

/// How often such a model may use tools. It does not notice when it goes in circles.
const MOST_ROUNDS_OF_SERVER: usize = 12;

/// The longest result of a tool for it, in bytes. It reads slowly.
const LONGEST_RESULT_OF_SERVER: usize = 8000;

/// How many mistakes in a row such a model may make with tools. To send the same request again
/// counts as two, because it will do that for ever.
const MOST_MISTAKES: usize = 4;

/// How a small model writes a request for a tool. The server could not read the one that is still
/// in the text.
const UNREAD_TOOL: &str = "<function";

/// Features of the interface that are not in all versions of it.
const BETAS: [&str; 3] = [
    // Another model answers if this one declines.
    "server-side-fallback-2026-07-01",
    // A long conversation is summarized.
    "compact-2026-01-12",
    // Notes about what it is doing.
    "thinking-display-updates-2026-08-18",
];

/// What Claude should know about this app, after [`GUIDE`].
const HERE: &str = "\
You are in a chat next to the scene of the app, and the user watches the document while you change \
it. The user can change it as well, so look again with `list_objects` before you rely on what you \
remember. The user opens models with the button “Choose files…” or “Add…” on the page “Model”, or by dropping them on the window, and \
saves the result with “Download G-code” and “Save job” on the page “Slice”; you cannot do that.
Before you say that a part is finished, look at it with `draw_objects`. To print, a usual order is: \
`inspect_object`; `suggest_orientations` and `compare_alternatives` to decide; `lay_object`, \
`place_object` or `adjust_settings` to change the document; `slice_objects`, which shows the layers \
to the user; and `draw_layer` when you need to see one. Tell the user about warnings.
Answer in the language of the user. Be brief: say what you made or found, with the dimensions that \
matter, and what you are not sure about. The chat only shows plain text, so write short paragraphs \
or lines that start with “- ”, without tables, headings, emoji or arrows.";

/// Something in the conversation that the user sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// What the user wrote.
    User(String),
    /// What Claude answered.
    Claude(String),
    /// What Claude said about its work in the meantime.
    Note(String),
    /// A tool that Claude used.
    Tool {
        /// Its name.
        name: String,
        /// How it went.
        state: ToolState,
    },
    /// Why the conversation stopped.
    Problem(String),
}

/// How the use of a tool went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolState {
    /// It has not ended.
    Running,
    /// It worked.
    Done,
    /// It did not. Claude knows why and may correct it.
    Failed(String),
}

/// A tool that Claude wants to use.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    /// Its name.
    pub name: String,
    /// The request.
    pub request: Value,
}

/// How many tokens the conversation needed, which the account of the user pays for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    /// Read by Claude for the first time.
    pub read: i64,
    /// Read again, which costs much less.
    pub read_again: i64,
    /// Written by Claude.
    pub written: i64,
}

#[derive(Debug, Default)]
enum Phase {
    /// The user can write.
    #[default]
    Idle,
    /// A call has to be made.
    Ready,
    /// A call is running.
    Listening,
    /// Tools are used, one after the other.
    Working(Box<Work>),
}

/// The tools of one answer.
#[derive(Debug)]
struct Work {
    waiting: VecDeque<BetaToolUseBlock>,
    /// The one that was taken.
    current: Option<BetaToolUseBlock>,
    results: Vec<BetaToolResultBlockParam>,
}

/// A conversation.
#[derive(Debug, Default)]
pub struct Chat {
    access: Option<Access>,
    /// What Claude has to know.
    history: Vec<BetaMessageParam>,
    /// Length of the history before the last message of the user.
    turn: usize,
    /// What the user sees.
    entries: Vec<Entry>,
    phase: Phase,
    calls: CallId,
    rounds: usize,
    /// Requests of a server since the user said something that are of no use a second time, and
    /// why they failed.
    tried: Vec<(ToolCall, Option<String>)>,
    /// How the parts were made that a server made.
    bench: Workbench,
    /// The mistakes of a server with tools, one after another.
    mistakes: usize,
    usage: Usage,
    can_retry: bool,
    /// Whether the last change of the document is one of the model.
    pub may_undo: bool,
}

impl Chat {
    /// Uses this access from now on. The conversation starts again, because its thoughts belong to
    /// the account.
    pub fn connect(&mut self, access: Access) {
        self.clear();
        self.access = Some(access);
    }

    /// Forgets the access and the conversation.
    pub fn disconnect(&mut self) {
        self.clear();
        self.access = None;
    }

    /// The access, if the user gave one.
    pub fn access(&self) -> Option<&Access> {
        self.access.as_ref()
    }

    /// Starts a new conversation.
    pub fn clear(&mut self) {
        *self = Self {
            access: self.access.take(),
            // What the previous call still says is not for this conversation.
            calls: self.calls,
            // The document stays.
            bench: std::mem::take(&mut self.bench),
            ..Self::default()
        };
    }

    /// The conversation.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// What it needed.
    pub fn usage(&self) -> Usage {
        self.usage
    }

    /// Who answers: Claude, or the name of a server.
    pub fn name(&self) -> &str {
        self.access.as_ref().map_or("Claude", Access::name)
    }

    /// Whether a server of the user answers.
    pub fn is_on_server(&self) -> bool {
        matches!(self.access, Some(Access::Server(_)))
    }

    /// Whether Claude has not finished.
    pub fn is_busy(&self) -> bool {
        !matches!(self.phase, Phase::Idle)
    }

    /// Whether the last message can be sent again.
    pub fn can_retry(&self) -> bool {
        self.can_retry && !self.is_busy()
    }

    /// Says something to Claude.
    #[cfg(test)]
    fn say(&mut self, text: &str) {
        self.say_about(text, &[]);
    }

    /// Says something to Claude. A server also hears which objects there are, with their numbers,
    /// because a small model would ask for them first, or guess.
    pub fn say_about(&mut self, text: &str, objects: &[(u32, &str)]) {
        let text = text.trim();
        if text.is_empty() || self.is_busy() || self.access.is_none() {
            return;
        }
        self.turn = self.history.len();
        let heard = if self.is_on_server() {
            simple::with_objects(text, objects)
        } else {
            text.to_owned()
        };
        self.history.push(BetaMessageParam::user(heard));
        self.entries.push(Entry::User(text.to_owned()));
        self.rounds = 0;
        self.mistakes = 0;
        self.tried.clear();
        self.phase = Phase::Ready;
    }

    /// Goes on after a problem.
    pub fn retry(&mut self) {
        if self.can_retry() {
            self.phase = Phase::Ready;
        }
    }

    /// Stops Claude. The tools that were already used stay used, and Claude knows it.
    pub fn stop(&mut self) {
        match std::mem::take(&mut self.phase) {
            Phase::Idle => return,
            Phase::Ready | Phase::Listening => {}
            Phase::Working(mut work) => {
                // Every request for a tool needs a result.
                let open = work.current.take().into_iter().chain(work.waiting);
                let stopped = open.map(|tool| tool.error_result("the user stopped it"));
                work.results.extend(stopped);
                self.history.push(BetaMessageParam::user(work.results));
            }
        }
        self.end_tools("stopped");
        let text = format!("You stopped {}.", self.name());
        self.fail(text, true);
    }

    /// The call that has to be made now, once.
    pub fn take_call(&mut self) -> Option<Call> {
        if !matches!(self.phase, Phase::Ready) {
            return None;
        }
        let access = self.access.clone()?;
        self.phase = Phase::Listening;
        self.can_retry = false;
        self.calls = self.calls.wrapping_add(1);
        Some(Call {
            id: self.calls,
            request: match access {
                Access::Server(_) => request_to_server(self.history.clone()),
                Access::Key(_) | Access::SignIn => request(self.history.clone()),
            },
            access,
        })
    }

    /// The tool that has to be used now, once. [`answer`](Self::answer) takes the result.
    /// `recipe_of` tells how an object of the document is made.
    pub fn take_tool_with(
        &mut self,
        recipe_of: &mut dyn FnMut(u32) -> Option<RecipeResponse>,
    ) -> Option<ToolCall> {
        loop {
            let mut call = self.next_tool()?;
            if !self.is_on_server() {
                return Some(call);
            }
            // Undoing twice is not the same as once, and it ends with the changes of the model.
            let mut tried = self.tried.iter().filter(|_| call.name != UndoChange::NAME);
            if let Some((_, error)) = tried.find(|(tried, _)| *tried == call) {
                let error = match error {
                    Some(error) => format!(
                        "this is the same request as before, and it failed again: {error}. Change it"
                    ),
                    None => "this is already done; do not do it again".to_owned(),
                };
                self.mistakes += 1;
                self.answer(Err(error));
                continue;
            }
            // A small model sometimes starts with it, and the part of the user would be gone.
            if call.name == UndoChange::NAME && !self.may_undo {
                let error = "the user made the last change, not you, so you cannot undo it. Do what \
                             the user asked for with another tool";
                self.answer(Err(error.to_owned()));
                continue;
            }
            match self.bench.translate(&call.name, call.request, recipe_of) {
                Ok((name, request)) => {
                    call.name = name;
                    call.request = request;
                    return Some(call);
                }
                Err(error) => self.answer(Err(error)),
            }
        }
    }

    #[cfg(test)]
    fn take_tool(&mut self) -> Option<ToolCall> {
        self.take_tool_with(&mut |_| None)
    }

    fn next_tool(&mut self) -> Option<ToolCall> {
        let Phase::Working(work) = &mut self.phase else {
            return None;
        };
        if work.current.is_some() {
            return None;
        }
        let tool = work.waiting.pop_front()?;
        let call = ToolCall {
            name: tool.name.clone(),
            request: tool.input.clone(),
        };
        work.current = Some(tool);
        Some(call)
    }

    /// Takes what a tool returned.
    pub fn answer(&mut self, answer: Answer) {
        let longest = if self.is_on_server() {
            LONGEST_RESULT_OF_SERVER
        } else {
            LONGEST_RESULT
        };
        let Phase::Working(work) = &mut self.phase else {
            return;
        };
        let Some(tool) = work.current.take() else {
            return;
        };
        let answer = answer.and_then(|value| {
            let is_short = without_picture(&value).to_string().len() <= longest;
            let long = "the answer is too long for the conversation; ask for less";
            is_short.then_some(value).ok_or_else(|| long.to_owned())
        });
        let answer = if longest == LONGEST_RESULT_OF_SERVER {
            let request = ToolCall {
                name: tool.name.clone(),
                request: tool.input.clone(),
            };
            let is_known = self.tried.iter().any(|(tried, _)| *tried == request);
            match &answer {
                Ok(_) => self.mistakes = 0,
                Err(_) => self.mistakes += 1,
            }
            if !is_known && (answer.is_err() || simple::is_making(&tool.name)) {
                self.tried.push((request, answer.as_ref().err().cloned()));
            }
            answer.map(|answer| simple::shorten_answer(&tool.name, answer))
        } else {
            answer
        };
        let state = match &answer {
            Ok(_) => ToolState::Done,
            Err(error) => ToolState::Failed(error.clone()),
        };
        work.results.push(match answer {
            Ok(value) => tool.result(contents(value)),
            Err(error) => tool.error_result(error),
        });
        let is_finished = work.waiting.is_empty();
        let mut entries = self.entries.iter_mut();
        let running = entries.find_map(|entry| match entry {
            Entry::Tool { state, .. } if *state == ToolState::Running => Some(state),
            _ => None,
        });
        if let Some(running) = running {
            *running = state;
        }
        if !is_finished {
            return;
        }
        let results = std::mem::take(&mut work.results);
        self.history.push(BetaMessageParam::user(results));
        self.go_on();
    }

    /// Lets the model go on after it used tools, unless it has done so many times.
    fn go_on(&mut self) {
        let most = if self.is_on_server() {
            MOST_ROUNDS_OF_SERVER
        } else {
            MOST_ROUNDS
        };
        self.rounds += 1;
        if self.mistakes >= MOST_MISTAKES {
            self.phase = Phase::Idle;
            self.mistakes = 0;
            let text = format!(
                "{} makes the same mistakes again and again, so it was stopped. Ask for one piece \
                 after another, with its size.",
                self.name()
            );
            self.fail(text, true);
        } else if self.rounds < most {
            self.phase = Phase::Ready;
        } else {
            self.phase = Phase::Idle;
            self.rounds = 0;
            let text = format!("{} has used tools {most} times. Go on?", self.name());
            self.fail(text, true);
        }
    }

    /// A server says that there is a request for a tool, but could not read it: it is only text.
    fn ask_again(&mut self, message: BetaMessage) {
        if let Some(Entry::Claude(text)) = self.entries.last_mut()
            && let Some(start) = text.find(UNREAD_TOOL)
        {
            text.truncate(start);
        }
        // An empty answer would be refused.
        if message.content.iter().any(
            |block| matches!(block, BetaContentBlock::Text(text) if !text.text.trim().is_empty()),
        ) {
            self.history.push(echo(message));
        }
        self.history.push(BetaMessageParam::user(simple::ASK_AGAIN));
        self.go_on();
    }

    /// Takes what a call says, unless it was stopped.
    pub fn hear(&mut self, id: CallId, heard: Heard) {
        if id != self.calls || !matches!(self.phase, Phase::Listening) {
            return;
        }
        match heard {
            Heard::Text(piece) => match self.entries.last_mut() {
                Some(Entry::Claude(text)) => text.push_str(&piece),
                _ => self.entries.push(Entry::Claude(piece)),
            },
            Heard::Note(piece) => match self.entries.last_mut() {
                Some(Entry::Note(text)) => text.push_str(&piece),
                _ => self.entries.push(Entry::Note(piece)),
            },
            Heard::Preparing(name) => {
                let state = ToolState::Running;
                self.entries.push(Entry::Tool { name, state });
            }
            Heard::Done(message) => self.finish(*message),
            Heard::Failed(error) => {
                self.phase = Phase::Idle;
                self.end_tools("stopped");
                self.fail(error, true);
            }
        }
        // Without its notes, the beginning of a thought is empty.
        let is_blank = |entry: &Entry| match entry {
            Entry::Claude(text) | Entry::Note(text) => text.trim().is_empty(),
            _ => false,
        };
        let last = self.entries.len().saturating_sub(1);
        let mut index = 0;
        self.entries.retain(|entry| {
            index += 1;
            index > last || !is_blank(entry)
        });
    }

    /// Takes a whole answer.
    fn finish(&mut self, message: BetaMessage) {
        self.phase = Phase::Idle;
        let usage = &message.usage;
        self.usage.read += usage.input_tokens + usage.cache_creation_input_tokens.unwrap_or(0);
        self.usage.read_again += usage.cache_read_input_tokens.unwrap_or(0);
        self.usage.written += usage.output_tokens;
        let problem = match &message.stop_reason {
            Some(BetaStopReason::ToolUse) => {
                let waiting: VecDeque<_> = message.tool_uses().cloned().collect();
                self.match_tools(&waiting);
                if waiting.is_empty() && self.is_on_server() {
                    return self.ask_again(message);
                }
                self.history.push(echo(message));
                self.phase = if waiting.is_empty() {
                    Phase::Ready
                } else {
                    Phase::Working(Box::new(Work {
                        waiting,
                        current: None,
                        results: Vec::new(),
                    }))
                };
                return;
            }
            Some(BetaStopReason::PauseTurn | BetaStopReason::Compaction) => {
                self.history.push(echo(message));
                self.phase = Phase::Ready;
                return;
            }
            Some(BetaStopReason::EndTurn | BetaStopReason::StopSequence) => {
                let echo = echo(message);
                self.history.push(echo);
                return self.end_tools("not used");
            }
            // The answers below are not complete, so they do not enter the history.
            Some(BetaStopReason::Refusal) => {
                // Claude would decline again with the same message in the history.
                self.history.truncate(self.turn);
                self.end_tools("not used");
                let text = format!(
                    "{} declined to answer this. Say it in another way.",
                    self.name()
                );
                return self.fail(text, false);
            }
            Some(BetaStopReason::MaxTokens) => {
                "The answer became too long. Ask for a smaller step."
            }
            Some(BetaStopReason::ModelContextWindowExceeded) => {
                "The conversation is too long. Start a new one; the document stays."
            }
            _ => "The answer is not complete. Try again.",
        };
        self.end_tools("not used");
        self.fail(problem.to_owned(), true);
    }

    /// Leaves only the tools that will be used. A model that declined may have asked for others.
    fn match_tools(&mut self, waiting: &VecDeque<BetaToolUseBlock>) {
        let is_running = |entry: &&mut Entry| matches!(entry, Entry::Tool { state, .. } if *state == ToolState::Running);
        let count = self.entries.iter_mut().filter(is_running).count();
        let extra = count.saturating_sub(waiting.len());
        for entry in self.entries.iter_mut().filter(is_running).take(extra) {
            if let Entry::Tool { state, .. } = entry {
                *state = ToolState::Failed("not used".to_owned());
            }
        }
    }

    /// No tool is running any more.
    fn end_tools(&mut self, reason: &str) {
        for entry in &mut self.entries {
            if let Entry::Tool { state, .. } = entry
                && *state == ToolState::Running
            {
                *state = ToolState::Failed(reason.to_owned());
            }
        }
    }

    fn fail(&mut self, text: String, can_retry: bool) {
        self.entries.push(Entry::Problem(text));
        self.can_retry = can_retry;
    }
}

/// The same request every time except for the history, so that Claude reads the rest again at a
/// lower price.
fn request(history: Vec<BetaMessageParam>) -> MessageCreateParams {
    let thinking = BetaThinkingConfigAdaptive::new().display(BetaThinkingDisplayMode::Updates);
    let summary = BetaContextManagementConfig::new().add_edit(BetaCompact20260112Edit::new());
    let request = MessageCreateParams::new(MODEL, history, LONGEST_ANSWER)
        .system(format!("{GUIDE}\n{HERE}"))
        .thinking(thinking)
        .output_config(BetaOutputConfig::new().effort(BetaEffortLevel::Medium))
        .cache_control(BetaCacheControl::ephemeral())
        .context_management(summary)
        .fallbacks(BetaFallbacksParam::Default);
    let request = BETAS
        .into_iter()
        .fold(request, MessageCreateParams::add_beta);
    let tools = assistant::chat_tools().into_iter().map(|tool| {
        BetaTool::new(tool.name, BetaToolInputSchema::from_raw(tool.request))
            .description(tool.description)
            // The operations check their requests themselves.
            .eager_input_streaming(true)
    });
    tools.fold(request, MessageCreateParams::add_tool)
}

/// The request to a server of the user. It has nothing that only Claude knows, and the server says
/// which model it has. The beginning is always the same, so that the server reads it once.
fn request_to_server(history: Vec<BetaMessageParam>) -> MessageCreateParams {
    let request = MessageCreateParams::new("", history, LONGEST_OF_SERVER)
        .system(simple::GUIDE)
        // A small model that varies its words much also varies what is right.
        .extra_field("temperature", 0.3);
    let tools = simple::tools().into_iter().map(|tool| {
        BetaTool::new(tool.name, BetaToolInputSchema::from_raw(tool.request))
            .description(tool.description)
    });
    tools.fold(request, MessageCreateParams::add_tool)
}

/// An answer as a part of the history. If another model took over, what the first one thought and
/// asked for is left out, as the interface demands. It also refuses empty texts.
///
/// # References
///
/// - [Refusals and fallback](https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback)
fn echo(mut message: BetaMessage) -> BetaMessageParam {
    let is_switch = |block: &BetaContentBlock| matches!(block, BetaContentBlock::Fallback(_));
    let switch = message.content.iter().rposition(is_switch).unwrap_or(0);
    let mut index = 0;
    message.content.retain(|block| {
        index += 1;
        match block {
            BetaContentBlock::Text(text) => !text.text.is_empty(),
            BetaContentBlock::Fallback(_) | BetaContentBlock::Compaction(_) => true,
            _ => index > switch,
        }
    });
    message.into()
}

fn without_picture(value: &Value) -> Value {
    let mut value = value.clone();
    if let Some(fields) = value.as_object_mut() {
        fields.remove("png");
    }
    value
}

/// The result of a tool, with its picture as something to look at.
fn contents(value: Value) -> Vec<BetaToolResultBlockParamContentItem> {
    let text = BetaTextBlockParam::new(without_picture(&value).to_string()).into();
    let Some(png) = value.get("png").and_then(Value::as_str) else {
        return vec![text];
    };
    let source = BetaBase64ImageSource::builder();
    let source = source
        .data(png)
        .media_type(BetaBase64ImageSourceMediaType::Png);
    vec![BetaImageBlockParam::new(source.build()).into(), text]
}

#[cfg(test)]
mod tests {
    use anthropic::types::beta::messages::{BetaContentBlockParam, BetaToolUseBlockParam};
    use serde_json::json;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::claude::Server;

    fn chat() -> Chat {
        let mut chat = Chat::default();
        chat.connect(Access::Key("secret".to_owned()));
        chat
    }

    fn tools(names: &[&str]) -> BetaMessage {
        let tools = names.iter().map(|name| {
            let tool = BetaToolUseBlockParam::builder().id(format!("id {name}"));
            BetaContentBlockParam::from(tool.name(*name).input(json!({})).build())
        });
        BetaMessage::mock(tools.collect::<Vec<_>>())
    }

    fn done(chat: &mut Chat, message: BetaMessage) {
        for block in &message.content {
            if let BetaContentBlock::ToolUse(tool) = block {
                chat.hear(chat.calls, Heard::Preparing(tool.name.clone()));
            }
        }
        chat.hear(chat.calls, Heard::Done(Box::new(message)));
    }

    /// The messages of the next call.
    fn messages(chat: &mut Chat) -> Vec<Value> {
        let request = json!(chat.take_call().unwrap().request);
        request["messages"].as_array().unwrap().clone()
    }

    fn stopped(reason: BetaStopReason) -> BetaMessage {
        let mut message = BetaMessage::mock("Unfinished");
        message.stop_reason = Some(reason);
        message
    }

    #[test]
    fn tools_are_used_one_by_one_and_their_results_go_back_together() {
        let mut chat = chat();
        chat.say("  look  ");
        let first = messages(&mut chat);
        assert_eq!(first.len(), 1);
        assert!(chat.take_call().is_none(), "only once");
        done(&mut chat, tools(&["draw_objects", "undo_change"]));
        assert_eq!(chat.take_tool().unwrap().name, "draw_objects");
        assert!(chat.take_tool().is_none(), "one after the other");
        chat.answer(Ok(json!({ "png": "AAAA", "size": [1, 1] })));
        assert!(chat.take_call().is_none());
        assert_eq!(chat.take_tool().unwrap().name, "undo_change");
        chat.answer(Err("nothing to undo".to_owned()));

        let second = messages(&mut chat);
        assert_eq!(second[..1], first[..], "the history only grows");
        assert_eq!(second[1]["content"][1]["id"], "id undo_change");
        let results = &second[2]["content"];
        assert_eq!(results[0]["content"][0]["source"]["data"], "AAAA");
        assert_eq!(results[0]["content"][1]["text"], r#"{"size":[1,1]}"#);
        assert_eq!(results[1]["is_error"], true);
        done(&mut chat, BetaMessage::mock("Done."));
        assert!(!chat.is_busy());
        let states = chat.entries().iter().filter_map(|entry| match entry {
            Entry::Tool { state, .. } => Some(state.clone()),
            _ => None,
        });
        let states: Vec<_> = states.collect();
        let failed = ToolState::Failed("nothing to undo".to_owned());
        assert_eq!(states, [ToolState::Done, failed]);
    }

    #[test]
    fn every_tool_gets_a_result_when_the_user_stops() {
        let mut chat = chat();
        chat.say("go");
        chat.take_call();
        done(&mut chat, tools(&["list_objects", "undo_change"]));
        chat.take_tool();
        chat.stop();
        chat.answer(Ok(json!({}))); // Too late.
        assert!(!chat.is_busy() && chat.can_retry());
        chat.say("something else");
        let messages = messages(&mut chat);
        let results = messages[2]["content"].as_array().unwrap();
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|result| result["is_error"] == true));
        assert_eq!(messages.len(), 4);

        // What a stopped call still says is ignored.
        let old = chat.calls;
        chat.stop();
        chat.retry();
        chat.take_call();
        chat.hear(old, Heard::Text("old".to_owned()));
        assert!(!chat.entries().contains(&Entry::Claude("old".to_owned())));
    }

    #[test]
    fn unfinished_answers_do_not_stay_in_the_history() {
        let mut chat = chat();
        chat.say("first");
        chat.take_call();
        done(&mut chat, BetaMessage::mock("Yes?"));
        chat.say("long");
        chat.take_call();
        // The last request for a tool may be cut off, so it is not used.
        let mut cut = tools(&["undo_change"]);
        cut.stop_reason = Some(BetaStopReason::MaxTokens);
        done(&mut chat, cut);
        assert!(chat.take_tool().is_none() && chat.can_retry());
        chat.retry();
        assert_eq!(messages(&mut chat).len(), 3);
        done(&mut chat, stopped(BetaStopReason::Refusal));
        assert!(!chat.can_retry());
        chat.say("other");
        let messages = messages(&mut chat);
        assert_eq!(messages.len(), 3);
        assert!(messages[2].to_string().contains("other"));
    }

    #[test]
    fn after_a_switch_of_models_only_the_second_one_uses_tools() {
        let mut message = json!(tools(&["remove_object", "list_objects"]));
        let model = |name: &str| json!({ "model": name });
        let switch = json!({ "type": "fallback", "from": model("a"), "to": model("b"), "trigger": { "type": "refusal", "category": null } });
        let blocks = message["content"].as_array_mut().unwrap();
        blocks.insert(1, switch);
        blocks.insert(
            0,
            json!({ "type": "thinking", "thinking": "", "signature": "a" }),
        );
        blocks.insert(0, json!({ "type": "text", "text": "Hm" }));
        let mut chat = chat();
        chat.say("go");
        chat.take_call();
        done(&mut chat, serde_json::from_value(message).unwrap());
        assert_eq!(chat.take_tool().unwrap().name, "list_objects");
        chat.answer(Ok(json!({})));
        assert!(chat.take_tool().is_none());
        let messages = messages(&mut chat);
        let blocks = messages[1]["content"].as_array().unwrap();
        let kinds: Vec<_> = blocks.iter().map(|block| &block["type"]).collect();
        assert_eq!(kinds, ["text", "fallback", "tool_use"]);
    }

    #[test]
    fn the_user_is_asked_after_many_rounds() {
        let mut chat = chat();
        chat.say("go");
        for _ in 0..MOST_ROUNDS {
            assert!(chat.take_call().is_some());
            done(&mut chat, tools(&["list_objects"]));
            chat.take_tool();
            chat.answer(Ok(json!({})));
        }
        assert!(chat.take_call().is_none() && chat.can_retry());
        chat.retry();
        assert!(chat.take_call().is_some());
    }

    #[test]
    fn a_long_result_does_not_fill_the_conversation() {
        let mut chat = chat();
        chat.say("go");
        chat.take_call();
        done(&mut chat, tools(&["list_objects"]));
        chat.take_tool();
        chat.answer(Ok(json!("x".repeat(LONGEST_RESULT))));
        assert!(messages(&mut chat)[2].to_string().len() < 1000);
    }

    fn chat_on_server() -> Chat {
        let mut chat = Chat::default();
        let server = Server::new("cellar:1111", "secret").unwrap();
        chat.connect(Access::Server(server));
        chat
    }

    #[test]
    fn a_server_gets_a_short_request_and_flat_steps_become_a_recipe() {
        let mut chat = chat_on_server();
        chat.say("a plate");
        let request = json!(chat.take_call().unwrap().request);
        for only_claude in [
            "thinking",
            "fallbacks",
            "cache_control",
            "context_management",
        ] {
            assert!(request.get(only_claude).is_none(), "{only_claude}");
        }
        assert!(request.to_string().len() < 14_000);
        let step = json!({ "name": "base", "shape": "sphere", "diameter": 4 });
        let mut message = tools(&["create_object", "draw_objects"]);
        if let BetaContentBlock::ToolUse(tool) = &mut message.content[0] {
            tool.input = json!({ "name": "Ball", "steps": [step] });
        }
        done(&mut chat, message);
        let tool = chat.take_tool().unwrap();
        assert_eq!(tool.request["recipe"]["steps"][0]["name"], "base");
        chat.answer(Ok(json!({})));
        // It was not offered, so it is refused without asking anybody.
        assert!(chat.take_tool().is_none());
        let messages = messages(&mut chat);
        assert_eq!(messages[2]["content"][1]["is_error"], true);
        chat.stop();
        let stopped = Entry::Problem("You stopped cellar.".to_owned());
        assert_eq!(chat.entries().last(), Some(&stopped));
    }

    #[test]
    fn a_server_that_repeats_a_mistake_is_stopped() {
        let mut chat = chat_on_server();
        chat.say("a chair");
        let step = json!({ "name": "back", "shape": "cylinder", "diameter": 60 });
        for round in 0..3 {
            assert!(chat.take_call().is_some(), "{round}");
            let mut message = tools(&["create_object"]);
            if let BetaContentBlock::ToolUse(tool) = &mut message.content[0] {
                tool.input = json!({ "name": "Chair", "steps": [step] });
            }
            done(&mut chat, message);
            assert!(chat.take_tool().is_none());
        }
        assert!(chat.take_call().is_none() && !chat.is_busy());
        let Some(Entry::Problem(text)) = chat.entries().last() else {
            panic!("{:?}", chat.entries());
        };
        assert!(text.contains("again and again"), "{text}");
        // Another wish starts from zero, and the model knows what happened.
        chat.say("a box");
        let messages = messages(&mut chat);
        assert!(messages[4].to_string().contains("same request as before"));
    }

    #[test]
    fn what_a_server_has_made_is_not_made_twice() {
        let mut chat = chat_on_server();
        chat.say("a ball");
        let step = json!({ "name": "ball", "shape": "sphere", "diameter": 6 });
        for round in 0..2 {
            chat.take_call();
            let mut message = tools(&["create_object"]);
            if let BetaContentBlock::ToolUse(tool) = &mut message.content[0] {
                tool.input = json!({ "name": "Ball", "steps": [step] });
            }
            done(&mut chat, message);
            assert_eq!(chat.take_tool().is_some(), round == 0);
            chat.answer(Ok(json!({ "object": 1 })));
        }
        assert!(messages(&mut chat)[4].to_string().contains("already done"));
    }

    #[test]
    fn a_tool_that_the_server_could_not_read_is_asked_for_again_but_not_for_ever() {
        let mut chat = chat_on_server();
        chat.say("a plate");
        for round in 1..=MOST_ROUNDS_OF_SERVER {
            assert_eq!(messages(&mut chat).len(), 2 * round - 1);
            let text = "I make it. <function name=\"create_object\">{'steps': [}";
            chat.hear(chat.calls, Heard::Text(text.to_owned()));
            let mut message = BetaMessage::mock(text);
            message.stop_reason = Some(BetaStopReason::ToolUse);
            done(&mut chat, message);
        }
        assert!(chat.take_call().is_none() && chat.can_retry());
        assert!(
            chat.entries()
                .iter()
                .all(|entry| !matches!(entry, Entry::Claude(text) if text.contains('<')))
        );
    }

    #[test]
    fn the_request_is_what_the_interface_accepts() {
        let request = json!(request(vec![BetaMessageParam::user("hi")]));
        assert_eq!(request["model"], MODEL);
        assert_eq!(request["thinking"]["type"], "adaptive");
        assert_eq!(request["fallbacks"], "default");
        let system = request["system"].to_string();
        let tools = request["tools"].as_array().unwrap();
        for tool in tools {
            let (name, schema) = (&tool["name"], &tool["input_schema"]);
            assert_eq!(schema["type"], "object", "{name}");
            // It refuses these at the top.
            for word in ["oneOf", "anyOf", "allOf"] {
                assert!(schema.get(word).is_none(), "{name} has {word}");
            }
        }
        let mentioned = system.split('`').skip(1).step_by(2);
        let settings = json!(slicerin_engine::Settings::default());
        let is_setting = |name: &str| settings.get(name).is_some() || ["printer"].contains(&name);
        for name in mentioned.filter(|name| *name != "_deg" && !is_setting(name)) {
            assert!(tools.iter().any(|tool| tool["name"] == name), "{name}");
        }
    }
}
