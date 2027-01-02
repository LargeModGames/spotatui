//! The running spotatui, for a command that needs a player.

use super::control::{self, Handshake};
use super::{client, server};
use crate::core::action::Action;
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::time::Duration;

/// Longer than the deadline of a tool in the running spotatui.
const TOOL_TIMEOUT: Duration = Duration::from_secs(60);

pub struct RunningPlayer {
  handshake: Handshake,
}

pub struct ToolReply {
  pub text: String,
  pub data: Value,
}

impl RunningPlayer {
  pub fn find() -> Result<Self> {
    let handshake = control::read_handshake().map_err(|e| {
      log::debug!("no control channel: {e:#}");
      anyhow!(
        "no running spotatui to play on. Set `behavior.mcp_enabled: true` in its config and start spotatui"
      )
    })?;
    Ok(Self { handshake })
  }

  /// Runs a tool there. The refusal of a tool is an error.
  pub async fn call(&self, tool: &str, arguments: Value) -> Result<ToolReply> {
    let params = json!({ "name": tool, "arguments": arguments });
    self.request("tools/call", params).await
  }

  /// Changes the playback there, with an action that `server.rs` lists.
  pub async fn control(&self, action: &Action) -> Result<ToolReply> {
    let params = json!({ "control": action });
    self.request(server::CONTROL_METHOD, params).await
  }

  async fn request(&self, method: &str, params: Value) -> Result<ToolReply> {
    let result = client::request(&self.handshake, method, params, TOOL_TIMEOUT)
      .await
      .map_err(|e| anyhow!("the running spotatui did not answer: {e}. Restart spotatui"))?;
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    if result["isError"] == true {
      return Err(anyhow!("{text}"));
    }
    Ok(ToolReply {
      text: text.to_string(),
      data: result["structuredContent"].clone(),
    })
  }

  /// A control channel that answers each tool call with `answer`.
  #[cfg(test)]
  pub(crate) async fn fake(
    answer: impl Fn(DjToolCall) -> ToolOutcome + Send + Sync + 'static,
  ) -> Self {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
      .await
      .unwrap();
    let port = listener.local_addr().unwrap().port();
    let tools = FakeTools(Box::new(answer));
    tokio::spawn(async move {
      while let Ok((stream, _)) = listener.accept().await {
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        control::prove(&mut lines, &mut write, &control::test_token()).await;
        let _ = server::serve(lines.into_inner(), write, &tools).await;
      }
    });
    Self {
      handshake: Handshake {
        port,
        token: control::test_token(),
        pid: 1,
      },
    }
  }
}

#[cfg(test)]
use crate::infra::dj::tools::{DjToolCall, ToolOutcome};

#[cfg(test)]
struct FakeTools(Box<dyn Fn(DjToolCall) -> ToolOutcome + Send + Sync>);

#[cfg(test)]
impl super::executor::ToolExecutor for FakeTools {
  async fn call(&self, call: DjToolCall) -> ToolOutcome {
    (self.0)(call)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[tokio::test]
  async fn a_tool_runs_in_the_running_spotatui_and_its_refusal_is_an_error() {
    let player = RunningPlayer::fake(|call| match call {
      DjToolCall::GetQueue => ToolOutcome::with_data("one track", json!({ "tracks": ["One"] })),
      _ => ToolOutcome::error("not now"),
    })
    .await;
    let reply = player.call("get_queue", json!({})).await.unwrap();
    assert_eq!(reply.text, "one track");
    assert_eq!(reply.data["tracks"], json!(["One"]));

    let error = player.call("skip_track", json!({})).await.err().unwrap();
    assert_eq!(error.to_string(), "not now");
  }

  #[tokio::test]
  async fn an_older_spotatui_that_does_not_know_a_control_asks_for_a_restart() {
    let player = RunningPlayer::fake(|_| ToolOutcome::ok("ran")).await;
    let params = json!({ "control": { "ANewAction": {} } });
    let error = player.request(server::CONTROL_METHOD, params).await;
    let error = error.err().unwrap().to_string();
    assert!(
      error.contains("ANewAction") && error.ends_with("Restart spotatui"),
      "{error}"
    );
  }

  #[tokio::test]
  async fn a_dead_control_channel_asks_for_a_restart() {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
      .await
      .unwrap();
    let handshake = Handshake {
      port: listener.local_addr().unwrap().port(),
      token: control::test_token(),
      pid: 1,
    };
    drop(listener);
    let player = RunningPlayer { handshake };
    let error = player.call("get_queue", json!({})).await.err().unwrap();
    assert!(error.to_string().contains("Restart spotatui"), "{error}");
  }
}
