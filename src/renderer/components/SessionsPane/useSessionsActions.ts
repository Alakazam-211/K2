// What the Sessions pane and tray do with a row: show it in the Chat tab,
// open its menu, start a new session. Shared by both.

import { createElement, useCallback } from 'react'
import { PlusIcon } from 'lucide-react'
import type { Room } from '@/stores/room'
import type { SessionItem } from '@/lib/sessions-model'
import { runSessionMenuChoice, sessionRowMenuItems, type SessionMenuDeps } from '@/lib/sessions-pane-actions'
import { chatTabIdOf, withAsTab } from '@/lib/sessions-in-thread'
import { requestSessionPaneAction } from '@/lib/session-actions-registry'
import { setSessionsViewing } from '@/stores/sessions-in-thread-prefs'
import { clearEndedSession } from '@/stores/session-roster'
import { showContextMenu } from '@/lib/context-menu'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { useToastStore } from '@/stores/toast'
import { copyWithToast } from '@/lib/copy-path'
import { daemonCliPost } from '@/lib/daemon-cli'
import { agentNameForTerminal } from '@/stores/activity'
import { usePresetsStore } from '@/stores/presets'
import type { Tab, TerminalItemData } from '@/stores/tabs-types'

/** The main strip's tab that holds `agentName`'s terminal (hidden or popped
 *  out), or undefined. */
function tabOfSession(tabs: readonly Tab[], agentName: string): Tab | undefined {
  return tabs.find((t) =>
    [...t.paneGroups.values()].some((pg) =>
      pg.items.some((i) => i.type === 'terminal' && agentNameForTerminal(i.data as TerminalItemData) === agentName),
    ),
  )
}

export interface SessionsActions {
  pick: (item: SessionItem) => void
  menu: (item: SessionItem) => Promise<void>
  newSession: () => Promise<void>
  /** Is this session popped out to its own tab? */
  poppedOut: (agentName: string) => boolean
}

export function useSessionsActions(
  room: Pick<Room, 'scope' | 'tabs' | 'readOnly'>,
  ws: { projectId: string; path: string } | null,
  onMenuOpen?: (agentName: string | null) => void,
): SessionsActions {
  const projectId = ws?.projectId ?? null
  const path = ws?.path ?? null

  const showInChat = useCallback(
    (agentName: string | null) => {
      if (!projectId) return
      const s = room.tabs.getState()
      setSessionsViewing(room.scope, projectId, agentName)
      const chatId = chatTabIdOf(s.tabs)
      if (chatId && s.activeTabId !== chatId) s.setActiveTabInGroup(0, chatId)
    },
    [room, projectId],
  )

  const poppedOut = useCallback(
    (agentName: string) => tabOfSession(room.tabs.getState().tabs, agentName)?.asTab === true,
    [room],
  )

  const pick = useCallback(
    (item: SessionItem) => {
      if (!projectId) return
      if (item.role === 'heartbeat') {
        showInChat(null)
        requestSessionPaneAction(room.scope.id, projectId, 'openHeartbeats')
        return
      }
      if (item.kind === 'primary' || item.state === 'ended') {
        if (item.kind === 'primary') showInChat(null)
        return
      }
      const tab = tabOfSession(room.tabs.getState().tabs, item.agentName)
      if (tab?.asTab) {
        room.tabs.getState().setActiveTabInGroup(0, tab.id)
        return
      }
      showInChat(item.agentName)
    },
    [room, projectId, showInChat],
  )

  const deps = useCallback(
    (): SessionMenuDeps => ({
      confirm: (opts) => useConfirmDialogStore.getState().confirm(opts),
      stopSidecar: async (name) => {
        await daemonCliPost(room.scope, 'sidecar/stop', { workspace: projectId ?? '', name, force: true })
      },
      closeTab: (agentName) => {
        const tab = tabOfSession(room.tabs.getState().tabs, agentName)
        if (!tab || room.readOnly) return false
        room.tabs.getState().removeTabFromGroup(0, tab.id)
        return true
      },
      copy: (text) => copyWithToast(text, 'Address copied', "Couldn't copy the address"),
      refresh: (agentName) => requestSessionPaneAction(room.scope.id, agentName, 'refresh'),
      setAsTab: (agentName, on) => {
        const s = room.tabs.getState()
        const tab = tabOfSession(s.tabs, agentName)
        if (!tab) {
          useToastStore.getState().addToast("This session has no tab in this window yet", 'info')
          return
        }
        const tabs = withAsTab(s.tabs, tab.id, on) as Tab[]
        if (tabs !== s.tabs) room.tabs.setState({ tabs })
        if (on) {
          room.tabs.getState().setActiveTabInGroup(0, tab.id)
        } else {
          showInChat(agentName)
        }
      },
      openHeartbeats: () => {
        if (!projectId) return
        showInChat(null)
        requestSessionPaneAction(room.scope.id, projectId, 'openHeartbeats')
      },
      removeEnded: (agentName) => {
        if (projectId) clearEndedSession(room.scope, projectId, agentName)
      },
      error: (message) => useToastStore.getState().addToast(message, 'error'),
    }),
    [room, projectId, showInChat],
  )

  const menu = useCallback(
    async (item: SessionItem) => {
      onMenuOpen?.(item.agentName)
      const items = sessionRowMenuItems(item, { poppedOut: poppedOut(item.agentName) })
      if (room.readOnly) {
        // A view-only room changes nothing on its server: copying is all.
        for (let i = items.length - 1; i >= 0; i--) if (items[i].id !== 'copy') items.splice(i, 1)
      }
      if (items.length === 0) {
        onMenuOpen?.(null)
        return
      }
      const choice = await showContextMenu(items)
      onMenuOpen?.(null)
      await runSessionMenuChoice(choice, item, deps())
    },
    [room, deps, poppedOut, onMenuOpen],
  )

  const newSession = useCallback(async () => {
    if (!path || room.readOnly) return
    const presets = usePresetsStore.getState().presets.filter((p) => p.enabled !== 0)
    if (presets.length === 0) {
      useToastStore.getState().addToast('No agent presets are turned on. Add one in Settings.', 'info')
      return
    }
    const choice = await showContextMenu([
      { id: 'heading', label: 'New session', type: 'heading' },
      ...presets.map((p) => ({ id: `preset:${p.id}`, label: p.label, icon: createElement(PlusIcon, { size: 14 }) })),
    ])
    if (!choice?.startsWith('preset:')) return
    await usePresetsStore.getState().launchPreset(room.tabs, choice.slice('preset:'.length), path, 'tab', 0)
  }, [room, path])

  return { pick, menu, newSession, poppedOut }
}

