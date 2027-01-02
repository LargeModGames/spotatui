//! One request to the running spotatui over the control channel.

use super::control::{self, Handshake};
use super::protocol as proto;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Connects, authenticates, and returns the `result` of one request.
pub(super) async fn request(
  handshake: &Handshake,
  method: &str,
  mut params: Value,
  timeout: Duration,
) -> Result<Value, String> {
  let connect = TcpStream::connect(("127.0.0.1", handshake.port));
  let mut stream = tokio::time::timeout(CONNECT_TIMEOUT, connect)
    .await
    .map_err(|_| "connection timed out".to_string())?
    .map_err(|e| format!("could not connect on port {}: {e}", handshake.port))?;
  control::authenticate(&mut stream, handshake).await?;

  let (read_half, mut write_half) = stream.into_split();
  let mut lines = BufReader::new(read_half).lines();
  params["_meta"] = json!({
    proto::META_PROTOCOL_VERSION: proto::PROTOCOL_MODERN,
    proto::META_CLIENT_CAPABILITIES: {},
    proto::META_CLIENT_INFO: { "name": "spotatui-cli", "version": proto::SERVER_VERSION },
  });
  let request = json!({ "jsonrpc": "2.0", "id": "cli", "method": method, "params": params });
  write_half
    .write_all(format!("{request}\n").as_bytes())
    .await
    .map_err(|e| format!("could not send the request: {e}"))?;

  let line = tokio::time::timeout(timeout, lines.next_line())
    .await
    .map_err(|_| "the server did not answer in time".to_string())?
    .map_err(|e| format!("could not read the answer: {e}"))?
    .ok_or_else(|| "the server closed the connection (bad token?)".to_string())?;
  let mut response: Value =
    serde_json::from_str(&line).map_err(|e| format!("unreadable answer: {e}"))?;
  if let Some(error) = response.get("error") {
    return Err(format!("server returned an error: {error}"));
  }
  Ok(response["result"].take())
}
