// 0.47.1: the tab the daemon writes for a `k2 terminal spawn` restores as an
// attach-only pane: it names the spawn's key and holds no command, so a
// restore (app restart, workspace switch, a second window) can never start
// the command again. The JSON below is exactly what
// `terminal_spawn_once::layout_tab` writes (crates/k2-daemon).

import { describe, expect, it } from 'vitest'
import { restoreSerializedItem, serializeTab } from './tabs-layout-format'
import type { SerializedItem, Tab, TerminalItemData } from './tabs-types'
import { isTerminalSpawnKey } from './terminal-spawn-key'

const KEY = 'terminal-k2-deadbeef'
const PG = '0b1c2d3e-0000-4000-8000-000000000001'
const daemonItem = {
  id: `item-${PG}`,
  type: 'terminal',
  paneGroupId: PG,
  attachAgentName: KEY,
  commandHint: 'zsh',
} as unknown as SerializedItem

describe('k2 terminal spawn tab (daemon-written layout)', () => {
  it('restores attached to the spawn key, with no command to re-run', () => {
    const item = restoreSerializedItem(daemonItem, PG, '/ws/k2', new Map(), new Set())
    expect(item.type).toBe('terminal')
    const d = item.data as TerminalItemData
    expect(d.terminalId).toBe(PG)
    expect(d.attachAgentName).toBe(KEY)
    expect(d.command).toBeUndefined()
    expect(d.args).toBeUndefined()
    expect(d.commandHint).toBe('zsh')
  })

  it('a window re-saving the layout keeps the key and still writes no command', () => {
    const item = restoreSerializedItem(daemonItem, PG, '/ws/k2', new Map(), new Set())
    // A live pane would have the daemon's command stamped on it; the save
    // must still not carry it.
    ;(item.data as TerminalItemData).command = '/bin/zsh'
    ;(item.data as TerminalItemData).args = ['-lc', 'scripts/release.sh 0.47.1']
    const tab: Tab = {
      id: `adopted-${PG}`,
      title: 'Release',
      mosaicTree: PG,
      paneGroups: new Map([[PG, { id: PG, items: [item], activeItemIndex: 0 }]]),
    } as Tab
    const saved = JSON.stringify(serializeTab(tab))
    expect(saved).toContain(`"attachAgentName":"${KEY}"`)
    expect(saved).not.toContain('release.sh')
    expect(saved).not.toContain('"command"')
    expect(saved).not.toContain('"args"')
  })

  it('knows a spawn key from other session keys', () => {
    expect(isTerminalSpawnKey(KEY)).toBe(true)
    expect(isTerminalSpawnKey('terminal-0123abcd')).toBe(true)
    expect(isTerminalSpawnKey('terminal-')).toBe(false)
    expect(isTerminalSpawnKey('tab-abc')).toBe(false)
    expect(isTerminalSpawnKey('api-host-1')).toBe(false)
    expect(isTerminalSpawnKey(undefined)).toBe(false)
  })
})
