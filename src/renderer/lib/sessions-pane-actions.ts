// The Sessions pane's row menu (the shared right-click menu, from ⋯ or a
// right-click): what each row offers and what each choice does. The effects
// come in as `deps`, so the rules stay plain and testable.
//
//   - Primary: Copy address only (it is the workspace's canonical session;
//     nothing here changes or stops it).
//   - A sidecar, chat or worktree row: Open as a tab (or, once popped out,
//     Show in Sessions), Refresh (its own restart), Copy address when it has
//     one, then Stop session…, which asks first.
//   - A heartbeat run: open the Heartbeats drawer (it has no tab to show).
//   - An ended row: Copy address and Remove (forget it now).
//
// Stop: a session with a handle stops through the server (`sidecar/stop`);
// a chat tab with none closes its tab, the tab's own stop.

import type { ContextMenuItemDef } from '@/stores/context-menu'
import type { SessionItem } from './sessions-model'

export interface SessionMenuDeps {
  confirm: (opts: { title: string; message: string; confirmLabel: string; destructive: boolean; safeDefault: boolean }) => Promise<boolean>
  /** POST sidecar/stop for the session named `name` (its handle). */
  stopSidecar: (name: string) => Promise<void>
  /** Close the session's tab (its own stop). False when it has none here. */
  closeTab: (agentName: string) => boolean
  copy: (text: string) => Promise<void>
  /** The session's own restart. False when it isn't mounted here. */
  refresh: (agentName: string) => boolean
  /** "Open as a tab" (on) or "Show in Sessions" (off). */
  setAsTab: (agentName: string, on: boolean) => void
  openHeartbeats: () => void
  removeEnded: (agentName: string) => void
  error: (message: string) => void
}

export function sessionRowMenuItems(item: SessionItem, opts: { poppedOut: boolean }): ContextMenuItemDef[] {
  const copy: ContextMenuItemDef[] = item.address ? [{ id: 'copy', label: 'Copy address' }] : []
  if (item.kind === 'primary') return copy
  if (item.state === 'ended') return [...copy, { id: 'sep', label: '', type: 'separator' }, { id: 'remove', label: 'Remove' }]
  if (item.role === 'heartbeat') return [{ id: 'heartbeats', label: 'Open Heartbeats' }]
  return [
    opts.poppedOut ? { id: 'in-sessions', label: 'Show in Sessions' } : { id: 'as-tab', label: 'Open as a tab' },
    { id: 'refresh', label: 'Refresh' },
    ...copy,
    { id: 'sep', label: '', type: 'separator' },
    { id: 'stop', label: 'Stop session…', danger: true },
  ]
}

function message(err: unknown): string {
  return err instanceof Error && err.message ? err.message : String(err)
}

/** Stop a session, after asking. */
export async function stopSession(item: SessionItem, deps: SessionMenuDeps): Promise<void> {
  const ok = await deps.confirm({
    title: `Stop ${item.name}?`,
    message: 'Its process ends. Its Thread and transcript stay, and it can be resumed from Chat history.',
    confirmLabel: 'Stop session',
    destructive: true,
    safeDefault: true,
  })
  if (!ok) return
  try {
    if (item.handle) {
      await deps.stopSidecar(item.handle)
      return
    }
    if (!deps.closeTab(item.agentName)) deps.error(`${item.name} has no tab here to stop`)
  } catch (err) {
    deps.error(message(err))
  }
}

/** Do what the person picked in the row menu (null: dismissed). */
export async function runSessionMenuChoice(choice: string | null, item: SessionItem, deps: SessionMenuDeps): Promise<void> {
  switch (choice) {
    case 'copy':
      if (item.address) await deps.copy(item.address)
      return
    case 'as-tab':
      deps.setAsTab(item.agentName, true)
      return
    case 'in-sessions':
      deps.setAsTab(item.agentName, false)
      return
    case 'refresh':
      if (!deps.refresh(item.agentName)) deps.error(`${item.name} isn't open in this window, so it can't be refreshed here`)
      return
    case 'heartbeats':
      deps.openHeartbeats()
      return
    case 'remove':
      deps.removeEnded(item.agentName)
      return
    case 'stop':
      await stopSession(item, deps)
      return
    default:
      return
  }
}
