//! spotatui as a library: one core shared by every frontend.
//!
//! The modules stay private; the public API is exactly the entry points the
//! bin shims in `src/bin/` need, nothing else. Both frontend modules (`tui`,
//! `gui`) are feature-gated: a build without `tui` (the headless CI leg)
//! turns any import of it from core/infra/cli into a compile error, which is
//! what keeps a second frontend from re-coupling to this one.

mod cli;
mod core;
#[cfg(test)]
mod gates;
#[cfg(feature = "gui")]
mod gui;
mod infra;
mod runtime;
#[cfg(feature = "tui")]
mod tui;

#[cfg(feature = "gui")]
pub use crate::core::update::{UpdateRequest, UpdateStatus};
pub use runtime::run_cli;
#[cfg(all(feature = "gui", feature = "youtube-music"))]
pub use runtime::{cancel_youtube_music_sign_in, sign_in_youtube_music};
#[cfg(feature = "gui")]
pub use runtime::{
  run_gui, run_gui_hosted, GuiHost, MediaCommand, MediaLink, MediaState, SetWindow, UpdateLink,
  WindowMode,
};
