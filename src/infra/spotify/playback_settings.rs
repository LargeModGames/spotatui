//! The playback settings Spotify keeps on its servers for each Connect device.

use super::session::SpotifySession;
use crate::infra::network::requests::shared_http_client;
use serde_json::json;

const WRITE_PATH: &str =
  "/playback-settings/spotify.playbacksettings.PlaybackSettingsService/WriteDeviceValue";

/// Store the stream quality of a Soloist device, and its loudness normalization as off.
pub async fn store_soloist_settings(
  session: &SpotifySession,
  device_id: &str,
  quality_level: u8,
) -> anyhow::Result<()> {
  session.prepare_api().await?;
  let core = session.session();
  let base = core.spclient().base_url().await?;
  let token = core.login5().auth_token().await?;
  let client_token = core.spclient().client_token().await?;
  // Not through `SpClient`: the query it adds to every URL makes this service answer 404.
  shared_http_client()
    .post(format!("{base}{WRITE_PATH}"))
    .bearer_auth(token.access_token)
    .header("client-token", client_token)
    .json(&json!({
      "device_descriptor": { "device_id": device_id },
      "field": [
        { "id": "AUDIO_QUALITY", "value": { "int_value": quality_level } },
        { "id": "NORMALIZE", "value": { "bool_value": false } },
      ],
    }))
    .send()
    .await?
    .error_for_status()?;
  Ok(())
}
