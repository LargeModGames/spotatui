mod clap;
mod cli_app;
mod handle;
mod history;
#[cfg(feature = "mcp-server")]
mod mcp;
#[cfg(feature = "scripting")]
mod plugin;
mod provider;
mod sync;
#[cfg(feature = "self-update")]
mod update;
mod util;
#[cfg(feature = "youtube-music")]
mod youtube_music;

pub use self::clap::{list_subcommand, play_subcommand, playback_subcommand, search_subcommand};
pub use self::history::{handle_history_matches, history_subcommand};
#[cfg(feature = "mcp-server")]
pub use self::mcp::mcp_subcommand;
#[cfg(feature = "scripting")]
pub use self::plugin::{handle_plugin_command, plugin_subcommand};
pub use self::provider::CommandProvider;
pub use self::sync::{sync_args, sync_subcommand};
use cli_app::CliApp;
pub use handle::handle_matches;
#[cfg(feature = "self-update")]
pub use update::{check_for_update, install_update_silent, UpdateOutcome};
#[cfg(feature = "youtube-music")]
pub use youtube_music::youtube_music_subcommand;
