// Permission card tiers (prd-permission-card-tiers-v1 §8.2): the rows
// Settings draws only while the server lists
// `card-tiers-v1`.
//
//   - GeneralCardsServerRow: "General cards", the first row of "Two kinds
//     of card" on Settings → Access → Permission Cards (owner flips;
//     everyone else sees it read-only).
//   - AgentGeneralCardsRow: "General cards" on an agent's Permissions tab,
//     above "Admin permission cards" (owner or admin): each agent's two
//     toggles (0.46.20, Rosson).
//   - CardAnswerRecord: the card answer record, its All / General / Admin
//     filter and "Check the record" (owner or admin).
//
// Same rules as the rest of the page: read from the daemon, paint a click
// at once, roll back with the server's reason on a refusal.

import React, { useCallback, useEffect, useRef, useState } from 'react'
import {
  SETTING_LIST_ROW_HOVER,
  SETTING_ROW_HINT,
  SETTING_ROW_LABEL,
  SaveError,
  SaveNote,
  SettingSwitchRow,
  SettingsGroup,
  SettingsLoadState,
  useSaveStatus,
} from '../controls/SettingControls'
import { Button, Callout, Segmented, Tag, Toggle } from '@/components/ui'
import { localWhen, localWhenFull } from '../shared/local-time'
import { daemonErrorOf } from '@/lib/daemon-error'
import { useProjectsStore } from '@/stores/projects'
import { PRODUCT_NAME } from '@/lib/brand'
import {
  answeredByLabel,
  cardKindLabel,
  decisionLabel,
  fetchCardAnswers,
  fetchCardsAgents,
  fetchGeneralCardsSetting,
  PERSON_OR_AGENT_ASKERS,
  setAgentGeneralCards,
  setGeneralCardsSetting,
  verifyCardAnswers,
  whereLabel,
  type CardAnswerRow,
  type CardTier,
  type ChainCheck,
} from './card-tiers-api'
import { useTip } from '@/lib/tip'

type Role = 'owner' | 'admin' | 'member'

/** The server's reason for a refusal, in its own words (hint before code). */
function serverReason(err: unknown): string {
  const info = daemonErrorOf(err)
  if (info) return info.hint || info.code
  return err instanceof Error ? err.message : String(err)
}

export const GENERAL_SERVER_LABEL = 'General cards'
export const GENERAL_SERVER_HINT = 'Agents can ask you choices, secrets and similar questions about your own things.'
export const GENERAL_AGENT_LABEL = 'General cards'
export const GENERAL_AGENT_HINT = 'It can ask you choices, secrets and similar questions about your own things.'
export const ADMIN_SERVER_LABEL = 'Admin permission cards'
export const ADMIN_AGENT_LABEL = 'Admin permission cards'
export const ANSWER_RECORD_TITLE = 'Card answer record'

// ── The server's general switch ──────────────────────────────────────

export function GeneralCardsServerRow({ role, nonce }: { role: Role | null; nonce: number }): React.JSX.Element {
  const [on, setOn] = useState<boolean | null>(null)
  const [failed, setFailed] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()
  const canFlip = role === 'owner'

  useEffect(() => {
    let cancelled = false
    fetchGeneralCardsSetting()
      .then((v) => {
        if (cancelled) return
        if (v === null) {
          setFailed('the server sent no "generalCards" setting')
          return
        }
        setOn(v)
        setFailed(null)
      })
      .catch((err) => {
        if (cancelled) return
        console.error('[card-tiers] settings/get failed', err)
        setFailed(serverReason(err))
      })
    return () => {
      cancelled = true
    }
  }, [nonce])

  const flip = async (next: boolean): Promise<void> => {
    if (busy || !canFlip || on === null) return
    const before = on
    setBusy(true)
    save.reset()
    setOn(next)
    try {
      setOn(await setGeneralCardsSetting(next))
      save.saved()
    } catch (err) {
      setOn(before)
      save.failed(new Error(serverReason(err)))
      console.error('[card-tiers] settings/update generalCards failed', err)
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      settingId="permission-cards.general"
      testId="card-tiers-general-server"
      control={
        <>
          <SaveNote state={save.state} />
          <Toggle
            checked={on === true}
            onChange={(v) => void flip(v)}
            disabled={!canFlip || busy || on === null}
            aria-label={GENERAL_SERVER_LABEL}
            title={canFlip ? undefined : 'This server’s owner turns this on or off'}
          />
        </>
      }
    >
      <div className={SETTING_ROW_LABEL}>{GENERAL_SERVER_LABEL}</div>
      <div className={SETTING_ROW_HINT}>{GENERAL_SERVER_HINT}</div>
      {on === false ? (
        <div className={SETTING_ROW_HINT} data-testid="card-tiers-general-server-off">
          Off: agents can&rsquo;t ask their person on a card; they write to them in the Thread instead.
        </div>
      ) : null}
      {failed ? (
        <p role="alert" className="type-hint text-[var(--color-status-error-soft)] mt-1 leading-relaxed max-w-[75ch]" data-testid="card-tiers-general-server-error">
          Couldn&rsquo;t read this switch. The server said: {failed.replace(/[.\s]+$/, '')}.
        </p>
      ) : null}
      <SaveError state={save.state} />
    </SettingSwitchRow>
  )
}

// ── One agent's general switch ───────────────────────────────────────

export function AgentGeneralCardsRow({
  project,
  role,
  nonce,
}: {
  project: { id: string }
  role: Role | null
  nonce: number
}): React.JSX.Element | null {
  const show = role !== 'member'
  const canFlip = role === 'owner' || role === 'admin'
  const [on, setOn] = useState<boolean | null>(null)
  const [serverOn, setServerOn] = useState<boolean | null>(null)
  const [loadError, setLoadError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()

  useEffect(() => {
    if (!show || role === null) return
    let cancelled = false
    fetchCardsAgents(project.id)
      .then(({ agents, generalCards }) => {
        if (cancelled) return
        const mine = agents.find((a) => a.workspace === project.id)
        if (!mine) {
          setLoadError('The server did not list this agent.')
          return
        }
        setOn(mine.general)
        setServerOn(generalCards)
        setLoadError(null)
      })
      .catch((err) => {
        if (cancelled) return
        console.error('[card-tiers] cards/agents failed', err)
        setLoadError(serverReason(err))
      })
    return () => {
      cancelled = true
    }
  }, [show, role, project.id, nonce])

  if (!show) return null

  const toggle = async (): Promise<void> => {
    if (busy || !canFlip || on === null) return
    const before = on
    const next = !on
    setBusy(true)
    save.reset()
    setOn(next)
    try {
      setOn(await setAgentGeneralCards(project.id, next))
      save.saved()
    } catch (err) {
      setOn(before)
      save.failed(new Error(serverReason(err)))
      console.error('[agent-access] general_cards write failed', err)
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      testId="agent-general-cards"
      control={
        <>
          <SaveNote state={save.state} />
          <Toggle
            checked={on === true}
            onChange={() => void toggle()}
            aria-label={GENERAL_AGENT_LABEL}
            disabled={busy || !canFlip || on === null}
            data-settings-id="projects.agents-can-ask-person"
            title={!canFlip ? 'Checking that you are the owner or an admin of this server' : undefined}
          />
        </>
      }
    >
      <div className={SETTING_ROW_LABEL}>{GENERAL_AGENT_LABEL}</div>
      <div className={SETTING_ROW_HINT}>{GENERAL_AGENT_HINT}</div>
      {serverOn === false ? (
        <div className={SETTING_ROW_HINT} data-testid="agent-general-cards-server-off">
          Off for every agent on this server: the owner turned off &ldquo;{GENERAL_SERVER_LABEL}&rdquo; in Settings
          &rarr; Access &rarr; Permission Cards.
        </div>
      ) : null}
      {loadError ? (
        <p role="alert" className="type-hint text-[var(--color-status-error-soft)] mt-1 leading-relaxed max-w-[75ch]" data-testid="agent-general-cards-load-error">
          Couldn&rsquo;t read this switch. The server said: {loadError.replace(/[.\s]+$/, '')}.
        </p>
      ) : null}
      <div data-testid={typeof save.state === 'object' ? 'agent-general-cards-error' : undefined}>
        <SaveError state={save.state} />
      </div>
    </SettingSwitchRow>
  )
}

// ── The card answer record ───────────────────────────────────────────

type TierFilter = 'all' | CardTier

/** A row's tier, as its tag says it: Admin neutral (a kind, not an alarm),
 *  General quieter still, anything newer as the server wrote it. */
function TierTag({ tier }: { tier: string }): React.JSX.Element {
  return (
    <Tag tone={tier === 'admin' ? 'neutral' : 'muted'} data-case="as-written" data-tier={tier} className="ml-2 align-middle">
      {tier === 'admin' ? 'Admin' : tier === 'general' ? 'General' : tier}
    </Tag>
  )
}

/** When a row was answered, as the Logs pages write it ("Nov 10, 5:39 PM"),
 *  with the full stamp on hover. `at` is unix seconds. */
function AnsweredAt({ at }: { at: number }): React.JSX.Element {
  const tip = useTip()
  const ms = Number.isFinite(at) ? at * 1000 : null
  return (
    <time
      dateTime={ms === null ? undefined : new Date(ms).toISOString()}
      title={tip(ms === null ? undefined : localWhenFull(ms))}
      // A slot at least as wide as the longest stamp ("Nov 25, 11:48 AM"),
      // right-aligned, so the row number beside it stays in one column.
      className="type-hint text-[var(--color-text-secondary)] tabular-nums whitespace-nowrap flex-shrink-0 min-w-36 text-right"
    >
      {localWhen(ms)}
    </time>
  )
}

/** The row's place in the record ("#6"): the number Check the record names
 *  when it finds a broken row. Quiet, a reference rather than a heading. */
function RowNumber({ seq }: { seq: number }): React.JSX.Element {
  const tip = useTip()
  return (
    <span
      // Its own fixed slot (room for "#9999"), right-aligned: the numbers
      // line up whatever the time beside them says.
      className="type-hint text-[var(--color-text-muted)] tabular-nums whitespace-nowrap flex-shrink-0 w-12 text-right"
      title={tip(`Row ${seq} of the record`)}
      data-testid="card-answer-row-number"
    >
      #{seq}
    </span>
  )
}

const TIER_FILTERS: readonly { value: TierFilter; label: string }[] = [
  { value: 'all', label: 'All' },
  { value: 'general', label: 'General' },
  { value: 'admin', label: 'Admin' },
]

/** `stale`: a new filter's page is loading; the rows shown are the last
 *  page, dimmed (no flash to the loading state). */
type RowsState = { kind: 'loading' } | { kind: 'ready'; rows: CardAnswerRow[]; stale?: boolean } | { kind: 'error'; message: string }

type CheckState = { kind: 'idle' } | { kind: 'checking' } | { kind: 'done'; check: ChainCheck } | { kind: 'error'; message: string }

/** What "Check the record" found, in one or two plain sentences. */
export function chainCheckText(c: ChainCheck): { tone: 'ok' | 'warn' | 'error'; text: string } {
  const unanchored =
    c.unanchoredRows > 0
      ? ` ${c.unanchoredRows === 1 ? '1 row is' : `${c.unanchoredRows} rows are`} newer than the last vault anchor, so ${c.unanchoredRows === 1 ? 'it is' : 'they are'} self-reported.`
      : ''
  const missing =
    c.missingWrites > 0
      ? ` ${c.missingWrites === 1 ? '1 answer' : `${c.missingWrites} answers`} could not be written to the record.`
      : ''
  switch (c.kind) {
    case 'ok':
      // The links were checked, the vault's anchors weren't (locked, or
      // none written yet): say so, never a plain "checks out".
      if (c.anchors !== 'checked') {
        return {
          tone: 'warn',
          text: `Checked without the vault anchors (${c.anchors === 'none' ? 'none has been saved yet' : 'the vault is locked or off'}): ${c.rows === 1 ? '1 row' : `${c.rows} rows`}, each linked to the one before, all self-reported.${missing}`,
        }
      }
      return {
        tone: c.missingWrites > 0 ? 'warn' : 'ok',
        text: `The record checks out: ${c.rows === 1 ? '1 row' : `${c.rows} rows`}, each linked to the one before.${unanchored}${missing}`,
      }
    case 'broken':
      return { tone: 'error', text: `The record is broken at row ${c.brokenAt ?? '?'}: that row or one before it was changed.${missing}` }
    case 'anchor_mismatch':
      return {
        tone: 'error',
        text: `Row ${c.brokenAt ?? c.lastAnchorSeq ?? '?'} doesn’t match what the vault kept for it: the record was rewritten.${missing}`,
      }
    case 'truncated':
      return { tone: 'error', text: `Rows are missing from the end of the record (the vault kept a later row).${missing}` }
    case 'anchors_broken':
      return { tone: 'error', text: `The vault’s own log fails its check (rows were cut or changed), so the record can’t be checked against it.${missing}` }
    case 'incomplete':
      return { tone: 'warn', text: `Checked ${c.rows} of ${c.total} rows before the time ran out. Check again to go on.` }
    case 'unavailable':
      return { tone: 'warn', text: 'The record can’t be checked right now (the vault is locked or the record can’t be read).' }
  }
}

export function CardAnswerRecord({ nonce }: { nonce: number }): React.JSX.Element {
  const [tier, setTier] = useState<TierFilter>('all')
  const [rows, setRows] = useState<RowsState>({ kind: 'loading' })
  const [check, setCheck] = useState<CheckState>({ kind: 'idle' })
  const projects = useProjectsStore((s) => s.projects)
  const mounted = useRef(true)
  useEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
    }
  }, [])

  const load = useCallback((t: TierFilter): void => {
    setRows((prev) => (prev.kind === 'ready' ? { ...prev, stale: true } : { kind: 'loading' }))
    fetchCardAnswers(t === 'all' ? {} : { tier: t })
      .then((r) => {
        if (mounted.current) setRows({ kind: 'ready', rows: r })
      })
      .catch((err) => {
        if (!mounted.current) return
        console.error('[card-tiers] cards/answers failed', err)
        setRows({ kind: 'error', message: serverReason(err) })
      })
  }, [])

  useEffect(() => load(tier), [tier, nonce, load])

  const runCheck = async (): Promise<void> => {
    setCheck({ kind: 'checking' })
    try {
      const c = await verifyCardAnswers()
      if (mounted.current) setCheck({ kind: 'done', check: c })
    } catch (err) {
      console.error('[card-tiers] cards/answers/verify failed', err)
      if (mounted.current) setCheck({ kind: 'error', message: serverReason(err) })
    }
  }

  const agentName = (r: CardAnswerRow): string => {
    if (!PERSON_OR_AGENT_ASKERS.has(r.askedByKind)) return PRODUCT_NAME
    if (!r.askedByWorkspaceId) return 'A person'
    const p = projects.find((x) => x.id === r.askedByWorkspaceId)
    return p?.name ?? p?.handle ?? r.askedByWorkspaceId
  }

  const result = check.kind === 'done' ? chainCheckText(check.check) : null

  return (
    <SettingsGroup
      title={ANSWER_RECORD_TITLE}
      hint="Every answer to a card, newest first: who answered, what, and where. Each answer is linked to the one before it. Check the record finds rows that were changed or removed, up to the last saved checkpoint; rows after it can’t be checked yet. Card text, secrets and notes are never kept here."
      settingId="permission-cards.answers"
      testId="card-answer-record"
      card
      action={
        <div className="flex flex-wrap items-center gap-2">
          <Segmented<TierFilter>
            aria-label="Which cards to show"
            value={tier}
            onChange={setTier}
            options={TIER_FILTERS.map((f) => ({ value: f.value, label: f.label, buttonProps: { 'data-testid': `card-answers-filter-${f.value}` } }))}
          />
          <Button onClick={() => void runCheck()} disabled={check.kind === 'checking'}>
            {check.kind === 'checking' ? 'Checking…' : 'Check the record'}
          </Button>
        </div>
      }
      notice={
        check.kind === 'done' && result ? (
          <Callout tone={result.tone} role={result.tone === 'error' ? 'alert' : 'status'} data-testid="card-answers-check" className="type-row">
            {result.text}
          </Callout>
        ) : check.kind === 'error' ? (
          <Callout tone="error" role="alert" data-testid="card-answers-check" className="type-row">
            Couldn&rsquo;t check the record. The server said: {check.message.replace(/[.\s]+$/, '')}.
          </Callout>
        ) : undefined
      }
      state={
        rows.kind === 'loading' ? (
          <SettingsLoadState kind="loading" title="Loading the record…" />
        ) : rows.kind === 'error' ? (
          <SettingsLoadState
            kind="error"
            title="Couldn’t load the card answer record"
            detail={rows.message}
            action={<Button onClick={() => load(tier)}>Try again</Button>}
            testId="card-answers-error"
          >
            Nothing has changed. Try again in a moment.
          </SettingsLoadState>
        ) : rows.rows.length === 0 ? (
          <SettingsLoadState kind="empty" title="No answers yet" testId="card-answers-empty">
            {tier === 'all'
              ? 'Each answer to an agent’s card shows here, with who answered and where.'
              : `No ${tier} card has been answered yet.`}
          </SettingsLoadState>
        ) : undefined
      }
    >
      {rows.kind === 'ready' && rows.rows.length > 0 ? (
        <ul
          aria-label={`${ANSWER_RECORD_TITLE}, newest first`}
          aria-busy={rows.stale ? true : undefined}
          className={`divide-y divide-[var(--color-border)] transition-opacity ${rows.stale ? 'opacity-50' : ''}`}
          data-testid="card-answers-list"
        >
          {rows.rows.map((r) => (
            <li key={r.rowId} className={`px-4 py-3 ${SETTING_LIST_ROW_HOVER}`} data-testid={`card-answer-${r.rowId}`}>
              <div className="flex items-start justify-between gap-6">
                <div className="flex-1 min-w-0">
                  <div className={`${SETTING_ROW_LABEL} break-words`}>
                    {cardKindLabel(r)} &middot; {decisionLabel(r.decision)}
                    <TierTag tier={r.tier} />
                  </div>
                  <div className={`${SETTING_ROW_HINT} break-words`}>
                    {agentName(r)} asked &middot; {answeredByLabel(r)} &middot; {whereLabel(r)}
                  </div>
                </div>
                <div className="flex items-baseline gap-3 flex-shrink-0">
                  <RowNumber seq={r.seq} />
                  <AnsweredAt at={r.at} />
                </div>
              </div>
            </li>
          ))}
        </ul>
      ) : null}
    </SettingsGroup>
  )
}
