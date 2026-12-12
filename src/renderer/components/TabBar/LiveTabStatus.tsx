// A tab's live status, read from the room's activity view by the tab
// itself (not by the whole tab bar).
//
// The activity view changes up to 10 times a second for each working
// session on the server. The tab bars used to read the whole view, so every
// change redrew every bar in every split column. Here each tab selects only
// its own status, as plain values compared field by field, so a change
// redraws a tab only when what it shows changes, and never the bar.
//
// The marks themselves are drawn by TabStatus.tsx, exactly as before.

import { memo, useMemo, type ReactNode } from 'react'
import { useStore } from 'zustand'
import { useShallow } from 'zustand/react/shallow'
import { perfCount } from '@/lib/perf/perf-count'
import { sessionsStatus, worseUnseen, type AgentStatusView } from '@/lib/agent-status'
import {
  agentUnseenOutcome,
  isBusyDisplay,
  rowForAgentName,
  type ActivityViewStore,
  type ScopeActivity,
} from '@/stores/activity'
import { TabSlotRest, terminalsStatus, type StatusTerminal } from '@/components/TabBar/TabStatus'
import { PinnedTabMark } from '@/components/TabBar/TabPin'
import { useTip } from '@/lib/tip'
import { useHiddenSessionTerminals } from '@/components/SessionsPane/useSessionsInThread'

/** What a tab draws: the shared status view, plus whether any of its
 *  sessions is working or waiting (the close button's warning). */
export interface TabStatusFields extends AgentStatusView {
  busy: boolean
}

/** Which sessions a tab's status folds over. `terminals` null = the tab
 *  shows no status. `chatProjectId` (the pinned Chat only): also fold its
 *  daemon chat session, whose agent name is the project id. */
export interface TabStatusSource {
  terminals: readonly StatusTerminal[] | null
  chat?: { projectId: string | null }
}

/** Pure: the tab's status from the activity view (plain values only). */
export function tabStatusOf(s: ScopeActivity, src: TabStatusSource): TabStatusFields | null {
  if (!src.terminals) return null
  const { view, rows, unseen } = terminalsStatus(s, src.terminals)
  if (!src.chat) return { ...view, busy: rows.some((r) => isBusyDisplay(r.display)) }
  const projectId = src.chat.projectId
  const chatRow = projectId ? rowForAgentName(s, projectId) : null
  const chatView = sessionsStatus({
    rows: chatRow ? [...rows, chatRow] : rows,
    unseen: projectId ? worseUnseen(unseen, agentUnseenOutcome(s, projectId)) : unseen,
    daemonRows: s.supported,
    skewMs: s.skewMs,
  })
  return { ...chatView, busy: false }
}

/** React: one tab's status. Re-renders the caller only when a field of the
 *  status changes. */
export function useTabStatus(store: ActivityViewStore, src: TabStatusSource): TabStatusFields | null {
  return useStore(store, useShallow((s: ScopeActivity) => tabStatusOf(s, src)))
}

/** Renders `children` with one tab's status; only this re-renders when the
 *  status changes. */
export const LiveTabStatus = memo(function LiveTabStatus({
  store,
  terminals,
  chatProjectId,
  children,
}: {
  store: ActivityViewStore
  terminals: readonly StatusTerminal[] | null
  /** Set (even to null) on the pinned Chat tab only. */
  chatProjectId?: string | null
  children: (status: TabStatusFields | null) => ReactNode
}): React.JSX.Element {
  perfCount('tabstatus.render')
  // Sessions in the Thread: the pinned Chat tab also sums the sessions whose
  // tabs left the strip (none with the switch off).
  const hidden = useHiddenSessionTerminals(chatProjectId)
  const folded = useMemo(
    () => (terminals && hidden.length > 0 ? [...terminals, ...hidden] : terminals),
    [terminals, hidden],
  )
  const status = useTabStatus(store, {
    terminals: folded,
    chat: chatProjectId === undefined ? undefined : { projectId: chatProjectId },
  })
  return <>{children(status)}</>
})

const CLOSE_GLYPH = (
  <svg width="8" height="8" viewBox="0 0 8 8" fill="none" stroke="currentColor" strokeWidth="1.5">
    <line x1="1" y1="1" x2="7" y2="7" />
    <line x1="7" y1="1" x2="1" y2="7" />
  </svg>
)
const MINIMIZE_GLYPH = (
  <svg width="8" height="8" viewBox="0 0 8 8" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round">
    <line x1="1.5" y1="4" x2="6.5" y2="4" />
  </svg>
)
const SLOT_STYLE: React.CSSProperties = { width: 14, height: 14, marginLeft: 'var(--clu-gap)' }

/** A room tab's status / close slot (S5). At rest it shows the tab's status
 *  (else live / reaped), or the working grid with the status as a
 *  bottom-left badge (0.46.0); hovering ANYWHERE on the
 *  tab swaps it for the close glyph: × for a regular tab, – (minimize) for
 *  a heartbeat / API tab. A pinned tab shows its status or working, else a
 *  static pin where the live / reaped square would be (TabPin.tsx). A
 *  view-only room closes nothing but still shows the status. */
export const TabCloseSlot = memo(function TabCloseSlot({
  store,
  terminals,
  tabId,
  pinned,
  minimize,
  readOnly,
  onClose,
}: {
  store: ActivityViewStore
  /** The tab's terminal sessions (empty: not a session tab). */
  terminals: readonly StatusTerminal[]
  tabId: string
  pinned: boolean
  minimize: boolean
  readOnly: boolean
  onClose: (e: React.MouseEvent, tabId: string) => void
}): React.JSX.Element | null {
  const tip = useTip()
  perfCount('tabstatus.render')
  const isSessionTab = terminals.length > 0
  const status = useTabStatus(store, { terminals: isSessionTab ? terminals : null })
  const rest = status ? <TabSlotRest view={status} pinned={pinned} /> : pinned ? <PinnedTabMark /> : null
  if (readOnly) {
    return rest ? (
      <span data-tab-status-slot="" className="flex flex-shrink-0 items-center justify-center" style={SLOT_STYLE}>
        {rest}
      </span>
    ) : null
  }
  const busy = status?.busy ?? false
  const glyph = minimize ? MINIMIZE_GLYPH : CLOSE_GLYPH
  // The slot draws only a glyph or a status mark: this is its name, tips on or off.
  const label = minimize
    ? busy
      ? 'Session is working — hide anyway (PTY keeps running)'
      : 'Hide tab — session keeps running in the background'
    : busy
      ? 'Agent is active — close anyway'
      : status?.status === 'done' || status?.status === 'failed'
        ? 'Agent finished while you were away — click the tab to review'
        : 'Close tab'
  return (
    <button
      className="flex flex-shrink-0 items-center justify-center hover:bg-[var(--color-wash-2)] group/close"
      style={SLOT_STYLE}
      data-tab-close-slot="close"
      data-tab-status={status?.status}
      onClick={(e) => onClose(e, tabId)}
      aria-label={label}
      title={tip(label)}
    >
      {rest ? (
        <>
          <span data-tab-slot-rest="" className="flex group-hover:hidden">{rest}</span>
          <span data-tab-slot-hover="" className="hidden group-hover:flex">{glyph}</span>
        </>
      ) : (
        glyph
      )}
    </button>
  )
})
