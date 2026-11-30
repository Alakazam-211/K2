// Settings → Logs → Compliance → SOC 2 report card. Areas → groups →
// checks → items, with the status at one fixed column at every depth, one
// filter row, the last-run line and Run checks.
// The card is the daemon's truth, held in memory only; this page
// renders it and sends two gestures (run the checks, turn collection on).

import React, { useCallback, useEffect, useId, useMemo, useState } from 'react'
import { Button, Callout, Segmented, Surface, floatMaterial } from '@/components/ui'
import { ComplianceStatusGlyph, COMPLIANCE_STATUS_TEXT_COLOR } from '@/components/AgentStatus/ComplianceStatusGlyphs'
import { formatRelativeTime } from '@/lib/format-relative-time'
import { useConnectHostStore } from '@/stores/connect-host'
import { SETTING_LIST_ROW_HOVER, SETTING_ROW_HINT, SettingsLoadState } from '../../controls/SettingControls'
import { localWhen } from '../../shared/local-time'
import type { ComplianceCard, ComplianceCheck, ComplianceClient, ComplianceItem, ComplianceStatus } from './compliance-api'
import {
  COMPLIANCE_BANNER,
  COMPLIANCE_OFF_COPY,
  COMPLIANCE_OFF_WHO,
  ERROR_COPY,
  ERROR_TITLE,
  EVIDENCE_BUTTON,
  FILTER_ALL,
  FILTER_GAPS,
  FILTER_UNKNOWN,
  FORBIDDEN_COPY,
  FORBIDDEN_TITLE,
  LOADING_COPY,
  LOADING_TITLE,
  MEMBER_HEADER,
  MEMBER_NO_AGENTS,
  MEMBER_NO_AGENTS_TITLE,
  NEVER_RUN_COPY,
  NEVER_RUN_TITLE,
  NO_MATCH_COPY,
  NOT_SAVED_NOTE,
  OLD_SERVER_COPY,
  OLD_SERVER_TITLE,
  REPORT_CARD_TREE_LABEL,
  RUN_CHECKS,
  RUN_REFUSED,
  SHOW_LABEL,
  STATUS_MEANING,
  TRY_AGAIN,
  TURN_ON_LABEL,
  TURNING_ON_LABEL,
  UNREACHABLE_COPY,
  UNREACHABLE_TITLE,
  checkingText,
  collectorsFailedText,
  lastRunText,
  ownerLabelText,
  passCountText,
  readinessHeading,
} from './compliance-copy'
import {
  cardView,
  collectionOff,
  countStatuses,
  failedCollectors,
  filterAreas,
  ownerColumnShown,
  resultsNotSaved,
  rowName,
  runProgress,
  type AreaView,
  type CardFilter,
  type ComplianceFilter,
} from './compliance-model'
import { complianceHref, parseComplianceHref, useComplianceLocation } from './compliance-location'
import { EvidenceDrawer, type EvidenceTarget } from './EvidenceDrawer'
import { FixLine } from './FixLine'

/** The disclosure chevron's slot before every title (an empty slot on a
 *  row that doesn't open), so titles at one depth start at one x. */
const CHEVRON_SLOT = 'inline-block w-3 flex-none text-center'

/** Each depth indents its title by the chevron slot and its gap (4.5 steps
 *  of the spacing scale), so a child's title starts under its parent's
 *  title text at every density. The row sets `--k2-depth`; only the title
 *  cell moves, so the status column stays at one x at every depth. */
export const DEPTH_INDENT = 'pl-[calc(var(--spacing)*4.5*var(--k2-depth,0))]'

/** The row grid: title · status · reason · [owner] · evidence. Every row,
 *  at every depth, uses this template, so the status column lines up.
 *  The title takes a share of the row (--k2-title-share, set on the line)
 *  between 9rem and 18rem. The share is a percentage of the row, and every
 *  row is the card's width, so the status x never depends on what a row
 *  holds. The reason takes the rest; the evidence column is `auto`, so a
 *  row without an Evidence button gives that room to its reason. */
export function rowColumns(ownerShown: boolean): string {
  return `clamp(9rem,var(--k2-title-share),18rem) 6.5rem minmax(0,1fr)${ownerShown ? ' 5.5rem' : ''} auto`
}

/** The line carries its template in a custom property the grid reads. */
export const ROW_COLUMNS_VAR = '--k2-row-columns'
const ROW_GRID = 'grid-cols-[var(--k2-row-columns)]'

/** Where each cell sits. Every cell names its column, so a reason that
 *  drops to its own line leaves the others where they are. */
const CELL_TITLE = 'col-start-1 row-start-1'
const CELL_STATUS = 'col-start-2 row-start-1'
const CELL_OWNER = 'col-start-4 row-start-1'
const CELL_EVIDENCE = 'col-end-[-1] row-start-1'

type Width = 'plain' | 'owner'

/** On a narrow card (under 44rem, or 52rem with the owner column) the
 *  title takes half the row instead of under a third, and the reason drops
 *  to its own line under the title rather than wrap in a sliver. */
export const TITLE_SHARE: Record<Width, string> = {
  plain: '[--k2-title-share:30%] @max-[44rem]/tree:[--k2-title-share:50%]',
  owner: '[--k2-title-share:30%] @max-[52rem]/tree:[--k2-title-share:50%]',
}

/** The reason beside the status on a wide card; on a narrow one, on its
 *  own line at the title's text x (the depth indent plus the chevron slot
 *  and its gap, which is one more depth step). */
export const REASON_CELL: Record<Width, string> = {
  plain:
    'col-start-3 row-start-1 @max-[44rem]/tree:col-start-1 @max-[44rem]/tree:col-end-[-1] @max-[44rem]/tree:row-start-2 @max-[44rem]/tree:mt-0.5 @max-[44rem]/tree:pl-[calc(var(--spacing)*4.5*(var(--k2-depth,0)+1))]',
  owner:
    'col-start-3 row-start-1 @max-[52rem]/tree:col-start-1 @max-[52rem]/tree:col-end-[-1] @max-[52rem]/tree:row-start-2 @max-[52rem]/tree:mt-0.5 @max-[52rem]/tree:pl-[calc(var(--spacing)*4.5*(var(--k2-depth,0)+1))]',
}

/** A row with no Evidence button (and no owner column): the reason runs on
 *  into the empty evidence track and its gap, so that column costs it
 *  nothing. */
export const REASON_TO_END = 'col-end-[-1]'

/** Every list of rows: the shared Settings list hairline between lines. A
 *  nested list also draws one above itself, under the line that opened it. */
export const ROW_LIST = 'divide-y divide-[var(--color-border)]'
const NESTED_ROW_LIST = `${ROW_LIST} border-t border-[var(--color-border)]`

/** An unboxed text link inside a hint line: the Settings link idiom, in
 *  the error ink, with the shared focus ring. */
const ERROR_LINK =
  'relative px-0.5 -mx-0.5 underline underline-offset-2 text-[var(--color-status-error-soft)] hover:text-[var(--color-text-primary)] no-drag cursor-pointer outline-none'

/** While a run is going the card is read again this often. */
const RUN_POLL_MS = 2000

type View =
  | { kind: 'loading' }
  | { kind: 'card'; card: ComplianceCard }
  | { kind: 'not-found' }
  | { kind: 'forbidden' }
  | { kind: 'unreachable'; message: string }
  | { kind: 'error'; message: string }

function ageText(iso: string | null | undefined, now: number): string {
  const t = iso ? Date.parse(iso) : NaN
  return formatRelativeTime(Number.isNaN(t) ? null : Math.floor(t / 1000), Math.floor(now / 1000))
}

// ── Status cell ──────────────────────────────────────────────────────────

/** Shape and word, focusable, on the word's baseline (the shape centres on
 *  the word's line), so both sit on the row's text line. With the status's
 *  meaning in the Segmented tooltip pattern (role="tooltip",
 *  floatMaterial('popover'), aria-describedby), shown on hover and on
 *  keyboard focus. The tip opens on the status's right, over the reason
 *  column, so the title column never pushes it past the card's cut edge.
 *  Opens the evidence. */
function StatusCell({ status, onOpen }: { status: ComplianceStatus; onOpen: () => void }): React.JSX.Element {
  const tipId = useId()
  const [tip, setTip] = useState(false)
  return (
    <span className="k2-segmented-off-wrap">
      <button
        type="button"
        data-compliance-status={status}
        data-k2-focus=""
        aria-describedby={tipId}
        onMouseEnter={() => setTip(true)}
        onMouseLeave={() => setTip(false)}
        onFocus={() => setTip(true)}
        onBlur={() => setTip(false)}
        onClick={(e) => {
          e.stopPropagation()
          onOpen()
        }}
        className="inline-flex items-baseline gap-1.5 no-drag cursor-pointer outline-none"
        style={{ color: COMPLIANCE_STATUS_TEXT_COLOR[status] }}
      >
        {/* The shape in the status colour (3:1 is enough for a shape); the
            word in the same hue's readable -soft ink. */}
        <ComplianceStatusGlyph status={status} />
        <span data-status-word="" className="type-row" style={{ color: COMPLIANCE_STATUS_TEXT_COLOR[status] }}>
          {status}
        </span>
      </button>
      <span id={tipId} role="tooltip" hidden={!tip} className="k2-segment-tip" data-tip-side="end" {...floatMaterial('popover')}>
        {STATUS_MEANING[status]}
      </span>
    </span>
  )
}

// ── Rows ─────────────────────────────────────────────────────────────────

type RowKind = 'area' | 'group' | 'check' | 'item'

/** Title ink by depth: an area is the name of a thing, a group a quiet
 *  label, a check a row, and an item one step quieter than its check. */
const TITLE_CLASS: Record<RowKind, string> = {
  area: 'type-name text-[var(--color-text-primary)]',
  group: 'type-hint text-[var(--color-text-secondary)]',
  check: 'type-row text-[var(--color-text-primary)]',
  item: 'type-row text-[var(--color-text-secondary)]',
}

interface RowProps {
  kind: RowKind
  depth: number
  title: string
  status?: ComplianceStatus
  reason?: string
  owner?: string
  ownerShown: boolean
  open?: boolean
  onToggle?: () => void
  onStatus?: () => void
  onEvidence?: () => void
  testId?: string
  children?: React.ReactNode
}

/** One line of the card at any depth. A line that opens has a real
 *  disclosure button (the title, with the Settings chevron) carrying
 *  aria-expanded; the whole line also answers the pointer, with the shared
 *  row hover. The status and Evidence buttons sit beside it, never inside. */
function Row({
  kind,
  depth,
  title,
  status,
  reason = '',
  owner,
  ownerShown,
  open = false,
  onToggle,
  onStatus,
  onEvidence,
  testId,
  children,
}: RowProps): React.JSX.Element {
  const name = status ? rowName(title, status, reason) : title
  const groupId = useId()
  const chevron = (
    <span
      aria-hidden="true"
      className={`${CHEVRON_SLOT} type-row text-[var(--color-text-muted)] group-hover:text-[var(--color-text-primary)] transition-transform ${open ? 'rotate-90' : ''}`}
    >
      {onToggle ? '›' : ''}
    </span>
  )
  const label = <span className={`min-w-0 break-words ${TITLE_CLASS[kind]}`}>{title}</span>
  const width: Width = ownerShown ? 'owner' : 'plain'
  const depthVar = { '--k2-depth': depth } as React.CSSProperties
  return (
    <li aria-label={name} data-compliance-row={kind} data-depth={depth} data-testid={testId}>
      {/* Every cell on the first line's baseline: the title, the status word
          and the reason's first line read as one line of text. */}
      <div
        data-row-line=""
        onClick={onToggle}
        className={`group grid ${ROW_GRID} items-baseline gap-x-3 px-4 py-2 ${TITLE_SHARE[width]} ${onToggle ? `cursor-pointer ${SETTING_LIST_ROW_HOVER}` : ''}`}
        style={{ [ROW_COLUMNS_VAR]: rowColumns(ownerShown) } as React.CSSProperties}
      >
        <span data-cell="title" className={`min-w-0 ${CELL_TITLE} ${DEPTH_INDENT}`} style={depthVar}>
          {onToggle ? (
            <button
              type="button"
              data-k2-focus=""
              aria-expanded={open}
              aria-controls={open ? groupId : undefined}
              aria-label={name}
              onClick={(e) => {
                e.stopPropagation()
                onToggle()
              }}
              onKeyDown={(e) => {
                if ((e.key === 'ArrowRight' && !open) || (e.key === 'ArrowLeft' && open)) {
                  e.preventDefault()
                  onToggle()
                }
              }}
              className="max-w-full inline-flex items-baseline gap-1.5 text-left no-drag cursor-pointer outline-none"
            >
              {chevron}
              {label}
            </button>
          ) : (
            <span className="flex items-baseline gap-1.5">
              {chevron}
              {label}
            </span>
          )}
        </span>
        <span data-cell="status" className={`min-w-0 ${CELL_STATUS}`}>
          {status && onStatus ? <StatusCell status={status} onOpen={onStatus} /> : null}
        </span>
        <span
          data-cell="reason"
          className={`min-w-0 empty:hidden type-hint text-[var(--color-text-secondary)] break-words ${REASON_CELL[width]} ${
            onEvidence || ownerShown ? '' : REASON_TO_END
          }`}
          style={depthVar}
        >
          {reason}
        </span>
        {ownerShown ? (
          <span data-cell="owner" className={`min-w-0 type-hint text-[var(--color-text-secondary)] break-words ${CELL_OWNER}`}>
            {owner ? ownerLabelText(owner) : ''}
          </span>
        ) : null}
        {onEvidence ? (
          <span data-cell="evidence" className={`flex justify-end ${CELL_EVIDENCE}`}>
            <Button
              variant="quiet"
              className="flex-shrink-0"
              onClick={(e) => {
                e.stopPropagation()
                onEvidence()
              }}
            >
              {EVIDENCE_BUTTON}
            </Button>
          </span>
        ) : null}
      </div>
      {open && children ? (
        <ul role="list" id={groupId} className={NESTED_ROW_LIST}>
          {children}
        </ul>
      ) : null}
    </li>
  )
}

// ── The card ─────────────────────────────────────────────────────────────

export function ReportCard({ client }: { client: ComplianceClient }): React.JSX.Element {
  const hostKey = useConnectHostStore((s) => (s.activeHost === 'local' ? 'local' : s.activeHost.id))
  const href = useComplianceLocation((s) => s.href)
  const go = useComplianceLocation((s) => s.go)
  const location = useMemo(() => parseComplianceHref(href), [href])
  const [view, setView] = useState<View>({ kind: 'loading' })
  const [nonce, setNonce] = useState(0)
  const [onDemand, setOnDemand] = useState<ComplianceCard | null>(null)
  const [starting, setStarting] = useState(false)
  const [turningOn, setTurningOn] = useState(false)
  const [actionError, setActionError] = useState<string | null>(null)
  const [toggled, setToggled] = useState<ReadonlySet<string>>(new Set())
  const [drawer, setDrawer] = useState<EvidenceTarget | null>(null)
  const [now, setNow] = useState(() => client.now())

  // Read the card: on open, on a host switch, after a gesture.
  useEffect(() => {
    const ac = new AbortController()
    void (async () => {
      const res = await client.getCard({ signal: ac.signal }).catch((err: unknown) => {
        if (ac.signal.aborted) return null
        throw err
      })
      if (!res || ac.signal.aborted) return
      setNow(client.now())
      if (res.kind === 'ok') setView({ kind: 'card', card: res.value })
      else if (res.kind === 'not-found') setView({ kind: 'not-found' })
      else if (res.kind === 'forbidden') setView({ kind: 'forbidden' })
      // A card from before can't stand in for the current one.
      else if (res.kind === 'unreachable') setView({ kind: 'unreachable', message: res.message })
      else setView({ kind: 'error', message: res.message })
    })()
    return () => ac.abort()
  }, [client, hostKey, nonce])

  const liveCard = view.kind === 'card' ? view.card : null
  // While collection is off, an on-demand run's results stand in for the
  // card until the page closes; they were never saved.
  const card = collectionOff(liveCard) && onDemand ? onDemand : liveCard
  const progress = runProgress(card)

  // A run in progress: read the card again until it finishes.
  const running = progress !== null
  useEffect(() => {
    if (!running) return
    const t = setTimeout(() => setNonce((n) => n + 1), RUN_POLL_MS)
    return () => clearTimeout(t)
  }, [running, liveCard])

  // A new location (a filter, the home chip) starts from its own opening.
  useEffect(() => {
    setToggled(new Set())
  }, [href])

  const reload = useCallback(() => setNonce((n) => n + 1), [])

  const areas = useMemo(() => (card ? cardView(card, now) : []), [card, now])
  const counts = useMemo(() => countStatuses(areas), [areas])
  const failed = useMemo(() => failedCollectors(card), [card])
  const filter: CardFilter = location.collectors ? { kind: 'collector', collectors: location.collectors } : { kind: 'status', status: location.filter }
  const filtered = filter.kind === 'collector' || filter.status !== 'all'
  const shown = filterAreas(areas, filter)
  const ownerShown = card ? ownerColumnShown(card) : false
  const role = card?.viewer.role ?? null
  const elevated = role === 'owner' || role === 'admin'
  const off = collectionOff(liveCard)

  // Areas and groups open on their own under a filter, so what matches shows.
  const isOpen = (key: string, auto: boolean): boolean => (filtered && auto) !== toggled.has(key)
  const toggle = (key: string): void =>
    setToggled((prev) => {
      const next = new Set(prev)
      if (next.has(key)) next.delete(key)
      else next.add(key)
      return next
    })

  const runChecks = async (): Promise<void> => {
    setActionError(null)
    setStarting(true)
    try {
      const res = await client.run(off ? { persist: false } : undefined)
      if (res.kind !== 'ok') {
        setActionError(res.kind === 'not-found' ? RUN_REFUSED : `${RUN_REFUSED} ${'message' in res ? res.message : ''}`.trim())
        return
      }
      if (off && res.value.card) {
        setNow(client.now())
        setOnDemand(res.value.card)
      } else {
        reload()
      }
    } finally {
      setStarting(false)
    }
  }

  const turnOn = async (): Promise<void> => {
    setActionError(null)
    setTurningOn(true)
    try {
      const res = await client.setEnabled(true)
      if (res.kind !== 'ok') {
        setActionError('message' in res ? res.message : RUN_REFUSED)
        return
      }
      setOnDemand(null)
      reload()
    } finally {
      setTurningOn(false)
    }
  }

  const setFilter = (next: ComplianceFilter): void => go(complianceHref({ filter: next, collectors: null }))

  const openEvidence = (check: ComplianceCheck, item?: ComplianceItem): void =>
    setDrawer({ evidenceId: item?.evidenceId ?? check.evidenceId, check, item: item ?? null })

  const banner = (
    <Callout tone="info" role="note" data-testid="compliance-banner" className="type-row">
      {COMPLIANCE_BANNER}
    </Callout>
  )

  if (view.kind !== 'card' || !card) {
    const state =
      view.kind === 'loading' ? (
        <SettingsLoadState kind="loading" title={LOADING_TITLE} testId="compliance-loading">
          {LOADING_COPY}
        </SettingsLoadState>
      ) : view.kind === 'not-found' ? (
        <SettingsLoadState kind="empty" title={OLD_SERVER_TITLE} testId="compliance-old-server">
          {OLD_SERVER_COPY}
        </SettingsLoadState>
      ) : view.kind === 'forbidden' ? (
        <SettingsLoadState kind="empty" title={FORBIDDEN_TITLE} testId="compliance-forbidden">
          {FORBIDDEN_COPY}
        </SettingsLoadState>
      ) : view.kind === 'unreachable' ? (
        <SettingsLoadState kind="error" title={UNREACHABLE_TITLE} detail={view.message} action={<Button onClick={reload}>{TRY_AGAIN}</Button>} testId="compliance-unreachable">
          {UNREACHABLE_COPY}
        </SettingsLoadState>
      ) : (
        <SettingsLoadState kind="error" title={ERROR_TITLE} detail={view.kind === 'error' ? view.message : null} action={<Button onClick={reload}>{TRY_AGAIN}</Button>} testId="compliance-error">
          {ERROR_COPY}
        </SettingsLoadState>
      )
    return (
      <div className="space-y-4" data-testid="compliance-report-card">
        {banner}
        {state}
      </div>
    )
  }

  const run = card.lastRun
  const neverRun = run === null
  const member = role === 'member' || role === 'agent'
  const runLabel = progress ? checkingText(progress.done, progress.total) : starting ? checkingText(0, null) : RUN_CHECKS
  const runButton = elevated ? (
    <Button className="flex-shrink-0" onClick={() => void runChecks()} disabled={!!progress || starting} data-testid="compliance-run">
      {runLabel}
    </Button>
  ) : null

  const renderCheck = (check: ComplianceCheck, depth: number): React.JSX.Element => {
    const key = `check:${check.id}`
    const open = isOpen(key, false)
    const hasMore = check.items.length > 0 || !!check.fix
    return (
      <Row
        key={check.id}
        kind="check"
        depth={depth}
        title={check.title}
        status={check.status}
        reason={check.reason}
        owner={check.ownerLabel}
        ownerShown={ownerShown}
        open={open}
        onToggle={hasMore ? () => toggle(key) : undefined}
        onStatus={() => openEvidence(check)}
        onEvidence={() => openEvidence(check)}
        testId={`compliance-check-${check.id}`}
      >
        {check.items.map((item) => (
          <Row
            key={`${item.subjectKind}:${item.subjectId}`}
            kind="item"
            depth={depth + 1}
            title={item.subjectName}
            status={item.status}
            reason={item.reason}
            ownerShown={ownerShown}
            onStatus={() => openEvidence(check, item)}
          />
        ))}
        {check.status === 'gap' && check.fix ? (
          // Under the check's lines, at its items' title x.
          <li className="px-4 py-2">
            <span className={`block ${DEPTH_INDENT}`} style={{ '--k2-depth': depth + 2 } as React.CSSProperties}>
              <FixLine fix={check.fix} />
            </span>
          </li>
        ) : null}
      </Row>
    )
  }

  const renderArea = (a: AreaView): React.JSX.Element => {
    const key = `area:${a.area}`
    return (
      <Row
        key={a.area}
        kind="area"
        depth={0}
        title={a.title}
        status={a.status}
        reason={a.why}
        ownerShown={ownerShown}
        open={isOpen(key, true)}
        onToggle={() => toggle(key)}
        onStatus={() => {
          const lead = a.checks.find((c) => c.status === a.status) ?? a.checks[0]
          if (lead) openEvidence(lead)
        }}
        testId={`compliance-area-${a.area}`}
      >
        {a.entries.map((e) => {
          if (e.kind === 'check') return renderCheck(e.check, 1)
          const gkey = `group:${a.area}/${e.id}`
          return (
            <Row
              key={gkey}
              kind="group"
              depth={1}
              title={e.title}
              ownerShown={ownerShown}
              open={isOpen(gkey, true)}
              onToggle={() => toggle(gkey)}
            >
              {e.checks.map((c) => renderCheck(c, 2))}
            </Row>
          )
        })}
      </Row>
    )
  }

  return (
    <div className="space-y-4" data-testid="compliance-report-card">
      <h3 className="type-heading text-[var(--color-text-primary)]" data-testid="compliance-heading">
        {/* "as of" only once something has run: before that there's no time
            the card is as of. */}
        {readinessHeading(card.server, neverRun ? null : localWhen(card.asOf))}
      </h3>
      {banner}
      {typeof card.ownerSplitNote === 'string' && card.ownerSplitNote ? (
        <Callout tone="warn" role="status" data-testid="compliance-owner-split-note" className="type-row">
          {card.ownerSplitNote}
        </Callout>
      ) : null}

      {off ? (
        <Callout tone="info" role="status" data-testid="compliance-off" className="type-row flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
          <span className="min-w-0">
            {COMPLIANCE_OFF_COPY}
            {role !== 'owner' ? <span className="block mt-0.5" data-testid="compliance-off-who">{COMPLIANCE_OFF_WHO}</span> : null}
          </span>
          {role === 'owner' || (neverRun && runButton) ? (
            <span className="flex flex-shrink-0 flex-wrap items-center gap-2">
              {neverRun ? runButton : null}
              {role === 'owner' ? (
                <Button variant="accent" className="flex-shrink-0" onClick={() => void turnOn()} disabled={turningOn} data-testid="compliance-turn-on">
                  {turningOn ? TURNING_ON_LABEL : TURN_ON_LABEL}
                </Button>
              ) : null}
            </span>
          ) : null}
        </Callout>
      ) : null}

      {member ? (
        <p className={SETTING_ROW_HINT} data-testid="compliance-member-header">
          {MEMBER_HEADER}
        </p>
      ) : null}

      {resultsNotSaved(card) ? (
        <Callout tone="info" role="status" data-testid="compliance-not-saved" className="type-row">
          {NOT_SAVED_NOTE}
        </Callout>
      ) : null}

      {/* Counts and filters: one row. */}
      {!neverRun && areas.length > 0 ? (
        <div data-k2-line="" className="flex flex-wrap items-center gap-3" data-testid="compliance-filters">
          <Segmented<ComplianceFilter>
            aria-label={SHOW_LABEL}
            value={location.collectors ? null : location.filter}
            onChange={setFilter}
            options={[
              { value: 'all', label: <>{FILTER_ALL} {counts.pass + counts.gap + counts.unknown}</>, buttonProps: { 'data-testid': 'compliance-filter-all' } },
              { value: 'gap', label: <>{FILTER_GAPS} {counts.gap}</>, buttonProps: { 'data-testid': 'compliance-filter-gap' } },
              { value: 'unknown', label: <>{FILTER_UNKNOWN} {counts.unknown}</>, buttonProps: { 'data-testid': 'compliance-filter-unknown' } },
            ]}
          />
          <span className="type-hint text-[var(--color-text-secondary)] tabular-nums" data-testid="compliance-pass-count">
            {passCountText(counts.pass)}
          </span>
        </div>
      ) : null}

      {/* The card's own health row: last run, failures, warnings, Run checks.
          Before the first run there's nothing to report: Run checks sits with
          the empty state (or the off note) instead, and the row only shows
          to carry a refused run's error. */}
      {run || actionError ? (
      <div data-k2-line="" className="flex flex-wrap items-center justify-between gap-3" data-testid="compliance-last-run">
        <p className="type-hint text-[var(--color-text-secondary)] leading-relaxed min-w-0">
          {run ? lastRunText(localWhen(run.finishedAt ?? run.startedAt), ageText(run.finishedAt ?? run.startedAt, now)) : null}
          {run && run.collectorsFailed > 0 ? (
            <>
              {', '}
              <button
                type="button"
                data-testid="compliance-failed-link"
                data-k2-focus=""
                onClick={() => go(complianceHref({ filter: 'all', collectors: failed }))}
                className={ERROR_LINK}
              >
                {collectorsFailedText(run.collectorsFailed)}
              </button>
            </>
          ) : null}
          {run?.warnings?.map((w) => (
            <span key={w} className="block" data-testid="compliance-run-warning">
              {w}
            </span>
          ))}
          {actionError ? (
            <span className="block text-[var(--color-status-error-soft)]" role="alert">
              {actionError}
            </span>
          ) : null}
        </p>
        {run ? runButton : null}
      </div>
      ) : null}

      {neverRun && !off ? (
        <SettingsLoadState kind="empty" title={NEVER_RUN_TITLE} action={runButton} testId="compliance-never-run">
          {NEVER_RUN_COPY}
        </SettingsLoadState>
      ) : null}

      {!neverRun && member && areas.length === 0 ? (
        <SettingsLoadState kind="empty" title={MEMBER_NO_AGENTS_TITLE} testId="compliance-member-no-agents">
          {MEMBER_NO_AGENTS}
        </SettingsLoadState>
      ) : null}

      {areas.length > 0 ? (
        shown.length === 0 ? (
          <SettingsLoadState kind="empty" title={NO_MATCH_COPY} testId="compliance-no-match" />
        ) : (
          <Surface chamfer material="tile">
            {/* The rows measure the tree's width (@container/tree) to know
                when the reason drops under the title. */}
            <ul role="list" aria-label={REPORT_CARD_TREE_LABEL} data-testid="compliance-tree" className={`@container/tree ${ROW_LIST}`}>
              {shown.map(renderArea)}
            </ul>
          </Surface>
        )
      ) : null}

      {drawer ? <EvidenceDrawer client={client} target={drawer} role={role} now={now} onClose={() => setDrawer(null)} /> : null}
    </div>
  )
}
