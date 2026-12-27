//! Standard input and output as a transport.
//!
//! # References
//!
//! - [stdio transport of the Model Context Protocol](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio)

use std::collections::HashMap;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;

use clap::Parser;
use serde_json::Value;
use slicerin_engine::ToolLibrary;
use slicerin_mcp::{Approval, Folder, Link, Server};
use tracing_subscriber::EnvFilter;

/// The longest message, in bytes. Files do not travel in messages, so they are short.
const LONGEST: u64 = 4 * 1024 * 1024;

/// How many messages may wait. The client has to wait before it can send more.
const WAITING: usize = 64;

/// Lets an AI client use Slicerin. It speaks the Model Context Protocol through standard input
/// and output, and does not use the network.
#[derive(Debug, Parser)]
#[command(name = "slicerin-mcp", version)]
struct Options {
    /// The folder with the models. New files are written there too, and nothing outside of it
    /// can be read or written.
    #[arg(long, value_name = "FOLDER", default_value = ".")]
    folder: PathBuf,
    /// Let the client replace the whole document without asking the user.
    #[arg(long)]
    allow_replace: bool,
    /// Make the folder if it is not there yet. The one that it is in must exist.
    #[arg(long)]
    create_folder: bool,
    /// The page with the view in 3D, for clients that can show it in the conversation.
    #[arg(long, value_name = "FILE")]
    viewer: Option<PathBuf>,
    /// Where the library of milling tools is kept [default: slicerin-tools.json in the folder]
    #[arg(long, value_name = "FILE")]
    tools: Option<PathBuf>,
}

pub fn main() -> ExitCode {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(io::stderr)
        .init();
    let Options {
        folder,
        allow_replace,
        create_folder,
        viewer,
        tools,
    } = Options::parse();
    if create_folder
        && !folder.exists()
        && let Err(error) = std::fs::create_dir(&folder)
    {
        eprintln!(
            "error: cannot make the folder {}: {error}",
            folder.display()
        );
        return ExitCode::FAILURE;
    }
    let files = match Folder::new(&folder) {
        Ok(files) => files,
        Err(error) => {
            eprintln!("error: cannot use the folder {}: {error}", folder.display());
            return ExitCode::FAILURE;
        }
    };
    let approval = if allow_replace {
        Approval::Given
    } else {
        Approval::Ask
    };
    let mut server = Server::new(Some(Box::new(files)), approval);
    // Everything else works without it.
    match viewer.map(|page| std::fs::read_to_string(&page).map_err(|error| (page, error))) {
        Some(Ok(page)) => server = server.with_viewer(page),
        Some(Err((page, error))) => {
            tracing::warn!(
                "no view in 3D, because {} cannot be read: {error}",
                page.display()
            );
        }
        None => {}
    }
    let tools = tools.unwrap_or_else(|| folder.join("slicerin-tools.json"));
    match read_tools(&tools) {
        Ok(library) => server = server.with_tools(library),
        Err(error) => {
            // Otherwise the next change would write over the tools of the user.
            eprintln!(
                "error: cannot use the tools in {}: {error}",
                tools.display()
            );
            return ExitCode::FAILURE;
        }
    }
    match serve(server, &tools) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// The library of tools. It is empty if there is no file yet.
fn read_tools(path: &Path) -> io::Result<ToolLibrary> {
    match std::fs::read(path) {
        Ok(text) => Ok(serde_json::from_slice(&text)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(ToolLibrary::default()),
        Err(error) => Err(error),
    }
}

/// Writes the library next to its place first, so that it is never half written.
fn write_tools(path: &Path, tools: &ToolLibrary) -> io::Result<()> {
    let text = serde_json::to_string_pretty(tools)? + "\n";
    let new = path.with_extension("json.new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, path)
}

/// The requests without an answer, and whether each one was cancelled. The keys are the
/// identifiers as JSON, because `1` and `"1"` are different.
#[derive(Debug, Clone, Default)]
struct Pending(Arc<Mutex<HashMap<String, bool>>>);

impl Pending {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, bool>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn cancel_all(&self) {
        self.lock()
            .values_mut()
            .for_each(|cancelled| *cancelled = true);
    }

    /// Notices a message before it waits for its turn.
    fn notice(&self, text: &str) -> Option<String> {
        let message: Value = serde_json::from_str(text).ok()?;
        if message.get("method").and_then(Value::as_str) == Some("notifications/cancelled") {
            let request = message.get("params")?.get("requestId")?.to_string();
            if let Some(cancelled) = self.lock().get_mut(&request) {
                *cancelled = true;
            }
            return None;
        }
        let id = message.get("id")?.to_string();
        self.lock().insert(id.clone(), false);
        Some(id)
    }
}

/// The way back for one request.
struct Way<'a> {
    pending: &'a Pending,
    id: Option<&'a str>,
}

impl Link for Way<'_> {
    fn notify(&self, message: &Value) {
        if let Err(error) = write(message) {
            tracing::debug!("cannot write: {error}");
            self.pending.cancel_all();
        }
    }

    fn is_cancelled(&self) -> bool {
        let pending = self.pending.lock();
        self.id.is_some_and(|id| pending.get(id) == Some(&true))
    }
}

fn write(message: &Value) -> io::Result<()> {
    let mut output = io::stdout().lock();
    // Without spaces, JSON has no line breaks.
    writeln!(output, "{message}")?;
    output.flush()
}

/// Reads in one thread and works in another, so that a request can be cancelled.
fn serve(mut server: Server, library: &Path) -> io::Result<()> {
    let pending = Pending::default();
    let (sender, receiver) = mpsc::sync_channel(WAITING);
    let reader = pending.clone();
    thread::spawn(move || {
        if let Err(error) = read(&reader, &sender) {
            tracing::warn!("cannot read: {error}");
        }
        // The client is gone, so nobody waits for an answer.
        reader.cancel_all();
    });
    for (text, id) in receiver {
        let way = Way {
            pending: &pending,
            id: id.as_deref(),
        };
        let answer = if way.is_cancelled() {
            None
        } else {
            let before = server.tools().clone();
            let answer = server.answer(&text, &way);
            if *server.tools() != before
                && let Err(error) = write_tools(library, server.tools())
            {
                tracing::error!("the tools are not kept in {}: {error}", library.display());
            }
            answer
        };
        if let Some(id) = &id {
            pending.lock().remove(id);
        }
        if let Some(answer) = answer {
            write(&answer)?;
        }
    }
    Ok(())
}

type Line = (String, Option<String>);

fn read(pending: &Pending, sender: &mpsc::SyncSender<Line>) -> io::Result<()> {
    let mut input = io::stdin().lock();
    loop {
        let mut line = Vec::new();
        if input.by_ref().take(LONGEST).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        if line.len() as u64 == LONGEST && line.last() != Some(&b'\n') {
            tracing::warn!("a message with more than {LONGEST} bytes was ignored");
            skip_line(&mut input)?;
            // It is not JSON any more, so the client gets an error.
            line.truncate(1);
        }
        let text = String::from_utf8_lossy(&line).trim().to_owned();
        if text.is_empty() {
            continue;
        }
        let id = pending.notice(&text);
        if sender.send((text, id)).is_err() {
            return Ok(());
        }
    }
}

fn skip_line(input: &mut impl BufRead) -> io::Result<()> {
    loop {
        let available = input.fill_buf()?;
        if available.is_empty() {
            return Ok(());
        }
        let end = available.iter().position(|byte| *byte == b'\n');
        let used = end.map_or(available.len(), |end| end + 1);
        input.consume(used);
        if end.is_some() {
            return Ok(());
        }
    }
}
