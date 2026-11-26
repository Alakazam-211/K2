// Permission card tiers (prd-permission-card-tiers-v1 §3, §7.5, §8.2): the
// renderer half of "Two kinds of card", each agent's "Can ask its person"
// and the card answer record. Daemon-first: every fact is read from the
// daemon and every switch is one gesture posted back.
//
//   - The build switch: `/boot-status` lists `card-tiers-v1` while the
//     owner's `cardTiers` is on. Only what the server REPORTED counts (a
//     server not yet checked, even this computer's, reads as off), so with
//     it off every Settings page is exactly as before.
//   - The server's general switch: `generalCards` on `settings/get` /
//     `settings/update {generalCards}` (owner only).
//   - Each agent's general switch: `POST /cli/agent-access/set
//     {toggle:"general_cards", workspace, value}` → `agentsCanAskPerson`;
//     read from `GET /cli/cards/agents` (owner/Admin), which answers while
//     the admin server switch is off.
//   - The record: `GET /cli/cards/answers` and `/cli/cards/answers/verify`
//     (owner/Admin; agents get 403 `cards_people_only`).
//
// Every flip publishes `sync:settings` with a `cardTiers` or `generalCards`
// key; this module then re-reads `/boot-status` and bumps a nonce.

import { useEffect } from 'react'
import { create } from 'zustand'
import { listen } from '@tauri-apps/api/event'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { isPartialBootView, type BootStatusLike } from '@/lib/boot-status-view'
import { hostBootStatus } from '@/lib/host-ops'
import { homeHostKey } from '@/lib/host-key'
import { noteServerVersion, primaryScope, reportedSupports } from '@/kessel/server-scope'
import { useConnectHostStore } from '@/stores/connect-host'
import { CARD_TIERS_FEATURE } from '@/components/SessionView/overlayThread'

export { CARD_TIERS_FEATURE }

// ── The feature gate ───────────────────────────────────────────────────

/** Bumped after this client re-reads `/boot-status` or a tiers frame
 *  arrives, so every gate and list re-reads. */
const useCardTiersStore = create<{ nonce: number }>(() => ({ nonce: 0 }))

/** Whether the window's server SAID it lists `card-tiers-v1`. */
export function cardTiersOn(): boolean {
  try {
    return reportedSupports(homeHostKey(useConnectHostStore.getState().activeHost), CARD_TIERS_FEATURE)
  } catch {
    return false
  }
}

/** True for a `sync:settings` payload about the tiers: the build switch,
 *  the server's general switch, or one agent's general switch. */
export function isCardTiersSync(payload: unknown): boolean {
  return !!payload && typeof payload === 'object' && !Array.isArray(payload) && ('cardTiers' in payload || 'generalCards' in payload)
}

/** Re-read the window's server `/boot-status` and note its `features`.
 *  Never throws (a failed read keeps what was known). */
export async function refreshCardTiersFeature(): Promise<void> {
  const scope = primaryScope()
  try {
    const creds = await scope.creds()
    const base = await scope.httpBase()
    const body = (await hostBootStatus({ base, token: scope.isRemote ? (creds.token ?? '') : '' })) as
      | (BootStatusLike & { version?: unknown; features?: unknown })
      | null
    if (!body || isPartialBootView(body) || !Array.isArray(body.features)) return
    const version = typeof body.version === 'string' ? body.version : useConnectHostStore.getState().serverVersion
    noteServerVersion(
      scope.hostKey,
      version,
      body.features.filter((f): f is string => typeof f === 'string'),
    )
  } catch (err) {
    console.warn('[card-tiers] boot-status re-read failed', err)
  } finally {
    bumpCardTiers()
  }
}

export function bumpCardTiers(): void {
  useCardTiersStore.setState((s) => ({ nonce: s.nonce + 1 }))
}

/** Calls back on tiers frames (any window, any client, a terminal).
 *  Returns the unlisten. */
export function onCardTiersSync(fn: () => void): () => void {
  let off: (() => void) | null = null
  let cancelled = false
  void listen<unknown>('sync:settings', (e) => {
    if (isCardTiersSync(e.payload)) fn()
  })
    .then((u) => {
      if (cancelled) u()
      else off = u
    })
    .catch((err) => console.warn('[card-tiers] sync:settings listen failed', err))
  return () => {
    cancelled = true
    off?.()
  }
}

/** `{on, nonce}`: whether the window's server lists `card-tiers-v1`, and a
 *  number that moves whenever a tiers switch moved. Re-renders on a server
 *  switch, a re-read `/boot-status` and every tiers frame. */
export function useCardTiers(): { on: boolean; nonce: number } {
  const nonce = useCardTiersStore((s) => s.nonce)
  useConnectHostStore((s) => s.activeHost)
  useConnectHostStore((s) => s.serverVersion)
  useEffect(() => onCardTiersSync(() => void refreshCardTiersFeature()), [])
  return { on: cardTiersOn(), nonce }
}

// ── Shapes and parsers (a wrong top-level shape throws) ───────────────

function obj(v: unknown): Record<string, unknown> | null {
  return v && typeof v === 'object' && !Array.isArray(v) ? (v as Record<string, unknown>) : null
}

function str(r: Record<string, unknown>, k: string): string | null {
  const v = r[k]
  return typeof v === 'string' && v !== '' ? v : null
}

function num(r: Record<string, unknown>, k: string): number | null {
  const v = r[k]
  return typeof v === 'number' && Number.isFinite(v) ? v : null
}

function bool(r: Record<string, unknown>, k: string): boolean | null {
  const v = r[k]
  return typeof v === 'boolean' ? v : null
}

/** One agent's two switches (`GET /cli/cards/agents`). */
export interface CardsAgent {
  workspace: string
  handle: string
  name: string
  general: boolean
  admin: boolean
}

export interface CardsAgents {
  agents: CardsAgent[]
  cardTiers: boolean | null
  generalCards: boolean | null
  permissionCards: boolean | null
}

export function parseCardsAgents(body: unknown): CardsAgents {
  const o = obj(body)
  if (!o || !Array.isArray(o.agents)) throw new Error('cards/agents: the daemon’s answer has no "agents" list')
  const agents: CardsAgent[] = []
  for (const raw of o.agents) {
    const r = obj(raw)
    if (!r) continue
    const workspace = str(r, 'workspace')
    const handle = str(r, 'handle')
    const general = bool(r, 'general')
    const admin = bool(r, 'admin')
    if (!workspace || !handle || general === null || admin === null) continue
    agents.push({ workspace, handle, name: str(r, 'name') ?? handle, general, admin })
  }
  return { agents, cardTiers: bool(o, 'cardTiers'), generalCards: bool(o, 'generalCards'), permissionCards: bool(o, 'permissionCards') }
}

export type CardTier = 'general' | 'admin'

/** One row of the card answer record (schema 1, the columns this page
 *  draws; the rest stay on the daemon). */
export interface CardAnswerRow {
  seq: number
  rowId: string
  event: string
  at: number
  tier: string
  kind: string
  action: string | null
  askedByKind: string
  askedByWorkspaceId: string | null
  approverKind: string
  approverId: string
  approverName: string | null
  approverRole: string | null
  decision: string
  surface: string
  place: string
  outcome: string
}

export interface CardAnswersPage {
  rows: CardAnswerRow[]
  nextAfterSeq: number | null
}

export function parseCardAnswers(body: unknown): CardAnswersPage {
  const o = obj(body)
  if (!o || !Array.isArray(o.rows)) throw new Error('cards/answers: the daemon’s answer has no "rows" list')
  const rows: CardAnswerRow[] = []
  for (const raw of o.rows) {
    const r = obj(raw)
    if (!r) continue
    const seq = num(r, 'seq')
    const rowId = str(r, 'row_id')
    const at = num(r, 'at')
    const tier = str(r, 'tier')
    const kind = str(r, 'kind')
    const decision = str(r, 'decision')
    if (seq === null || !rowId || at === null || !tier || !kind || !decision) continue
    rows.push({
      seq,
      rowId,
      event: str(r, 'event') ?? 'answered',
      at,
      tier,
      kind,
      action: str(r, 'action'),
      askedByKind: str(r, 'asked_by_kind') ?? 'agent',
      askedByWorkspaceId: str(r, 'asked_by_workspace_id'),
      approverKind: str(r, 'approver_kind') ?? '',
      approverId: str(r, 'approver_id') ?? '',
      approverName: str(r, 'approver_name'),
      approverRole: str(r, 'approver_role'),
      decision,
      surface: str(r, 'surface') ?? 'none',
      place: str(r, 'place') ?? 'none',
      outcome: str(r, 'outcome') ?? 'none',
    })
  }
  return { rows, nextAfterSeq: num(o, 'next_after_seq') }
}

export type ChainKind = 'ok' | 'broken' | 'anchor_mismatch' | 'truncated' | 'anchors_broken' | 'incomplete' | 'unavailable'

/** `GET /cli/cards/answers/verify` (§7.2). */
export interface ChainCheck {
  kind: ChainKind
  rows: number
  total: number
  brokenAt: number | null
  missingWrites: number
  lastAnchorSeq: number | null
  unanchoredRows: number
  anchors: string
  resumeAfterSeq: number | null
}

const CHAIN_KINDS: readonly ChainKind[] = ['ok', 'broken', 'anchor_mismatch', 'truncated', 'anchors_broken', 'incomplete', 'unavailable']

export function parseChainCheck(body: unknown): ChainCheck {
  const o = obj(body)
  const kind = o ? str(o, 'kind') : null
  if (!o || !kind || !(CHAIN_KINDS as readonly string[]).includes(kind)) {
    throw new Error('cards/answers/verify: the daemon’s answer has no known "kind"')
  }
  return {
    kind: kind as ChainKind,
    rows: num(o, 'rows') ?? 0,
    total: num(o, 'total') ?? 0,
    brokenAt: num(o, 'broken_at'),
    missingWrites: num(o, 'missing_writes') ?? 0,
    lastAnchorSeq: num(o, 'last_anchor_seq'),
    unanchoredRows: num(o, 'unanchored_rows') ?? 0,
    anchors: str(o, 'anchors') ?? 'none',
    resumeAfterSeq: num(o, 'resume_after_seq'),
  }
}

/** `generalCards` from a `settings/get` (or `settings/update`) body; null
 *  when the server sends no such key. */
export function generalCardsSetting(body: unknown): boolean | null {
  const o = obj(body)
  const s = o && obj(o.settings) ? (obj(o.settings) as Record<string, unknown>) : o
  if (!s || !('generalCards' in s)) return null
  if (typeof s.generalCards !== 'boolean') throw new Error('settings: "generalCards" is not true or false')
  return s.generalCards
}

// ── Daemon calls (the focused server) ───────────────────────────────

export async function fetchGeneralCardsSetting(): Promise<boolean | null> {
  return generalCardsSetting(await daemonCliGet<unknown>(primaryScope(), 'settings/get'))
}

/** The owner's general switch. Returns what the daemon stored. */
export async function setGeneralCardsSetting(on: boolean): Promise<boolean> {
  const stored = generalCardsSetting(await daemonCliPost<unknown>(primaryScope(), 'settings/update', { generalCards: on }))
  if (stored === null) throw new Error('settings/update: the daemon did not answer with "generalCards"')
  return stored
}

export async function fetchCardsAgents(workspace?: string): Promise<CardsAgents> {
  return parseCardsAgents(await daemonCliGet<unknown>(primaryScope(), 'cards/agents', workspace ? { workspace } : undefined))
}

/** One agent's "Can ask its person". Returns the stored value. */
export async function setAgentGeneralCards(workspace: string, value: boolean): Promise<boolean> {
  const o = obj(await daemonCliPost<unknown>(primaryScope(), 'agent-access/set', { toggle: 'general_cards', workspace, value }))
  if (!o || typeof o.agentsCanAskPerson !== 'boolean') {
    throw new Error('agent-access/set: the daemon did not answer with "agentsCanAskPerson"')
  }
  return o.agentsCanAskPerson
}

/** How many rows the page shows at once. */
export const ANSWERS_PAGE = 50

/** The newest `limit` rows (the route pages oldest first by `after_seq`;
 *  the page reads forward to the end and keeps the tail). */
export async function fetchCardAnswers(filter: { tier?: CardTier; workspace?: string; limit?: number }): Promise<CardAnswerRow[]> {
  const limit = filter.limit ?? ANSWERS_PAGE
  let after = 0
  let tail: CardAnswerRow[] = []
  // Bounded: at most 40 pages of 500 (20,000 rows) per read.
  for (let i = 0; i < 40; i++) {
    const page = parseCardAnswers(
      await daemonCliGet<unknown>(primaryScope(), 'cards/answers', {
        after_seq: after,
        limit: 500,
        tier: filter.tier,
        workspace: filter.workspace,
      }),
    )
    tail = [...tail, ...page.rows].slice(-limit)
    if (page.rows.length < 500 || page.nextAfterSeq === null || page.nextAfterSeq <= after) break
    after = page.nextAfterSeq
  }
  return tail.reverse()
}

/** Check the whole chain: an `incomplete` answer is asked again from where
 *  it stopped (the daemon's budget), at most 50 times. */
export async function verifyCardAnswers(): Promise<ChainCheck> {
  let check = parseChainCheck(await daemonCliGet<unknown>(primaryScope(), 'cards/answers/verify'))
  for (let i = 0; i < 50 && check.kind === 'incomplete' && check.resumeAfterSeq !== null; i++) {
    check = parseChainCheck(await daemonCliGet<unknown>(primaryScope(), 'cards/answers/verify', { after_seq: check.resumeAfterSeq }))
  }
  return check
}

// ── Words ─────────────────────────────────────────────────────────────

const KIND_LABEL: Record<string, string> = {
  choose: 'Choice',
  secret: 'Secret',
  signature: 'Signature',
  accept: 'Accept',
  send_confirm: 'Send check',
  connect: 'Connect an account',
  share: 'Share',
  consent: 'Consent',
  permission: 'Permission',
  k2_card: 'Server card',
}

export function cardKindLabel(row: Pick<CardAnswerRow, 'kind' | 'action'>): string {
  const base = KIND_LABEL[row.kind] ?? row.kind
  return row.action ? `${base}: ${row.action}` : base
}

const DECISION_LABEL: Record<string, string> = {
  approved: 'Allowed',
  approved_standing: 'Allowed from now on',
  denied: 'Denied',
  answered: 'Answered',
  provided: 'Provided',
  signed: 'Signed',
  declined: 'Declined',
  accepted: 'Accepted',
  closed: 'Closed unanswered',
  revoked: 'Turned off again',
}

export function decisionLabel(decision: string): string {
  return DECISION_LABEL[decision] ?? decision
}

const PLACE_LABEL: Record<string, string> = {
  thread: 'Thread',
  home: 'Home',
  waiting_list: 'Waiting on you',
  cli: 'Terminal',
  app: 'App',
  phone_approvals: 'Phone',
  none: '—',
}

const SURFACE_LABEL: Record<string, string> = {
  desktop: 'desktop',
  phone: 'phone',
  web: 'web',
  cli: 'terminal',
  app: 'App',
  garden: 'Garden',
}

/** "Thread, desktop": where it was answered, and on what; one word when
 *  the two say the same ("Terminal", "Phone"). */
export function whereLabel(row: Pick<CardAnswerRow, 'place' | 'surface'>): string {
  const place = PLACE_LABEL[row.place] ?? row.place
  const surface = SURFACE_LABEL[row.surface]
  if (!surface || place === '—') return place
  return surface.toLowerCase() === place.toLowerCase() ? place : `${place}, ${surface}`
}

/** The approver kinds that are a person (the daemon's own closes are any
 *  other kind). */
const PERSON_APPROVERS = new Set(['owner_token', 'login', 'app_user', 'shell'])

/** The askers that are a person or an agent (else the product itself). */
export const PERSON_OR_AGENT_ASKERS = new Set(['agent', 'person', 'shell'])

/** Who answered: "answered by" the name at the time (else the stable id),
 *  or "Closed automatically" for the daemon's own closes. */
export function answeredByLabel(row: Pick<CardAnswerRow, 'approverKind' | 'approverId' | 'approverName'>): string {
  if (!PERSON_APPROVERS.has(row.approverKind)) return 'Closed automatically'
  // The owner's token carries no name: a role word, in lower case as the
  // line reads ("answered by the owner").
  if (row.approverKind === 'owner_token') return `answered by ${row.approverName ?? 'the owner'}`
  if (row.approverKind === 'app_user') return `answered by ${row.approverName ?? 'App user'} (App)`
  return `answered by ${row.approverName ?? row.approverId}`
}
