//! Spotify through the official client's internal API, over a librespot session.

mod browse;
mod cast;
mod catalog;
pub mod credentials;
mod json;
mod lan;
mod library;
mod listening;
#[cfg(test)]
mod live_tests;
pub mod lyrics;
mod metadata;
#[cfg(test)]
pub(crate) mod paging_tests;
mod player;
mod playlists;
mod router;
mod search;
pub mod session;
mod zeroconf;

#[cfg(test)]
pub(crate) use player::Observer;
pub(crate) use player::{
  active_target_matches, initialized_target_matches, is_stale_replay_target,
};
pub use router::{route, route_targeted};
