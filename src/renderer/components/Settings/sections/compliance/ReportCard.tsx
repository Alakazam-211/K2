// Settings → Logs → Compliance → SOC 2 report card (build-k5-report-card-r0-v1
// §7.3, §7.6). Areas → groups → checks → items, with the status at one fixed
// column at every depth, one filter row, the last-run line and Run checks.
// The card is the daemon's truth, held in memory only (§2.8); this page
// renders it and sends two gestures (run the checks, turn collection on).

import React, { useCallback, useEffect, useId, useMemo, useState } from 'react'
import { Button, Callout, Segmented, Surface, floatMaterial } from '@/components/ui'
import { ComplianceStatusGlyph, COMPLIANCE_STATUS_COLOR } from '@/components/AgentStatus/ComplianceStatusGlyphs'
import { formatRelativeTime } from '@/lib/format-relative-time'
import { useConnectHostStore } from '@/stores/connect-host'
import { SETTING_ROW_HINT, SettingsLoadState } from '../../controls/SettingControls'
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
  NEVER_RUN_COPY,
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

/** How far each depth indents its title (px). Only the title cell moves:
 *  the status column stays at one x at every depth (§7.3, T-UI-3). */
export const DEPTH_INDENT_PX = 18

/** The row grid: title · status · reason · [owner] · evidence. Every row,
 *  at every depth, uses this template, so the status column lines up. */
export function rowColumns(ownerShown: boolean): string {
  return `minmax(0,16rem) 6.5rem minmax(0,1fr)${ownerShown ? ' 5.5rem' : ''} 6rem`
}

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

/** Shape and word, focusable, with the §7.2 meaning in the Segmented
 *  tooltip pattern (role="tooltip", floatMaterial('popover'),
 *  aria-describedby), shown on hover and on keyboard focus. Opens the
 *  evidence. */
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
        className="inline-flex items-center gap-1.5 no-drag cursor-pointer outline-none"
        style={{ color: COMPLIANCE_STATUS_COLOR[status] }}
      >
        <ComplianceStatusGlyph status={status} />
        <span data-status-word="" className="type-row" style={{ color: COMPLIANCE_STATUS_COLOR[status] }}>
          {status}
        </span>
      </button>
      <span id={tipId} role="tooltip" hidden={!tip} className="k2-segment-tip" {...floatMaterial('popover')}>
        {STATUS_MEANING[status]}
      </span>
    </span>
  )
}

// ── Rows ─────────────────────────────────────────────────────────────────

interface RowProps {
  kind: 'area' | 'group' | 'check' | 'item'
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

function Row({
  kind,
  depth,
  title,
  status,
  reason = '',
  owner,
  ownerShown,
  open,
  onToggle,
  onStatus,
  onEvidence,
  testId,
  children,
}: RowProps): React.JSX.Element {
  const expandable = onToggle !== undefined
  const name = status ? rowName(title, status, reason) : title
  return (
    <div
      role="treeitem"
      aria-level={depth + 1}
      aria-expanded={expandable ? open : undefined}
      aria-label={name}
      tabIndex={0}
      data-compliance-row={kind}
      data-depth={depth}
      data-testid={testId}
      onKeyDown={(e) => {
        if (e.target !== e.currentTarget || !onToggle) return
        if (e.key === 'Enter' || e.key === ' ' || (e.key === 'ArrowRight' && !open) || (e.key === 'ArrowLeft' && open)) {
          e.preventDefault()
          onToggle()
        }
      }}
      className="outline-none focus-visible:bg-[var(--color-row-hover)]"
    >
      <div
        data-row-line=""
        onClick={onToggle}
        className={`grid items-center gap-x-3 px-4 py-2 ${expandable ? 'cursor-pointer hover:bg-[var(--color-row-hover)]' : ''}`}
        style={{ gridTemplateColumns: rowColumns(ownerShown) }}
      >
        <span data-cell="title" className="min-w-0 flex items-center gap-1.5" style={{ paddingLeft: depth * DEPTH_INDENT_PX }}>
          <span aria-hidden="true" className={`inline-block w-3 type-row text-[var(--color-text-muted)] transition-transform ${open ? 'rotate-90' : ''}`}>
            {expandable ? '›' : ''}
          </span>
          <span className={`truncate ${kind === 'group' ? 'type-hint text-[var(--color-text-secondary)]' : 'type-row text-[var(--color-text-primary)]'}`}>
            {title}
          </span>
        </span>
        <span data-cell="status" className="min-w-0">
          {status && onStatus ? <StatusCell status={status} onOpen={onStatus} /> : null}
        </span>
        <span data-cell="reason" className="min-w-0 type-hint text-[var(--color-text-secondary)] break-words">
          {reason}
        </span>
        {ownerShown ? (
          <span data-cell="owner" className="type-hint text-[var(--color-text-secondary)]">
            {owner ?? ''}
          </span>
        ) : null}
        <span data-cell="evidence" className="flex justify-end">
          {onEvidence ? (
            <Button
              variant="quiet"
              onClick={(e) => {
                e.stopPropagation()
                onEvidence()
              }}
            >
              {EVIDENCE_BUTTON}
            </Button>
          ) : null}
        </span>
      </div>
      {open && children ? <div role="group">{children}</div> : null}
    </div>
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
      // A card from before can't stand in for the current one (§7.6).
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
        {check.status === 'gap' && check.fix ? <FixLine fix={check.fix} indent={(depth + 1) * DEPTH_INDENT_PX} /> : null}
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
      <p className="type-heading text-[var(--color-text-primary)]" data-testid="compliance-heading">
        {readinessHeading(card.server, localWhen(card.asOf))}
      </p>
      {banner}

      {off ? (
        <Callout tone="info" role="status" data-testid="compliance-off" className="type-row flex items-center justify-between gap-4">
          <span className="min-w-0">
            {COMPLIANCE_OFF_COPY}
            {role !== 'owner' ? <span className="block mt-0.5" data-testid="compliance-off-who">{COMPLIANCE_OFF_WHO}</span> : null}
          </span>
          {role === 'owner' ? (
            <Button variant="accent" onClick={() => void turnOn()} disabled={turningOn} data-testid="compliance-turn-on">
              {turningOn ? TURNING_ON_LABEL : TURN_ON_LABEL}
            </Button>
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

      {/* Counts and filters: one row (§7.3). */}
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
          <span className="type-hint text-[var(--color-text-secondary)]" data-testid="compliance-pass-count">
            {passCountText(counts.pass)}
          </span>
        </div>
      ) : null}

      {/* The card's own health row: last run, failures, warnings, Run checks. */}
      <div className="flex flex-wrap items-center justify-between gap-3" data-testid="compliance-last-run">
        <p className="type-hint text-[var(--color-text-secondary)] min-w-0">
          {run ? lastRunText(localWhen(run.finishedAt ?? run.startedAt), ageText(run.finishedAt ?? run.startedAt, now)) : null}
          {run && run.collectorsFailed > 0 ? (
            <>
              {', '}
              <button
                type="button"
                data-testid="compliance-failed-link"
                onClick={() => go(complianceHref({ filter: 'all', collectors: failed }))}
                className="underline text-[var(--color-status-error-text)] no-drag cursor-pointer"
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
            <span className="block text-[var(--color-status-error-text)]" role="alert">
              {actionError}
            </span>
          ) : null}
        </p>
        {elevated ? (
          <Button onClick={() => void runChecks()} disabled={!!progress || starting} data-testid="compliance-run">
            {runLabel}
          </Button>
        ) : null}
      </div>

      {neverRun && !off ? (
        <SettingsLoadState kind="empty" title={NEVER_RUN_COPY} testId="compliance-never-run" />
      ) : null}

      {!neverRun && member && areas.length === 0 ? (
        <SettingsLoadState kind="empty" title={MEMBER_NO_AGENTS} testId="compliance-member-no-agents" />
      ) : null}

      {areas.length > 0 ? (
        shown.length === 0 ? (
          <p className={SETTING_ROW_HINT} data-testid="compliance-no-match">
            {NO_MATCH_COPY}
          </p>
        ) : (
          <Surface chamfer material="tile">
            <div role="tree" aria-label={REPORT_CARD_TREE_LABEL} data-testid="compliance-tree" className="divide-y divide-[var(--color-border)]">
              {shown.map(renderArea)}
            </div>
          </Surface>
        )
      ) : null}

      {drawer ? <EvidenceDrawer client={client} target={drawer} role={role} now={now} onClose={() => setDrawer(null)} /> : null}
    </div>
  )
}
