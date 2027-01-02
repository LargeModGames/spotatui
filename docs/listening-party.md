# Listening Party

A **Listening Party** keeps the playback of a host and one or more guests in sync, so everyone hears the same track at the same position. spotatui connects them through a small WebSocket relay.

Choose the same source as the host **before joining**. Spotify parties require a Spotify Premium login for each participant. [YouTube Music](youtube-music.md) parties work with public songs and episodes, including as a guest. Each participant streams their own copy. A room cannot translate between services.

## Opening the party menu

Press `Ctrl+p` (the `listening_party` key) in the terminal app. The desktop app has a **Listening party** page.

## Hosting

Press `1`, `h` or `Enter` to start a party. spotatui creates a room on the relay and shows a **6-character code**. Share it with your guests.

- Your track, position and play or pause state go to the guests every 2 seconds.
- `c` switches the control mode (below).
- `l` ends the party. `Esc` only closes the menu; the party keeps running.

## Joining

Press `2` or `j`, type the 6-character code, then your display name (up to 32 characters), and press `Enter`. Your playback then follows the host. When your position drifts by more than about 3 seconds, spotatui seeks again, with the network delay taken into account. `l` leaves the party.

## Control modes

| Mode | Behavior |
| --- | --- |
| **Host only** (default) | Only the host controls playback; guests follow. |
| **Shared control** | Guests who are following the host can send transport controls such as play, pause and skip to the host. |

## While a party runs

The room keeps the source you chose when you started or joined it, even when you browse another library. If the host plays from a different source or the personal queue, guests stop getting updates until the host returns. A guest playing another source or using the personal queue keeps control of that player.

The playbar shows `Party: N listeners` (host) or `Party: following <host>` (guest), and a status message tells you when someone joins or leaves.

## Your own relay

The default relay is `wss://spotatui-party.spotatui.workers.dev/ws`. To use your own, set it in `config.yml`:

```yaml
behavior:
  relay_server_url: "wss://relay.example.com/ws"
```
