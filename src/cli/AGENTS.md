### CLI subcommands

Subcommands are assembled in `src/runtime/cli.rs::build_clap_app` and
dispatched in `src/runtime/mod.rs::run_cli`, where **dispatch order encodes
auth requirements**: `history`, `mcp`, and `plugin` return before config/auth
load; the others require a Spotify session, except `sync` and a command that
YouTube Music answers. `provider.rs::CommandProvider` names that provider for
both `boot` and `handle_matches`: the provider of the URI, else the one of the browse source (a
YouTube Music sign-in answers when there is no Spotify login, and `list` skips a
YouTube Music without a sign-in). `playback` stays with Spotify while a Spotify
login exists. Send an account or catalog event through `CliApp::ask`: it
addresses the provider and turns the error status line of YouTube Music into exit code 1. This process has no player,
so `play` and `playback` on YouTube Music go to the running spotatui over the
MCP control channel (`infra/mcp/player.rs`).
Place new subcommands deliberately. stdout is protocol/output-only (`mcp` writes
JSON-RPC, `history recap` writes HTML) - diagnostics go to stderr; never add a
`println!` on a path a subcommand can reach. Self-update needs `User-Agent` +
`Accept: application/octet-stream` on GitHub asset requests and must not re-exec
during the Spotify login (the joined login stops being polled).
