// Home → Tickets across servers (prd-home-cross-server-projects-tickets-v1
// §5.1; slice H3). Behind the Home | Server bar's switch (`k2.nav.homeServer`).
//
// One list of the open tickets assigned to you on every server you're
// connected to: Waiting on you first (waiting, needs discussion), then
// Answered (the agent's turn), newest first, each row with its server's tag
// when more than one server shows. "Show closed" adds resolved and
// dismissed ones. A server that can't answer says so in its own row and the
// others still show:
//   - offline: its last rows stay, dimmed, "as of …", with Retry;
//   - sign in: one "Sign in to <server>" row (that server's sign-in, never
//     the window's);
//   - no access / update needed: one line saying so.
//
// Opening a ticket shows today's detail (report, status, reassign, the
// discussion), wired to the ticket's OWN server: a ticket on the window's
// server is today's view exactly; one on another server runs on that
// server's Home ticket scope (its sign-in, the Home ticket allowlist), so a
// reply is stored there under your login there and wakes its own agent. The
// window stays where it is.
//
// The layout pieces (`HomeTicketsServerLine`, `HomeServerTag`, the section
// heads) are small and separate so K2 Design's drawings can restyle them.

import React, { useCallback, useMemo, useState } from 'react'
import { useStore } from 'zustand'
import { homeTicketScope, scopeForHost, type ServerScope } from '@/kessel/server-scope'
import { homeHostKey } from '@/lib/host-key'
import { useConnectHostStore } from '@/stores/connect-host'
import { NavTile } from '@/components/Layout/NavTile'
import { Button, ScrollEdgeFrame, Surface, TILE_FOOT_CLIP } from '@/components/ui'
import { PROJECT_BAR_ROW_HEIGHT } from '@/components/Projects/project-bar-height'
import { StateRetry } from '@/components/Projects/StateCard'
import { roomFailureActions } from '@/components/Home/room/RoomFailure'
import { formatRelativeTime } from '@/lib/format-relative-time'
import {
  mergeHomeTickets,
  showServerTags,
  type HomeServerState,
  type HomeTicketRow,
  type HomeTicketServer,
} from '@/lib/home-tickets'
import { homeTicketsEngine, useHomeTicketsHold } from '@/stores/home-tickets-instance'
import { FeedbackCard, SectionHeader } from './TicketCard'
import { FeedbackItemView } from './FeedbackItemView'
import { TicketScopeProvider } from './ticket-scope'
import { TicketClockContext, TicketNow, useTicketClock } from './ticket-clock'
import { useKeptPageHidden } from '@/contexts/KeptPageContext'

/** The scope a Home ticket runs on: null for the window's own server (the
 *  Tickets page's path, unchanged), else that server's Home ticket scope. */
export function homeRowScope(hostKey: string, windowHostKey: string): ServerScope | null {
  if (hostKey === windowHostKey) return null
  return homeTicketScope(scopeForHost(hostKey))
}

/** The server's tag on a row (only when more than one server shows). */
export function HomeServerTag({ label, state }: { label: string; state: HomeServerState }): React.JSX.Element {
  return (
    <span
      data-home-server-tag=""
      data-server-state={state}
      className="inline-flex items-center gap-1 max-w-full truncate type-badge px-1.5 rounded-[var(--radius-pill)] bg-[var(--color-wash-2)] text-[var(--color-text-secondary)]"
      title={label}
    >
      {state === 'checking' && <span aria-hidden className="w-1.5 h-1.5 rounded-full bg-[var(--color-status-warning-text)]" />}
      {label}
    </span>
  )
}

/** What a server that isn't live says, in its own row. */
export function homeServerLine(s: HomeTicketServer, now: number): { text: string; action: 'retry' | 'sign-in' | null } | null {
  switch (s.state) {
    case 'offline': {
      const when = s.fetchedAt !== null ? `, as of ${formatRelativeTime(Math.floor(s.fetchedAt / 1000), Math.floor(now / 1000))}` : ''
      return { text: `${s.label} is offline${when}`, action: 'retry' }
    }
    case 'sign-in':
      return { text: `Sign in to ${s.label} to see your tickets there`, action: 'sign-in' }
    case 'no-access':
      return { text: `Your login on ${s.label} can’t see tickets`, action: null }
    case 'update-needed':
      return { text: `Update ${s.label} to see its tickets`, action: null }
    default:
      return null
  }
}

export function HomeTicketsServerLine({ server, now }: { server: HomeTicketServer; now: number }): React.JSX.Element | null {
  const line = homeServerLine(server, now)
  const [busy, setBusy] = useState(false)
  if (!line) return null
  const actions = roomFailureActions(server.hostKey)
  return (
    <div
      data-home-tickets-server-line=""
      data-server-state={server.state}
      className="flex items-center gap-2 px-2 py-1.5 type-hint text-[var(--color-text-muted)]"
      title={server.detail ?? undefined}
    >
      <span className="flex-1 min-w-0 truncate">{line.text}</span>
      {line.action === 'retry' && (
        <StateRetry
          busy={busy}
          onClick={() => {
            setBusy(true)
            void homeTicketsEngine()
              .refresh(server.hostKey)
              .finally(() => setBusy(false))
          }}
        />
      )}
      {line.action === 'sign-in' && (
        <Button variant="quiet" data-testid="home-tickets-sign-in" onClick={() => actions.signIn()}>
          Sign in
        </Button>
      )}
    </div>
  )
}

function windowHostKeyNow(active: ReturnType<typeof useConnectHostStore.getState>['activeHost']): string {
  return homeHostKey(active)
}

export function HomeTicketsView(): React.JSX.Element {
  const pageHidden = useKeptPageHidden()
  useHomeTicketsHold('page', !pageHidden)
  const engine = homeTicketsEngine()
  const servers = useStore(engine.store, (s) => s.servers)
  const order = useStore(engine.store, (s) => s.order)
  const showClosed = useStore(engine.store, (s) => s.showClosed)
  const revision = useStore(engine.store, (s) => s.revision)
  const activeHost = useConnectHostStore((s) => s.activeHost)
  const windowKey = windowHostKeyNow(activeHost)
  const clock = useTicketClock(pageHidden)
  const [selected, setSelected] = useState<string | null>(null)

  const groups = useMemo(() => mergeHomeTickets(servers, order), [servers, order])
  const tags = useMemo(() => showServerTags(servers), [servers])
  const all = useMemo(() => [...groups.waiting, ...groups.answered, ...groups.closed], [groups])
  const selectedRow = useMemo(() => all.find((r) => r.rowKey === selected) ?? null, [all, selected])
  const loading = order.length === 0 || order.every((k) => servers[k]?.state === 'checking')
  const onMutated = useCallback((): void => {
    void engine.refresh()
  }, [engine])

  const card = (row: HomeTicketRow): React.JSX.Element => {
    const scope = homeRowScope(row.hostKey, windowKey)
    const server = servers[row.hostKey]
    const dim = server?.state === 'offline'
    const body = (
      <div key={row.rowKey} data-home-ticket-row={row.rowKey} data-dimmed={dim ? '' : undefined} className={dim ? 'opacity-60' : undefined}>
        {tags && (
          <div className="px-1 pb-0.5">
            <HomeServerTag label={row.serverLabel} state={server?.state ?? 'checking'} />
          </div>
        )}
        <FeedbackCard
          row={row}
          selected={row.rowKey === selected}
          onSelect={() => setSelected(row.rowKey)}
          onMutated={onMutated}
        />
      </div>
    )
    return scope ? (
      <TicketScopeProvider key={row.rowKey} scope={scope}>
        {body}
      </TicketScopeProvider>
    ) : (
      body
    )
  }

  const lines = order.map((k) => servers[k]).filter((s): s is HomeTicketServer => !!s && homeServerLine(s, Date.now()) !== null)
  const selectedScope = selectedRow ? homeRowScope(selectedRow.hostKey, windowKey) : null

  return (
    <TicketClockContext.Provider value={clock}>
      <div className="relative flex-1 min-h-0 min-w-0 flex gap-[var(--gap-pane)]" data-testid="home-tickets">
        <NavTile data-testid="home-tickets-list" className="flex flex-col min-h-0" style={{ width: 340 }}>
          <div
            className="flex items-center gap-2 px-3 flex-shrink-0 border-b border-[var(--color-border)]"
            style={{ height: PROJECT_BAR_ROW_HEIGHT }}
          >
            <span className="flex-1 type-name text-[var(--color-text-primary)]">Assigned to you</span>
            <label className="flex items-center gap-1 type-hint text-[var(--color-text-muted)] cursor-pointer">
              <input
                type="checkbox"
                data-testid="home-tickets-show-closed"
                checked={showClosed}
                onChange={(e) => void engine.setShowClosed(e.target.checked)}
              />
              Show closed
            </label>
          </div>
          <ScrollEdgeFrame
            className={`flex-1 min-h-0 ${TILE_FOOT_CLIP}`}
            scrollClassName="overflow-y-auto overflow-x-hidden px-2 pb-2"
            tint="var(--tile-fill, var(--color-bg-surface))"
            heavy
            blur={false}
            testId="home-tickets-scroll"
          >
            <div role="listbox" aria-label="Your tickets across servers" className="flex flex-col gap-1.5 pt-2">
              {lines.map((s) => (
                <HomeTicketsServerLine key={s.hostKey} server={s} now={Date.now()} />
              ))}
              {loading && <p className="px-2 py-3 type-hint text-[var(--color-text-muted)]">Asking your servers…</p>}
              {!loading && all.length === 0 && (
                <p data-testid="home-tickets-empty" className="px-2 py-3 type-hint text-[var(--color-text-muted)]">
                  Nothing is assigned to you on your servers.
                </p>
              )}
              {groups.waiting.length > 0 && (
                <div role="group" aria-label="Waiting on you" data-home-tickets-group="waiting" className="flex flex-col gap-1.5">
                  <SectionHeader label="Waiting on you" count={groups.waiting.length} />
                  {groups.waiting.map(card)}
                </div>
              )}
              {groups.answered.length > 0 && (
                <div role="group" aria-label="Answered" data-home-tickets-group="answered" className="flex flex-col gap-1.5">
                  <SectionHeader label="Answered" count={groups.answered.length} />
                  {groups.answered.map(card)}
                </div>
              )}
              {showClosed && groups.closed.length > 0 && (
                <div role="group" aria-label="Closed" data-home-tickets-group="closed" className="flex flex-col gap-1.5">
                  <SectionHeader label="Closed" count={groups.closed.length} />
                  {groups.closed.map(card)}
                </div>
              )}
            </div>
          </ScrollEdgeFrame>
        </NavTile>
        <div className="flex-1 min-w-0 min-h-0 flex flex-col">
          {selectedRow ? (
            <TicketNow>
              {(nowSec) => {
                const view = (
                  <FeedbackItemView
                    key={selectedRow.rowKey}
                    id={selectedRow.id}
                    listRow={selectedRow}
                    nowSec={nowSec}
                    revision={revision}
                    onMutated={onMutated}
                  />
                )
                return selectedScope ? <TicketScopeProvider scope={selectedScope}>{view}</TicketScopeProvider> : view
              }}
            </TicketNow>
          ) : (
            <Surface
              role2="solid"
              material="tile"
              bordered={false}
              className="flex-1 flex flex-col items-center justify-center gap-3 text-center px-6 min-w-0"
            >
              <p className="type-row text-[var(--color-text-secondary)] max-w-[40ch] text-balance">
                {all.length > 0 ? 'Pick a ticket to read its report and answer the agent.' : 'When an agent on any of your servers asks you something, it shows here.'}
              </p>
            </Surface>
          )}
        </div>
      </div>
    </TicketClockContext.Provider>
  )
}
