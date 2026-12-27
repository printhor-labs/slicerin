//! Lets AI clients use Slicerin through the Model Context Protocol.
//!
//! A [`Server`] has a [`Session`](slicerin_engine::Session) and answers messages. It offers the
//! operations of `engine` as tools, and the document as resources. It has no slicing logic, and
//! knows nothing about how messages travel: a host passes each one to [`Server::answer`]. So it
//! also works in wasm.
//!
//! What needs a file goes through [`Files`], because the content of a model is too long for a
//! conversation. The host decides which files there are.
//!
//! A client that can show pages in the conversation also gets a view in 3D, if the host has its page: see
//! [`Server::with_viewer`].
//!
//! # References
//!
//! - [Model Context Protocol, revision 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28)
//! - [Model Context Protocol](https://en.wikipedia.org/wiki/Model_Context_Protocol)

mod files;
mod protocol;
mod resources;
mod server;
mod tools;
mod viewer;

#[cfg(not(target_arch = "wasm32"))]
pub use files::Folder;
pub use files::{FileError, Files, Memory};
pub use protocol::{LEGACY_VERSIONS, VERSION};
pub use server::{Approval, Link, Server};
