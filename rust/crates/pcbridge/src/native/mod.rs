//! The native helper: a process of its own, because it links PipeWire and
//! holds the virtual keyboard and pointer (docs/native/protocol-v1.md).

mod client;
mod discovery;
mod registry;

pub use client::{Client, Handshake, Reply, Settings, helper_environment};
pub use discovery::{TARGET, discover, glibc_have, glibc_needed, glibc_shortfall, packaged_path};
pub use registry::{Entry, Registry};
