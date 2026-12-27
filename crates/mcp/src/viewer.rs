//! The view in 3D that a client can show inside the conversation.
//!
//! It is a page that the client opens in a frame without a network. The page is the scene of the app, and
//! asks for its data through the client, with a tool that only the page sees. The data is
//! compressed and comes in parts, because clients do not pass on long answers.
//!
//! # References
//!
//! - [MCP Apps, revision 2026-01-26](https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx)

use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flate2::{Compression, write::GzEncoder};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use slicerin_engine::{PlanId, Session};

/// The name of the extension of the protocol.
pub const EXTENSION: &str = "io.modelcontextprotocol/ui";
/// The kind of page.
pub const PAGE: &str = "text/html;profile=mcp-app";
/// The address of the page.
pub const URI: &str = "ui://slicerin/viewer.html";

/// Shows the scene.
pub const SHOW_MODEL: &str = "show_model";
/// Gives the page its data.
pub const READ_VIEW: &str = "read_view";

/// The most bytes in one part. Claude puts answers of more than about 150,000 letters somewhere else, and
/// Base64 needs four for three bytes.
const PART: usize = 90_000;
/// The most bytes of one view. More would take too long.
const MOST_IN_VIEW: usize = 48 * 1024 * 1024;
/// The most views, and the most bytes of all of them, that are kept for those further up in the
/// conversation.
const MOST_VIEWS: usize = 12;
const MOST_BYTES: usize = 128 * 1024 * 1024;

/// Shows the parts or a plan.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShowModel {
    /// The plan whose layers or path to show. By default, the objects as they are now.
    #[serde(default)]
    plan: Option<PlanId>,
}

/// What the user sees.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Shown {
    /// The view, for the page.
    view: String,
    /// In how many parts the page reads it.
    parts: usize,
    /// The names of the visible objects.
    objects: Vec<String>,
    /// How many layers can be seen, or none without a plan.
    #[serde(skip_serializing_if = "Option::is_none")]
    layers: Option<usize>,
}

/// Reads a part of a view.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadView {
    /// The view, from `show_model`.
    view: String,
    /// Which part, counted from zero.
    part: usize,
}

/// The page and the latest views.
#[derive(Default)]
pub struct Viewer {
    page: String,
    /// The latest one is the last.
    views: VecDeque<(String, Vec<u8>)>,
}

impl Viewer {
    /// Shows views with this page.
    pub fn new(page: String) -> Self {
        Self {
            page,
            views: VecDeque::new(),
        }
    }

    /// The content of the page as a resource.
    pub fn read(&self) -> Value {
        json!([{
            "uri": URI,
            "mimeType": PAGE,
            "text": self.page,
            // It needs nothing from the network.
            "_meta": { "ui": { "csp": {}, "prefersBorder": false } },
        }])
    }

    /// Keeps what there is to see now.
    pub fn show(&mut self, session: &Session, request: &ShowModel) -> Result<Shown, String> {
        let scene = session.scene(request.plan).map_err(|e| e.to_string())?;
        if scene.parts.is_empty() {
            return Err("there is nothing to show: make or import an object first".to_owned());
        }
        let packed = pack(&scene.to_bytes()).map_err(|error| error.to_string())?;
        if packed.len() > MOST_IN_VIEW {
            return Err(format!(
                "this is too large to show here: {} MB, and at most {} are possible. `draw_objects` and \
                 `draw_layer` give pictures of it",
                packed.len() / 1_000_000,
                MOST_IN_VIEW / 1_000_000
            ));
        }
        // The name comes from the content. A number would mean something else after the server starts
        // again, and an old conversation would show another part.
        let mut hasher = DefaultHasher::new();
        packed.hash(&mut hasher);
        let view = format!("{:016x}", hasher.finish());
        let shown = Shown {
            view: view.clone(),
            parts: packed.len().div_ceil(PART),
            objects: scene.parts.into_iter().map(|part| part.name).collect(),
            layers: scene.plan.map(|plan| plan.summary.layers),
        };
        self.views.retain(|(known, _)| *known != view);
        self.views.push_back((view, packed));
        let size = |views: &VecDeque<(_, Vec<u8>)>| -> usize {
            views.iter().map(|(_, packed)| packed.len()).sum()
        };
        while self.views.len() > MOST_VIEWS || size(&self.views) > MOST_BYTES {
            self.views.pop_front();
        }
        Ok(shown)
    }

    /// A part of a view, in Base64.
    pub fn part(&self, ReadView { view, part }: &ReadView) -> Result<String, String> {
        let mut views = self.views.iter();
        let (_, packed) = views
            .find(|(known, _)| known == view)
            .ok_or("this view is not kept any more")?;
        let bytes = packed.chunks(PART).nth(*part);
        Ok(STANDARD.encode(bytes.ok_or("the view has no such part")?))
    }
}

/// Compresses data.
///
/// # References
///
/// - P. Deutsch (1996), *GZIP file format specification version 4.3*,
///   [doi:10.17487/RFC1952](https://doi.org/10.17487/RFC1952)
fn pack(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    // It only goes from one program of this device to another, so speed matters more.
    let mut packer = GzEncoder::new(Vec::new(), Compression::fast());
    packer.write_all(bytes)?;
    packer.finish()
}

/// Whether a client with these capabilities can show the page.
pub fn is_possible(capabilities: Option<&Value>) -> bool {
    let kinds = capabilities.and_then(|capabilities| {
        capabilities
            .get("extensions")?
            .get(EXTENSION)?
            .get("mimeTypes")
    });
    let kinds = kinds.and_then(Value::as_array);
    kinds.is_some_and(|kinds| kinds.iter().any(|kind| kind == PAGE))
}
