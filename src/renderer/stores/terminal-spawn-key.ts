// A `k2 terminal spawn` session's key (0.47.1): `terminal-<agent>-<8 hex>`,
// minted by the daemon for every spawn and run once. Its tab (written by
// the daemon into the workspace layout) attaches by this key and never
// carries the command; the daemon refuses any later run under it
// (`crates/k2-daemon/src/terminal_spawn_once.rs`).

const PREFIX = 'terminal-'

export function isTerminalSpawnKey(name: string | null | undefined): name is string {
  return typeof name === 'string' && name.startsWith(PREFIX) && name.length > PREFIX.length
}
