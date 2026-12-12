// Home → Tickets across servers (prd-home-cross-server-projects-tickets-v1
// §5.1; slice H3; K2 Design spec home-cross-server §1). Behind the Home |
// Server bar's switch (`k2.nav.homeServer`).
//
// One list of the tickets assigned to you on every server you're connected
// to. From the top:
//   1. a note per server that didn't give a list (checking, offline, sign
//      in, no access, needs an update), in the order the servers were saved;
//   2. "Waiting on you" (waiting, needs discussion);
//   3. "Answered" (the agent's turn);
//   4. "Closed" (resolved and dismissed), folded; the first open reads each
//      server's closed ones too.
// Newest `updatedAt` first, a tie by server label. Each card's meta line
// leads with its server's tag when more than one server is in view. An
// offline server's rows stay in place at 60%, under its note.
//
// Opening a ticket shows today's detail, wired to the ticket's OWN server: a
// ticket on the window's server is today's view exactly; one on another
// server runs on that server's Home ticket scope (its sign-in, the Home
// ticket allowlist), so a reply is stored there under your login there and
// wakes its own agent. The window stays where it is.
//
// The presentational pieces (`HomeServerTag`, `HomeTicketsNote`, the section
// heads) stay small and separate, to follow K2 Design's drawings.

import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useStore } from 'zustand'
import { homeTicketScope, scopeForHost, type ServerScope } from '@/kessel/server-scope'
import { homeHostKey } from '@/lib/host-key'
import { PRODUCT_NAME } from '@/lib/brand'
import { useConnectHostStore } from '@/stores/connect-host'
import { NavTile } from '@/components/Layout/NavTile'
import { Button, ScrollEdgeFrame, SearchField, Surface, TILE_FOOT_CLIP } from '@/components/ui'
import { PROJECT_BAR_ROW_HEIGHT } from '@/components/Projects/project-bar-height'
import { ProjectStateCard } from '@/components/Projects/StateCard'
import { roomFailureActions } from '@/components/Home/room/RoomFailure'
import { MachineChip } from '@/components/Home/MachineChip'
import type { RowReach } from '@/lib/home-agent-status'
import {
  agoText,
  mergeHomeTickets,
  showServerTags,
  type HomeServerState,
  type HomeTicketRow,
  type HomeTicketServer,
} from '@/lib/home-tickets'
import { homeTicketsEngine, useHomeTicketsHold } from '@/stores/home-tickets-instance'
import { filterBySearch } from './feedback-api'
import { FeedbackCard, SectionHeader } from './TicketCard'
import { FeedbackItemView } from './FeedbackItemView'
import { TicketScopeProvider } from './ticket-scope'
import { TicketClockContext, TicketNow, useTicketClock } from './ticket-clock'
import { ticketListKeyTarget } from './TicketListBody'
import { useKeptPageHidden } from '@/contexts/KeptPageContext'
import { shortBox } from '@/lib/short-box'

/** The scope a Home ticket runs on: its server's Home ticket scope, pinned
 *  to that server by host key (`scopeForHost`), for every row, the window's
 *  own server's included. Never the window's live scope: a click between a
 *  window switch and the next render must not send one server's ticket id
 *  to another. */
export function homeRowScope(hostKey: string): ServerScope {
  return homeTicketScope(scopeForHost(hostKey))
}

/** A server's reach for its tag's light. */
export function serverReach(state: HomeServerState | undefined): RowReach {
  if (state === 'offline') return 'off'
  if (state === 'live') return 'ok'
  return 'wait'
}

/** The server tag: Home's machine chip with the server's light. */
export function HomeServerTag({ label, state }: { label: string; state: HomeServerState | undefined }): React.JSX.Element {
  return (
    <span data-home-server-tag="" data-server-state={state} className="inline-flex flex-shrink-0 [&_[data-machine-chip]]:text-[var(--color-text-secondary)]">
      <MachineChip place={label} reach={serverReach(state)} />
    </span>
  )
}

export interface HomeTicketsNoteText {
  /** The bold lead, then the rest of the sentence. */
  lead: string
  rest: string
  hint?: string
  action: 'retry' | 'sign-in' | null
}

/** What a server that gave no (current) list says (K2 Design §1.3). Null:
 *  no note (live, or a later read in flight with rows shown). */
export function homeTicketsNote(s: HomeTicketServer, now: number): HomeTicketsNoteText | null {
  switch (s.state) {
    case 'checking':
      return s.fetchedAt === null ? { lead: `Checking ${s.label}…`, rest: '', action: null } : null
    case 'offline':
      return {
        lead: `${s.label} didn’t answer.`,
        rest: s.fetchedAt !== null ? ` Showing its tickets as of ${agoText(now - s.fetchedAt)}.` : '',
        action: 'retry',
      }
    case 'sign-in':
      return { lead: `Sign in to ${s.label}`, rest: ' to see its tickets.', action: 'sign-in' }
    case 'no-access':
      return { lead: '', rest: `Your login on ${s.label} can’t see tickets.`, action: null }
    case 'update-needed':
      return { lead: `Update ${s.label}`, rest: ' to see its tickets.', hint: `It runs an older ${PRODUCT_NAME}.`, action: null }
    default:
      return null
  }
}

export function HomeTicketsNote({ server, now }: { server: HomeTicketServer; now: number }): React.JSX.Element | null {
  const note = homeTicketsNote(server, now)
  const [busy, setBusy] = useState(false)
  if (!note) return null
  return (
    <Surface
      ref={shortBox}
      role="status"
      role2="elevated"
      material="raised"
      chamfer
      data-home-tickets-note=""
      data-server-state={server.state}
      className="flex min-h-9 items-center gap-2 px-2.5 py-1.5 type-hint text-[var(--color-text-secondary)] border border-[var(--color-border)] !bg-transparent"
      title={server.detail ?? undefined}
    >
      <HomeServerTag label={server.label} state={server.state} />
      <span className="flex-1 min-w-0">
        {note.lead && <strong className="font-semibold">{note.lead}</strong>}
        {note.rest}
        {note.hint && <span className="block text-[var(--color-text-muted)]">{note.hint}</span>}
      </span>
      {note.action === 'retry' && (
        <Button
          variant="quiet"
          size="sm"
          aria-label={`Retry ${server.label}`}
          disabled={busy}
          onClick={() => {
            setBusy(true)
            void homeTicketsEngine()
              .refresh(server.hostKey)
              .finally(() => setBusy(false))
          }}
        >
          {busy ? 'Retrying…' : '⟳ Retry'}
        </Button>
      )}
      {note.action === 'sign-in' && (
        <Button
          variant="quiet"
          size="sm"
          data-testid="home-tickets-sign-in"
          aria-label={`Sign in to ${server.label}`}
          onClick={() => roomFailureActions(server.hostKey).signIn()}
        >
          Sign in
        </Button>
      )}
    </Surface>
  )
}

/** The empty state's words: the servers by name, or "any of your servers"
 *  from four up. */
export function homeTicketsEmptyLine(labels: readonly string[]): string {
  if (labels.length >= 4 || labels.length === 0) return 'When an agent on any of your servers assigns you a ticket, it shows up here.'
  const names = labels.length === 1 ? labels[0] : `${labels.slice(0, -1).join(', ')} or ${labels[labels.length - 1]}`
  return `When an agent on ${names} assigns you a ticket, it shows up here.`
}

export function HomeTicketsView(): React.JSX.Element {
  const pageHidden = useKeptPageHidden()
  useHomeTicketsHold('page', !pageHidden)
  const engine = homeTicketsEngine()
  const servers = useStore(engine.store, (s) => s.servers)
  const order = useStore(engine.store, (s) => s.order)
  const revision = useStore(engine.store, (s) => s.revision)
  const activeHost = useConnectHostStore((s) => s.activeHost)
  const windowKey = homeHostKey(activeHost)
  const clock = useTicketClock(pageHidden)
  const [selected, setSelected] = useState<string | null>(null)
  const [search, setSearch] = useState('')
  const [closedOpen, setClosedOpen] = useState(false)
  const listRef = useRef<HTMLDivElement>(null)

  const groups = useMemo(() => mergeHomeTickets(servers, order), [servers, order])
  const searched = useMemo(
    () => ({
      waiting: filterBySearch(groups.waiting, search),
      answered: filterBySearch(groups.answered, search),
      closed: filterBySearch(groups.closed, search),
    }),
    [groups, search],
  )
  const tags = useMemo(() => showServerTags(servers), [servers])
  const visible = useMemo(
    () => [...searched.waiting, ...searched.answered, ...(closedOpen ? searched.closed : [])],
    [searched, closedOpen],
  )
  const all = useMemo(() => [...groups.waiting, ...groups.answered, ...groups.closed], [groups])
  const selectedRow = useMemo(() => all.find((r) => r.rowKey === selected) ?? null, [all, selected])
  const inView = order.filter((k) => servers[k] && servers[k].state !== 'removed' && servers[k].state !== 'same-as')
  const answeredAll = inView.length > 0 && inView.every((k) => servers[k].state !== 'checking')
  const shownCount = searched.waiting.length + searched.answered.length
  const now = Date.now()

  // Opening Closed reads each server's closed tickets too; folding it again
  // goes back to the open ones only (no all-tickets reads while folded).
  useEffect(() => {
    void engine.setShowClosed(closedOpen)
  }, [closedOpen, engine])

  const onMutated = useCallback((): void => {
    void engine.refresh()
  }, [engine])

  // ↑/↓, Home/End move between cards (and open them); Enter opens.
  const keyRows = useMemo(() => visible.map((r) => ({ ...r, id: r.rowKey })), [visible])
  const onListKey = (e: React.KeyboardEvent<HTMLDivElement>): void => {
    const card = (e.target as HTMLElement).closest<HTMLElement>('[data-home-ticket-row]')
    const key = card?.dataset.homeTicketRow
    if (!key || e.metaKey || e.ctrlKey || e.altKey) return
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault()
      setSelected(key)
      return
    }
    const next = ticketListKeyTarget(keyRows, key, e.key)
    if (!next) return
    e.preventDefault()
    setSelected(next)
    listRef.current?.querySelector<HTMLElement>(`[data-home-ticket-row="${CSS.escape(next)}"] [role="option"]`)?.focus()
  }

  const tabStop = selectedRow && visible.some((r) => r.rowKey === selectedRow.rowKey) ? selectedRow.rowKey : visible[0]?.rowKey

  const card = (row: HomeTicketRow): React.JSX.Element => {
    const scope = homeRowScope(row.hostKey)
    const server = servers[row.hostKey]
    const dim = server?.state === 'offline'
    const body = (
      <div
        key={row.rowKey}
        data-home-ticket-row={row.rowKey}
        data-dimmed={dim ? '' : undefined}
        className={dim ? 'opacity-60' : undefined}
        aria-label={`${row.title}. ${row.agentName}, on ${row.serverLabel}${dim && server?.fetchedAt != null ? `, as of ${agoText(now - server.fetchedAt)}` : ''}.`}
      >
        <FeedbackCard
          row={row}
          selected={row.rowKey === selected}
          tabStop={row.rowKey === tabStop}
          onSelect={() => setSelected(row.rowKey)}
          onMutated={onMutated}
          homeMeta={{ tag: tags ? <HomeServerTag label={row.serverLabel} state={server?.state} /> : null, agent: row.agentName }}
        />
      </div>
    )
    return (
      <TicketScopeProvider key={row.rowKey} scope={scope}>
        {body}
      </TicketScopeProvider>
    )
  }

  const notes = order.map((k) => servers[k]).filter((s): s is HomeTicketServer => !!s && homeTicketsNote(s, now) !== null)
  const selectedScope = selectedRow ? homeRowScope(selectedRow.hostKey) : null
  const selectedServer = selectedRow ? servers[selectedRow.hostKey] : undefined
  const nothing = answeredAll && all.length === 0

  return (
    <TicketClockContext.Provider value={clock}>
      <div className="relative flex-1 min-h-0 min-w-0 flex gap-[var(--gap-pane)]" data-testid="home-tickets">
        <NavTile data-testid="home-tickets-list" className="flex flex-col min-h-0" style={{ width: 400 }}>
          <div
            className="flex items-center gap-2 pl-3 pr-2 flex-shrink-0 border-b border-[var(--color-border)]"
            style={{ height: PROJECT_BAR_ROW_HEIGHT }}
          >
            <span className="type-heading text-[var(--color-text-primary)]">Assigned to you</span>
            <span data-testid="home-tickets-count" className="type-badge tabular-nums px-1.5 rounded-[var(--radius-pill)] bg-[var(--color-wash-2)]">
              {shownCount}
            </span>
          </div>
          <div className="flex items-center px-2 pt-2 pb-1 flex-shrink-0">
            <SearchField
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="Search tickets…"
              aria-label="Search tickets"
              className="flex-1 min-w-0"
            />
          </div>
          <ScrollEdgeFrame
            className={`flex-1 min-h-0 ${TILE_FOOT_CLIP}`}
            scrollClassName="overflow-y-auto overflow-x-hidden px-2 pb-2"
            tint="var(--tile-fill, var(--color-bg-surface))"
            heavy
            blur={false}
            testId="home-tickets-scroll"
          >
            <div className="flex flex-col gap-1.5 pt-1">
              {notes.map((s) => (
                <HomeTicketsNote key={s.hostKey} server={s} now={now} />
              ))}
              {nothing ? (
                <ProjectStateCard kind="empty" title="Nothing is assigned to you" testId="home-tickets-empty">
                  {homeTicketsEmptyLine(inView.map((k) => servers[k].label))}
                </ProjectStateCard>
              ) : (
                <div
                  ref={listRef}
                  role="listbox"
                  aria-label={`Tickets assigned to you, on ${inView.length} ${inView.length === 1 ? 'server' : 'servers'}`}
                  className="flex flex-col gap-1.5"
                  onKeyDown={onListKey}
                >
                  {searched.waiting.length > 0 && (
                    <div role="group" aria-label="Waiting on you" data-home-tickets-group="waiting" className="flex flex-col gap-1.5">
                      <SectionHeader label="Waiting on you" count={searched.waiting.length} />
                      {searched.waiting.map(card)}
                    </div>
                  )}
                  {searched.answered.length > 0 && (
                    <div role="group" aria-label="Answered" data-home-tickets-group="answered" className="flex flex-col gap-1.5">
                      <SectionHeader label="Answered" count={searched.answered.length} />
                      {searched.answered.map(card)}
                    </div>
                  )}
                  <div role="group" aria-label="Closed" data-home-tickets-group="closed" className="flex flex-col gap-1.5">
                    <SectionHeader
                      label="Closed"
                      count={searched.closed.length}
                      expanded={closedOpen}
                      onToggle={() => setClosedOpen((v) => !v)}
                    />
                    {closedOpen &&
                      (searched.closed.length > 0 ? (
                        searched.closed.map(card)
                      ) : (
                        <p className="px-1 type-hint text-[var(--color-text-muted)]">Resolved and dismissed tickets show here.</p>
                      ))}
                  </div>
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
                // The cues (tag, "Answer … on <server>") only for another
                // server than the window's.
                return (
                  <TicketScopeProvider
                    scope={selectedScope as ServerScope}
                    cue={
                      selectedRow.hostKey === windowKey
                        ? null
                        : { label: selectedRow.serverLabel, reach: serverReach(selectedServer?.state) }
                    }
                  >
                    {view}
                  </TicketScopeProvider>
                )
              }}
            </TicketNow>
          ) : (
            <Surface
              role2="solid"
              material="tile"
              bordered={false}
              className="flex-1 flex flex-col items-center justify-center gap-3 text-center px-6 min-w-0"
            >
              <p data-testid="home-tickets-middle" className="type-row text-[var(--color-text-secondary)] max-w-[40ch] text-balance">
                {all.length > 0 ? 'Pick a ticket to read its report and answer the agent.' : 'When an agent asks you something, its report opens here.'}
              </p>
            </Surface>
          )}
        </div>
      </div>
    </TicketClockContext.Provider>
  )
}
