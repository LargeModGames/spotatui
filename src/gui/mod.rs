//! The browser frontend: a loopback page server the `spotatui-gui` binary opens in the system browser.

pub(crate) mod bridge;
mod covers;
pub(crate) mod onboarding;
#[cfg(test)]
mod perf;
pub(crate) mod protocol;
pub(crate) mod server;
pub(crate) mod visualizer;
