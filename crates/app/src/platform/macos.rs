//! Apple Silicon browsing glue for Arke's GPUI workspace and the native platform crate.

mod shell;
pub(crate) mod sys;

pub(crate) use super::unported::{SharedTexture, VirtualDrop, http, takeover, tray};
pub(crate) use shell::SystemShell;
