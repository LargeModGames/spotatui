### MCP server (feature `mcp-server`)

`spotatui mcp` is a stdio relay to the running TUI over loopback TCP: the TUI
listens on 127.0.0.1 with a token published in a 0600
`~/.config/spotatui/mcp.json`, gated on `behavior.mcp_enabled`. The relay
reconnects per line because the two processes have independent lifetimes.
`spotatui mcp` blocks - use `spotatui mcp status` to test. A subcommand that
needs the player calls a tool of the running spotatui with
`player.rs::RunningPlayer`, so the keys of the tool replies are its interface
too. A playback change that no tool offers goes there as an `Action`, through a
method of our own (`server.rs::CONTROL_METHOD`) that refuses each action outside
the list of `server.rs::is_playback_control`. The protocol
(`src/infra/mcp/protocol.rs`) is hand-rolled: keep MCP *protocol* errors (unknown
tool, bad args) distinct from tool *execution* errors (`isError: true`) - clients
feed only the second back to the model.
