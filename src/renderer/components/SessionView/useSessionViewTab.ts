import { useCallback, useEffect, useRef, useState } from 'react'
import { useConnectHostStore } from '@/stores/connect-host'
import { homeHostKey } from '@/lib/host-key'
import type { ServerScope } from '@/kessel/server-scope'
import {
  type SessionSplitSides,
  type SessionViewTab,
  type SplitPaneView,
  hasRememberedSessionView,
  readSessionTerminalRevealed,
  resolveSessionView,
  sessionViewPaneStorageKey,
  sessionViewSplitStorageKey,
  sessionViewTabStorageKey,
  sessionViewTerminalStorageKey,
  writeSessionPaneView,
  writeSessionSplitSides,
  writeSessionTerminalRevealed,
  writeSessionViewTab,
} from './sessionViewTab'
import type { ThreadPanelKind } from './threadPanels'
import { sessionViewRequestFor, useSessionViewRequestStore } from '@/stores/session-view-request'

export interface SessionViewChoice {
  viewTab: SessionViewTab
  setViewTab: (tab: SessionViewTab) => void
  splitLeft: SplitPaneView
  splitRight: SplitPaneView
  setSplitLeft: (view: SplitPaneView) => void
  setSplitRight: (view: SplitPaneView) => void
  /** Thread view's terminal is revealed in this conversation. */
  terminalRevealed: boolean
  setTerminalRevealed: (next: boolean) => void
  /** Which conversation's memory `terminalRevealed` is. */
  terminalRevealKey: string | null
  /** Thread view's open slide-out panel (Chatter or Heartbeats), or null.
   *  Not remembered: a new window or conversation opens with none. Opening
   *  one hides the terminal, and revealing the terminal closes it. */
  threadPanel: ThreadPanelKind | null
  setThreadPanel: (next: ThreadPanelKind | null) => void
  /** Put the terminal on screen: Thread view reveals it, Chatter (or a
   *  Split without a terminal side) switches to Terminal view; where it
   *  already shows, nothing changes. */
  openTerminal: () => void
}

/** What "open the terminal" does from a view: reveal it beside the Thread,
 *  switch to the Terminal view, or nothing (it is on screen). */
export function openTerminalStep(view: SessionViewTab, sides: SessionSplitSides): 'reveal' | 'switch' | null {
  if (view === 'thread') return 'reveal'
  if (view === 'chatter') return 'switch'
  if (view === 'split') return sides.left === 'terminal' || sides.right === 'terminal' ? null : 'switch'
  return null
}

/** Which server's view memory a room reads and writes: the ROOM's server.
 *  The primary room follows the window's server (`windowHostKey`, so a
 *  server switch re-reads); a room pinned from Home uses its own server's
 *  host key. Agent A on server X therefore shares one entry whether it was
 *  opened from the server switcher or from Home. */
export function sessionViewHostKey(
  scope: Pick<ServerScope, 'isPrimary' | 'hostKey'>,
  windowHostKey: string,
): string {
  return scope.isPrimary ? windowHostKey : scope.hostKey
}

/** Remembered view for this client + the room's server + named conversation,
 *  including both split sides. `scope` is the room's scope (`useRoom().scope`).
 *  `pinnedProjectId`: the workspace whose pinned Chat this is; given, an
 *  opener's one-shot view ask for it (`stores/session-view-request.ts`, the
 *  window's server only) wins over the remembered view once.
 *
 *  `carryOnRekey`: the key is this pane's conversation, which can be named
 *  late or change under the same pane (an asleep agent woken, a sidecar's
 *  conversation adopted, a respawn). Once the person has changed the view
 *  here (the view, a Split side, the terminal peek, a panel), a new key
 *  keeps what is on screen and remembers it for that conversation, instead
 *  of reading that conversation's memory: one click on the terminal opens
 *  it and it stays open through the wake. Off for a deliberate change of
 *  conversation (the session dropdown), which reads its own memory. A view
 *  nobody touched still reads the new key's memory when it has one; a new
 *  key this client has never shown keeps what is on screen too, rather
 *  than opening in the "New agents open in" default: the same pane didn't
 *  become a new agent because the daemon named another conversation (a
 *  respawn, a resume of a newer one, a wake after sleep).
 *
 *  `paneKey`: the agent whose pane this is (the pinned Chat's project id).
 *  Its last shown view is remembered per server and read while the
 *  conversation isn't known yet (a reload or a wake, before or without the
 *  ensure's answer) and for a conversation this client has no memory of,
 *  so the server not naming a conversation never resets the view the
 *  person chose. */
export function useSessionViewTab(
  sessionKey: string | null,
  scope: Pick<ServerScope, 'isPrimary' | 'hostKey'>,
  pinnedProjectId?: string | null,
  opts?: { carryOnRekey?: boolean; paneKey?: string | null },
): SessionViewChoice {
  // Subscribed so the primary room re-reads after a server switch (Home M1).
  const windowHostKey = useConnectHostStore((s) => homeHostKey(s.activeHost))
  const hostKey = sessionViewHostKey(scope, windowHostKey)
  const storageKey = sessionKey ? sessionViewTabStorageKey(hostKey, sessionKey) : null
  const splitKey = sessionKey ? sessionViewSplitStorageKey(hostKey, sessionKey) : null
  const terminalKey = sessionKey ? sessionViewTerminalStorageKey(hostKey, sessionKey) : null
  const paneKey = opts?.paneKey ? sessionViewPaneStorageKey(hostKey, opts.paneKey) : null
  // A conversation this client has never shown opens in the
  // "New agents open in" choice (Settings → Workspaces / Agents → Workspace settings); one with
  // a remembered view keeps it.
  const [viewTab, setViewTabState] = useState<SessionViewTab>(
    () => resolveSessionView(storageKey, splitKey, paneKey).tab,
  )
  const [sides, setSides] = useState<SessionSplitSides>(
    () => resolveSessionView(storageKey, splitKey, paneKey).sides,
  )

  // The person changed the view in this pane (see `carryOnRekey`).
  const touchedRef = useRef(false)
  // The key the memos below were last keyed to, and whether its change
  // carries the view over (the effect below writes it for the new key).
  const lastHostRef = useRef(hostKey)
  const carryPendingRef = useRef(false)
  const shownRef = useRef({ tab: viewTab, sides })

  // Keyed during render, so a change of conversation lands in one commit
  // with its own memory (and never reads as a toggle: no animation).
  const [revealMemo, setRevealMemo] = useState(() => ({
    key: terminalKey,
    revealed: readSessionTerminalRevealed(terminalKey),
  }))
  // The open panel belongs to this conversation too (keyed the same way).
  const [panelMemo, setPanelMemo] = useState<{ key: string | null; panel: ThreadPanelKind | null }>(() => ({
    key: terminalKey,
    panel: null,
  }))
  // What this render shows: the state, or a new conversation's own view.
  let shownTab = viewTab
  let shownSides = sides
  if (revealMemo.key !== terminalKey) {
    // Same server, same pane, and a view the person set or a conversation
    // this client has never shown: what is on screen stays (never the "New
    // agents open in" default for a pane that already showed a view).
    const carry =
      opts?.carryOnRekey === true &&
      lastHostRef.current === hostKey &&
      terminalKey !== null &&
      (touchedRef.current || !hasRememberedSessionView(storageKey))
    carryPendingRef.current = carry
    lastHostRef.current = hostKey
    if (!carry) {
      // The new conversation's own view, in this render: the first frame for
      // it is already right (never one frame of the last view or the
      // default, then a jump).
      const resolved = resolveSessionView(storageKey, splitKey, paneKey)
      shownTab = resolved.tab
      shownSides = resolved.sides
      setViewTabState(resolved.tab)
      setSides(resolved.sides)
    }
    setRevealMemo({ key: terminalKey, revealed: carry ? revealMemo.revealed : readSessionTerminalRevealed(terminalKey) })
    setPanelMemo({ key: terminalKey, panel: carry ? panelMemo.panel : null })
  } else if (panelMemo.key !== terminalKey) {
    setPanelMemo({ key: terminalKey, panel: null })
  }
  shownRef.current = { tab: shownTab, sides: shownSides }
  const revealedRef = useRef(revealMemo.revealed)
  revealedRef.current = revealMemo.revealed

  useEffect(() => {
    if (carryPendingRef.current) {
      // Carried over: what is shown is now this conversation's memory.
      carryPendingRef.current = false
      if (storageKey) writeSessionViewTab(storageKey, shownRef.current.tab)
      if (splitKey) writeSessionSplitSides(splitKey, shownRef.current.sides)
      if (terminalKey) writeSessionTerminalRevealed(terminalKey, revealedRef.current)
      return
    }
    // The view was resolved in render (above); remember it here.
    const resolved = resolveSessionView(storageKey, splitKey, paneKey)
    // Remember the first view so a later change to the setting does not
    // move a conversation the user has already seen. A saved Chat view
    // (retired) was read as the Thread; write that back so `chat` is gone.
    if ((resolved.fresh || resolved.migrated) && storageKey && splitKey) {
      writeSessionViewTab(storageKey, resolved.tab)
      writeSessionSplitSides(splitKey, resolved.sides)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [storageKey, splitKey])

  // The agent's pane memory follows what is shown for a known conversation,
  // or what the person picked before one was named. A view shown while the
  // conversation is unknown and untouched (read from this memory, or the
  // default) is never written back over it.
  useEffect(() => {
    if (!paneKey) return
    if (!storageKey && !touchedRef.current) return
    writeSessionPaneView(paneKey, viewTab, sides)
  }, [paneKey, storageKey, viewTab, sides])

  // An opener asked for this workspace's Chat in a set view (Kessel opens in
  // the Thread). Declared after the read above, so in the commit where the
  // conversation becomes known it lands last. Shown at once; taken and
  // remembered once there is a conversation to remember it for.
  const viewRequest = useSessionViewRequestStore((s) =>
    scope.isPrimary ? sessionViewRequestFor(s.pending, pinnedProjectId) : null,
  )
  useEffect(() => {
    if (!viewRequest) return
    setViewTabState(viewRequest.view)
    if (storageKey) {
      writeSessionViewTab(storageKey, viewRequest.view)
      useSessionViewRequestStore.getState().clear(viewRequest.projectId)
    }
  }, [viewRequest, storageKey])

  const setViewTab = useCallback(
    (next: SessionViewTab) => {
      touchedRef.current = true
      setViewTabState(next)
      if (storageKey) writeSessionViewTab(storageKey, next)
      // Split view has no drawers (it picks its sides instead): an open
      // Chatter or Heartbeats panel closes rather than wait for Thread view.
      if (next === 'split') setPanelMemo((prev) => (prev.panel ? { ...prev, panel: null } : prev))
    },
    [storageKey],
  )

  const setSplitLeft = useCallback(
    (left: SplitPaneView) => {
      touchedRef.current = true
      setSides((prev) => {
        const next = { left, right: prev.right }
        if (splitKey) writeSessionSplitSides(splitKey, next)
        return next
      })
    },
    [splitKey],
  )

  const setSplitRight = useCallback(
    (right: SplitPaneView) => {
      touchedRef.current = true
      setSides((prev) => {
        const next = { left: prev.left, right }
        if (splitKey) writeSessionSplitSides(splitKey, next)
        return next
      })
    },
    [splitKey],
  )

  const setTerminalRevealed = useCallback(
    (revealed: boolean) => {
      touchedRef.current = true
      setRevealMemo({ key: terminalKey, revealed })
      if (terminalKey) writeSessionTerminalRevealed(terminalKey, revealed)
      // One drawer at a time.
      if (revealed) setPanelMemo({ key: terminalKey, panel: null })
    },
    [terminalKey],
  )

  const terminalRevealedNow = revealMemo.revealed
  const setThreadPanel = useCallback(
    (panel: ThreadPanelKind | null) => {
      touchedRef.current = true
      setPanelMemo({ key: terminalKey, panel })
      if (panel && terminalRevealedNow) {
        setRevealMemo({ key: terminalKey, revealed: false })
        if (terminalKey) writeSessionTerminalRevealed(terminalKey, false)
      }
    },
    [terminalKey, terminalRevealedNow],
  )

  const openTerminal = useCallback(() => {
    const step = openTerminalStep(shownRef.current.tab, shownRef.current.sides)
    if (step === 'reveal') setTerminalRevealed(true)
    else if (step === 'switch') setViewTab('terminal')
  }, [setTerminalRevealed, setViewTab])

  return {
    viewTab: shownTab,
    setViewTab,
    splitLeft: shownSides.left,
    splitRight: shownSides.right,
    setSplitLeft,
    setSplitRight,
    terminalRevealed: revealMemo.revealed,
    setTerminalRevealed,
    terminalRevealKey: terminalKey,
    threadPanel: panelMemo.panel,
    setThreadPanel,
    openTerminal,
  }
}
