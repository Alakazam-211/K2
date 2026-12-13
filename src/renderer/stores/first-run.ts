// Setup checklist (prd-setup-checklist-v1, contract `setup-checklist-contract.md`),
// per server. The daemon works out every row from real state, for the
// caller, and keeps this person's hidden / skipped / finished marks. This
// store renders that answer and sends the three gestures (hide, show,
// skip); it never decides a row itself.
//
// It re-reads `GET /cli/first-run/status` on `first_run_changed` and on the
// events that change a row's state (LLM tokens, workspaces, the tunnel, a
// paired phone), and never polls. Same shape as `llm-accounts.ts`: entries
// keyed by `scope.id`, an epoch per key so a load that lands after a server
// switch lands nowhere, and the window's entry dropped on a switch.

import { create } from 'zustand'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { turnOnAfterHire, type HireTurnOn } from '@/lib/hire-turn-on'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { presenceHost, presenceToken } from '@/lib/presence-confirm'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { onActiveHostChange } from '@/stores/connect-host'
import {
  onAppHello,
  onFirstRunChanged,
  onLlmAccountsChanged,
  onPairCodeChanged,
  onProjectsChanged,
  onTunnelIdentityChanged,
  onTunnelStatusChanged,
} from '@/stores/session-events'
import { LEAD_AGENT_NAME } from '@/lib/brand-copy'

export const FIRST_RUN_STATUS_PATH = 'first-run/status'
export const FIRST_RUN_HIDE_PATH = 'first-run/hide'
export const FIRST_RUN_SHOW_PATH = 'first-run/show'
export const FIRST_RUN_SKIP_PATH = 'first-run/skip'
/** Kessel at first run (prd-setup-checklist-v1 §10, `kessel-first-run-contract.md`). */
export const FIRST_RUN_OFFER_DISMISS_PATH = 'first-run/offer/dismiss'
export const FIRST_RUN_KESSEL_PATH = 'first-run/kessel'
export const FIRST_RUN_COS_START_PATH = 'first-run/chief-of-staff/start'
/** Settings → Getting started (plan-getting-started-settings-v1). */
export const FIRST_RUN_RESTART_PATH = 'first-run/restart'
export const FIRST_RUN_KESSEL_WELCOME_PATH = 'first-run/kessel/welcome'

/** Row ids this client knows, in the contract's order. `chief_of_staff`
 *  takes `first_agent`'s place while the server's Kessel switch is on; the
 *  daemon sends one or the other. `dev_tools` comes first, and only while
 *  git doesn't run on the server. `agent_reports` (whether agents may
 *  report problems) is the owner's and admins' only. Unknown ids are
 *  dropped. */
export const FIRST_RUN_ROW_IDS = [
  'dev_tools',
  'llm_sign_in',
  'agent_reports',
  'chief_of_staff',
  'first_agent',
  'tunnel',
  'phone',
  'own_sign_in',
] as const
export type FirstRunRowId = (typeof FIRST_RUN_ROW_IDS)[number]

/** What a row's button opens. Unknown values are dropped (the row stays,
 *  without an opener). */
export const FIRST_RUN_OPENS = [
  'dev_tools',
  'llm_sign_in',
  'agent_reports',
  'add_workspace',
  'tunnel',
  'phone',
  'owner_account_prompt',
  'kessel_sheet',
  'kessel_thread_cos',
] as const
export type FirstRunOpens = (typeof FIRST_RUN_OPENS)[number]

export type FirstRunRowState = 'done' | 'todo' | 'skipped'
export const FIRST_RUN_NOTES = ['needs_tunnel', 'needs_kessel', 'installing'] as const
export type FirstRunNote = (typeof FIRST_RUN_NOTES)[number]

/** The offer the LLM sign-in sheet shows once a tool is signed in. */
export type FirstRunOffer = 'meet_kessel'

/** Cards the daemon offers this person whatever the switches (`offers`):
 *  `agent_reports`, the agent-reports card, once, on a server already in
 *  use (plan-agent-reports-opt-in-app-v1). Unknown ids are dropped. */
export const FIRST_RUN_CARD_OFFERS = ['agent_reports'] as const
export type FirstRunCardOffer = (typeof FIRST_RUN_CARD_OFFERS)[number]

/** The server's live Kessel (the `orchestrator` seat). */
export interface KesselSeat {
  workspaceId: string
  name: string
  path: string
  /** The create call's answer to the sheet's accept of Claude's
   *  bypass-permissions question (plan 4b v6): absent when not asked;
   *  `failed` when Kessel was made but the accept wasn't recorded. */
  bypassConsent?: 'accepted' | 'not_claude' | 'failed'
}

/** `kesselSeat`: the server's Kessel whatever its switch says (Settings →
 *  Getting started). Null from an older daemon. */
export interface KesselSeatInfo {
  exists: boolean
  workspaceId: string | null
  name: string | null
}

/** What `first-run/restart` did: the list started again, or (a Member while
 *  the list is off) the owner was asked on a ticket, now or before. */
export type RestartOutcome = { kind: 'restarted' } | { kind: 'asked'; already: boolean }

/** What the Kessel sheet starts from: name, handle and folder, all editable. */
export interface KesselDefaults {
  name: string
  handle: string
  path: string
}

export interface FirstRunRow {
  id: FirstRunRowId
  state: FirstRunRowState
  opens: FirstRunOpens | null
  note: FirstRunNote | null
  /** `dev_tools` on Linux only (it opens nothing): the distro's install
   *  line, which the daemon sends as the row's note. */
  command?: string
}

export interface FirstRunDoc {
  /** The server's switch (off by default). Off: the app shows nothing. */
  enabled: boolean
  hidden: boolean
  finished: boolean
  rows: FirstRunRow[]
  /** `meet_kessel` while the daemon says to offer Kessel to this person, else null. */
  offer: FirstRunOffer | null
  /** Null when there's no live Kessel. */
  kessel: KesselSeat | null
  /** Present while the server's Kessel switch is on. */
  kesselDefaults: KesselDefaults | null
  /** The owner's Kessel switch, sent either way (Settings → Getting
   *  started); false from an older daemon. */
  kesselFirstRun?: boolean
  /** The server's Kessel, sent either way; null from an older daemon. */
  kesselSeat?: KesselSeatInfo | null
  /** Cards to offer this person (`offers`); empty from an older daemon. */
  offers?: FirstRunCardOffer[]
  /** This person's guided tours (`tours`), beside the rows and never part
   *  of `finished`; empty from an older daemon. */
  tours?: TourProgress[]
  /** Whether this person can confirm the Kessel sheet's "manage your other
   *  agents' permissions" line here (0.47.5, `kesselAdminConfirm`):
   *  `none` when the server has no way to confirm it's them yet (no Touch
   *  ID or Windows Hello, no sign-in of theirs with a password). Absent when
   *  the line isn't theirs, or from an older daemon. */
  kesselAdminConfirm?: 'available' | 'none'
}

/** One guided tour in the status's `tours[]`: how far this person got. The
 *  daemon keeps it per person (`first_run_tour`); the tours' steps live in
 *  the app (`lib/tours/registry`). */
export interface TourProgress {
  id: string
  /** The daemon offers it to this person now. */
  available: boolean
  /** Where it was left: an index in the tour's full definition (not among
   *  the steps one window shows), so every window resumes at the same
   *  place. 0 before the first start and after a finish. */
  step: number
  /** Taken to the end at least once since the last Start setup again. */
  finished: boolean
  /** When it was first started (unix seconds). */
  startedAt?: number
  /** When it was last stopped (unix seconds); cleared when it goes on or
   *  finishes. */
  stoppedAt?: number
}

export interface FirstRunEntry {
  doc: FirstRunDoc | null
  error: string | null
}

function isOneOf<T extends string>(list: readonly T[], v: unknown): v is T {
  return typeof v === 'string' && (list as readonly string[]).includes(v)
}

function str(v: unknown): string | null {
  return typeof v === 'string' && v.trim() !== '' ? v : null
}

function parseKesselSeat(raw: unknown): KesselSeat | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const o = raw as Record<string, unknown>
  const workspaceId = str(o.workspaceId)
  if (!workspaceId) return null
  const consent = str(o.bypassConsent)
  const seat: KesselSeat = { workspaceId, name: str(o.name) ?? `${LEAD_AGENT_NAME}`, path: str(o.path) ?? '' }
  if (consent === 'accepted' || consent === 'not_claude' || consent === 'failed') seat.bypassConsent = consent
  return seat
}

function parseKesselSeatInfo(raw: unknown): KesselSeatInfo | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const o = raw as Record<string, unknown>
  if (typeof o.exists !== 'boolean') return null
  const workspaceId = str(o.workspaceId)
  return { exists: o.exists && workspaceId !== null, workspaceId, name: str(o.name) }
}

function parseKesselDefaults(raw: unknown): KesselDefaults | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const o = raw as Record<string, unknown>
  const name = str(o.name)
  const handle = str(o.handle)
  if (!name || !handle) return null
  return { name, handle, path: str(o.path) ?? '' }
}

function unixSeconds(v: unknown): number | undefined {
  return typeof v === 'number' && Number.isFinite(v) && v >= 0 ? v : undefined
}

/** The status's `tours[]` (any first-run answer carries it); [] when it has
 *  none (an older daemon) or isn't one. Entries without an id, and repeats,
 *  are dropped. The one parser for tour progress: the setup list, Settings
 *  and the tour runner all read what this returns. */
export function parseTours(status: unknown): TourProgress[] {
  if (typeof status !== 'object' || status === null) return []
  const raw = (status as { tours?: unknown }).tours
  if (!Array.isArray(raw)) return []
  const out: TourProgress[] = []
  const seen = new Set<string>()
  for (const t of raw) {
    if (typeof t !== 'object' || t === null) continue
    const r = t as Record<string, unknown>
    if (typeof r.id !== 'string' || r.id === '' || seen.has(r.id)) continue
    seen.add(r.id)
    const entry: TourProgress = {
      id: r.id,
      available: r.available !== false,
      step: typeof r.step === 'number' && Number.isInteger(r.step) && r.step >= 0 ? r.step : 0,
      finished: r.finished === true,
    }
    const startedAt = unixSeconds(r.startedAt)
    const stoppedAt = unixSeconds(r.stoppedAt)
    if (startedAt !== undefined) entry.startedAt = startedAt
    if (stoppedAt !== undefined) entry.stoppedAt = stoppedAt
    out.push(entry)
  }
  return out
}

/** Stopped partway (or still going somewhere): a click resumes it at
 *  `step`. A tour taken to the end and not stopped since starts again. */
export function tourPartway(p: TourProgress | null | undefined): boolean {
  if (!p) return false
  if (p.stoppedAt !== undefined) return true
  return !p.finished && (p.startedAt !== undefined || p.step > 0)
}

/** Parse the route's body defensively: unknown row ids, `opens` values,
 *  notes and offers are dropped, an unknown state reads as `todo`, and a
 *  malformed body is a switched-off checklist (never a crash). */
export function parseFirstRunDoc(raw: unknown): FirstRunDoc {
  const o = raw && typeof raw === 'object' && !Array.isArray(raw) ? (raw as Record<string, unknown>) : {}
  const rows: FirstRunRow[] = []
  const seen = new Set<string>()
  for (const r of Array.isArray(o.rows) ? o.rows : []) {
    if (!r || typeof r !== 'object') continue
    const row = r as Record<string, unknown>
    if (!isOneOf(FIRST_RUN_ROW_IDS, row.id) || seen.has(row.id)) continue
    seen.add(row.id)
    const opens = isOneOf(FIRST_RUN_OPENS, row.opens) ? row.opens : null
    const note = isOneOf(FIRST_RUN_NOTES, row.note) ? row.note : null
    const parsed: FirstRunRow = {
      id: row.id,
      state: row.state === 'done' || row.state === 'skipped' ? row.state : 'todo',
      opens,
      note,
    }
    // Linux's dev_tools row opens nothing and carries the command to run
    // as its note. Only there is an unknown note text; anywhere else it's
    // dropped.
    const command = str(row.note)
    if (row.id === 'dev_tools' && row.opens === null && note === null && command) parsed.command = command.trim()
    rows.push(parsed)
  }
  return {
    enabled: o.enabled === true,
    hidden: o.hidden === true,
    finished: o.finished === true,
    rows,
    offer: o.offer === 'meet_kessel' ? 'meet_kessel' : null,
    kessel: parseKesselSeat(o.kessel),
    kesselDefaults: parseKesselDefaults(o.kesselDefaults),
    kesselFirstRun: o.kesselFirstRun === true,
    kesselSeat: parseKesselSeatInfo(o.kesselSeat),
    offers: Array.isArray(o.offers)
      ? FIRST_RUN_CARD_OFFERS.filter((id) => (o.offers as unknown[]).includes(id))
      : [],
    tours: parseTours(o),
    // Only when the daemon sent it (an older daemon's doc stays as it was).
    ...(o.kesselAdminConfirm === 'available' || o.kesselAdminConfirm === 'none' ? { kesselAdminConfirm: o.kesselAdminConfirm } : {}),
  }
}

/** The rows to draw, or null when the checklist shows nothing: the switch
 *  is off, the person hid it, it's finished, or no row is left to show. */
export function visibleRows(doc: FirstRunDoc | null | undefined): FirstRunRow[] | null {
  if (!doc || !doc.enabled || doc.hidden || doc.finished || doc.rows.length === 0) return null
  return doc.rows
}

/** Whether the hidden list sits as its "Get started" bubble: the switch is
 *  on, the person hid it, it isn't finished, and a row is left to show. The
 *  bubble isn't the list, so `isSetupChecklistShowing` stays false for it
 *  (the sidebar keeps its normal range; the nav still doesn't collapse,
 *  see `setupNotFinished`). */
export function showsCollapsed(doc: FirstRunDoc | null | undefined): boolean {
  return !!doc && doc.enabled && doc.hidden && !doc.finished && doc.rows.length > 0
}

function checklistShowingIn(entries: Record<string, FirstRunEntry>): boolean {
  return visibleRows(entries[primaryScope().id]?.doc) !== null
}

/** Whether the setup checklist is drawn for the window's server right now
 *  (its rows, not the "You're set up" moment). For stores and handlers.
 *  It holds the sidebar's 260 floor only; collapsing waits for
 *  `isSetupNotFinished`. */
export function isSetupChecklistShowing(): boolean {
  return checklistShowingIn(useFirstRunStore.getState().entries)
}

/** `isSetupChecklistShowing`, as a hook. It reads the store only; the
 *  checklist and its rail button are what watch the server. */
export function useSetupChecklistShowing(): boolean {
  return useFirstRunStore((s) => checklistShowingIn(s.entries))
}

/** Whether the window's server has answered with its checklist yet (false
 *  at boot and right after a server switch). The sidebar's floor only
 *  moves for a list already known, so nothing animates at boot. */
export function useFirstRunKnown(): boolean {
  return useFirstRunStore((s) => !!s.entries[primaryScope().id]?.doc)
}

/** Setup isn't finished: the switch is on and the daemon hasn't marked the
 *  list finished (every step done or skipped), whether the list is open or
 *  hidden as its "Get started" button. Until then the nav doesn't collapse:
 *  no « in the footer, no ⌘B. Hiding the list doesn't change it. */
export function setupNotFinished(doc: FirstRunDoc | null | undefined): boolean {
  return !!doc && doc.enabled && !doc.finished
}

function setupNotFinishedIn(entries: Record<string, FirstRunEntry>): boolean {
  return setupNotFinished(entries[primaryScope().id]?.doc)
}

/** `setupNotFinished` for the window's server. For stores and handlers. */
export function isSetupNotFinished(): boolean {
  return setupNotFinishedIn(useFirstRunStore.getState().entries)
}

/** `isSetupNotFinished`, as a hook. */
export function useSetupNotFinished(): boolean {
  return useFirstRunStore((s) => setupNotFinishedIn(s.entries))
}

const NO_TOURS: TourProgress[] = []

function toursIn(entries: Record<string, FirstRunEntry>): TourProgress[] {
  return entries[primaryScope().id]?.doc?.tours ?? NO_TOURS
}

/** This person's tours on the window's server, as last heard ([] before
 *  the first answer, and from an older daemon). For the runner. */
export function windowTours(): TourProgress[] {
  return toursIn(useFirstRunStore.getState().entries)
}

/** One tour's progress on the window's server, or null. */
export function windowTour(id: string): TourProgress | null {
  return windowTours().find((t) => t.id === id) ?? null
}

/** `windowTours`, as a hook (the tours group, Settings → Tours). */
export function useWindowTours(): TourProgress[] {
  return useFirstRunStore((s) => toursIn(s.entries))
}

/** Put `tours` in the window's server's answer as the daemon (or the
 *  runner, ahead of it) now has them; each entry replaces the one with its
 *  id, the rest stay. Nothing before the first answer: the status read
 *  that follows brings them. */
export function mergeWindowTours(tours: readonly TourProgress[]): void {
  if (tours.length === 0) return
  const key = primaryScope().id
  useFirstRunStore.setState((s) => {
    const entry = s.entries[key]
    if (!entry?.doc) return s
    const byId = new Map((entry.doc.tours ?? []).map((t) => [t.id, t]))
    for (const t of tours) byId.set(t.id, t)
    return { entries: { ...s.entries, [key]: { ...entry, doc: { ...entry.doc, tours: [...byId.values()] } } } }
  })
}

/** Rows still to do (not done, not skipped). */
export function rowsLeft(rows: readonly FirstRunRow[]): number {
  return rows.filter((r) => r.state === 'todo').length
}

function errorText(e: unknown): string {
  return (e instanceof Error ? e.message : String(e)).replace(/^Error:\s*/, '')
}

const loadInflight = new Map<string, Promise<void>>()
/** A load was asked for while one ran: run once more after it, so an event
 *  that arrived mid-request is never answered by the older read. */
const loadAgain = new Set<string>()
const epochs = new Map<string, number>()
let primaryWatchers = 0

function hostSwitched(e: unknown): boolean {
  return e instanceof Error && e.name === 'HostSwitchedError'
}

function epochOf(key: string): number {
  return epochs.get(key) ?? 0
}

function dropEntry(key: string): void {
  epochs.set(key, epochOf(key) + 1)
  loadInflight.delete(key)
  loadAgain.delete(key)
  useFirstRunStore.setState((s) => {
    if (!(key in s.entries)) return s
    const entries = { ...s.entries }
    delete entries[key]
    return { entries }
  })
}

interface FirstRunStore {
  entries: Record<string, FirstRunEntry>
  load: (scope?: ServerScope) => Promise<void>
  /** Hide the checklist for this person (`POST first-run/hide`). */
  hide: (scope?: ServerScope) => Promise<void>
  /** Bring it back: clears hidden and finished (`POST first-run/show`). */
  show: (scope?: ServerScope) => Promise<void>
  /** Skip one row for this person (`POST first-run/skip`). */
  skip: (row: FirstRunRowId, scope?: ServerScope) => Promise<void>
  /** "Not now" on the Kessel offer, kept per person
   *  (`POST first-run/offer/dismiss`). */
  dismissOffer: (scope?: ServerScope) => Promise<void>
  /** "Ask me later" on the agent-reports card, kept per person (`POST
   *  first-run/offer/dismiss {offer: "agent_reports"}`, the row's skip). */
  dismissAgentReports: (scope?: ServerScope) => Promise<void>
  /** Make Kessel (`POST first-run/kessel`). Resolves to the new seat; throws the
   *  daemon's refusal (the sheet shows it). The status is read again. */
  createKessel: (req: CreateKesselRequest, scope?: ServerScope) => Promise<KesselSeat>
  /** Post "Let's hire my Chief of Staff." into Kessel's Thread as this person
   *  and wake Kessel (`POST first-run/chief-of-staff/start`). Resolves to Kessel's
   *  workspace id; throws the daemon's refusal. */
  startChiefOfStaff: (scope?: ServerScope) => Promise<string>
  /** Settings → Getting started's "Start setup again" (`POST
   *  first-run/restart`, `kessel: true` to turn Kessel on too). A Member
   *  while the list is off asks the owner instead (`asked`); any other
   *  refusal is thrown. The status is kept from the answer or read again. */
  restart: (opts?: { kessel?: boolean }, scope?: ServerScope) => Promise<RestartOutcome>
  /** "Start Kessel's welcome again" (`POST first-run/kessel/welcome`);
   *  throws the daemon's refusal. */
  kesselWelcome: (scope?: ServerScope) => Promise<void>
}

export interface CreateKesselRequest {
  /** `claude`, `codex` or `grok`: a tool signed in on this server. */
  tool: string
  name?: string
  handle?: string
  /** The focus group Kessel joins (its id); none when left out. */
  focusGroup?: string
  /** The sheet's "Your other agents" line, ticked (Owner only, C-16). */
  adminAgent?: boolean
  /** Claude only: the sheet's accept of Claude's bypass-permissions question,
   *  recorded before Kessel's first start (plan 4b v6). */
  bypassConsent?: boolean
}

/** The one agent switch that asks for a password. The line
 *  the confirm sheet shows at Create Kessel when the line is ticked (the
 *  Owner's own sign-in password, never the vault one). */
export const KESSEL_ADMIN_AGENT_PASSWORD_REASON = `Confirm with your password to let ${LEAD_AGENT_NAME} manage your other agents' permissions.`

/** Thrown when the Owner cancels the password at Create Kessel: nothing
 *  was made. */
export class KesselPasswordCancelled extends Error {
  constructor() {
    super(`Nothing was made. Confirm with your password to let ${LEAD_AGENT_NAME} manage your other agents' permissions, or untick that line.`)
    this.name = 'KesselPasswordCancelled'
  }
}

/** The setup line's password ask in a refusal of `first-run/kessel` (the
 *  daemon asks it before anything is made), else null. */
export function kesselAdminAskOf(err: unknown): { action: string; secretId: string } | null {
  if (!(err instanceof DaemonHttpError) || err.code !== 'vault_presence_required') return null
  const c = (err.body as { confirm?: { action?: unknown; secretId?: unknown } } | null)?.confirm
  if (!c || c.action !== 'admin-agents' || typeof c.secretId !== 'string' || c.secretId === '') return null
  return { action: c.action, secretId: c.secretId }
}

/** The daemon's "no way to confirm it's you here" refusal of the ticked
 *  line (a 409 `vault_presence_required` with nothing to ask with): its
 *  plain words, else null. Nothing was made; Kessel can be made without
 *  the line. */
export function kesselAdminUnavailableOf(err: unknown): string | null {
  if (!(err instanceof DaemonHttpError) || err.status !== 409 || err.code !== 'vault_presence_required') return null
  const hint = err.details?.hint
  return typeof hint === 'string' && hint.trim() !== '' ? hint : err.message
}

/** POST a gesture and take the body it returns (the same shape as GET). A
 *  failure keeps the last list and says what failed. */
async function mutate(scope: ServerScope, route: string, body: Record<string, unknown>): Promise<void> {
  const key = scope.id
  const epoch = epochOf(key)
  try {
    const doc = parseFirstRunDoc(await daemonCliPost<unknown>(scope, route, body))
    if (epoch !== epochOf(key)) return
    useFirstRunStore.setState((s) => ({ entries: { ...s.entries, [key]: { doc, error: null } } }))
  } catch (e) {
    if (epoch !== epochOf(key) || hostSwitched(e)) return
    useFirstRunStore.setState((s) => ({
      entries: { ...s.entries, [key]: { doc: s.entries[key]?.doc ?? null, error: errorText(e) } },
    }))
  }
}

/** A Member's "Start setup again" while the list is off: the daemon's 403
 *  `role_required` carrying `asked` (the owner was asked on a ticket). */
function askedOf(e: unknown): RestartOutcome | null {
  const err = e as { code?: unknown; body?: unknown } | null
  if (!err || err.code !== 'role_required' || !err.body || typeof err.body !== 'object') return null
  const asked = (err.body as Record<string, unknown>).asked
  if (!asked || typeof asked !== 'object') return null
  return { kind: 'asked', already: (asked as Record<string, unknown>).already === true }
}

export const useFirstRunStore = create<FirstRunStore>((set, get) => ({
  entries: {},
  load: (scope = primaryScope()) => {
    const key = scope.id
    const running = loadInflight.get(key)
    if (running) {
      loadAgain.add(key)
      return running
    }
    const epoch = epochOf(key)
    const p = (async () => {
      try {
        const doc = parseFirstRunDoc(await daemonCliGet<unknown>(scope, FIRST_RUN_STATUS_PATH))
        if (epoch !== epochOf(key)) return
        set((s) => ({ entries: { ...s.entries, [key]: { doc, error: null } } }))
      } catch (e) {
        if (epoch !== epochOf(key) || hostSwitched(e)) return
        // An older daemon without the route, or a login it refuses: keep
        // the last answer from THIS server (none after a switch), so the
        // checklist stays off rather than guessing.
        set((s) => ({
          entries: { ...s.entries, [key]: { doc: s.entries[key]?.doc ?? null, error: errorText(e) } },
        }))
      } finally {
        if (epoch === epochOf(key)) {
          loadInflight.delete(key)
          if (loadAgain.delete(key)) void get().load(scope)
        }
      }
    })()
    loadInflight.set(key, p)
    return p
  },
  hide: (scope = primaryScope()) => mutate(scope, FIRST_RUN_HIDE_PATH, {}),
  show: (scope = primaryScope()) => mutate(scope, FIRST_RUN_SHOW_PATH, {}),
  skip: (row, scope = primaryScope()) => mutate(scope, FIRST_RUN_SKIP_PATH, { row }),
  dismissOffer: (scope = primaryScope()) => mutate(scope, FIRST_RUN_OFFER_DISMISS_PATH, {}),
  dismissAgentReports: (scope = primaryScope()) =>
    mutate(scope, FIRST_RUN_OFFER_DISMISS_PATH, { offer: 'agent_reports' }),
  createKessel: async (req, scope = primaryScope()) => {
    const body: Record<string, unknown> = { tool: req.tool }
    const name = req.name?.trim()
    const handle = req.handle?.trim()
    if (name) body.name = name
    if (handle) body.handle = handle
    if (req.focusGroup) body.focusGroup = req.focusGroup
    if (req.adminAgent) body.adminAgent = true
    if (req.bypassConsent) body.bypassConsent = true
    let out: unknown
    try {
      out = await daemonCliPost<unknown>(scope, FIRST_RUN_KESSEL_PATH, body)
    } catch (e) {
      // The ticked line asks for the Owner's password first; nothing is
      // made until it's given (a cancel leaves nothing half-made).
      const ask = kesselAdminAskOf(e)
      if (!ask) throw e
      const withReason = { ...ask, reason: KESSEL_ADMIN_AGENT_PASSWORD_REASON }
      const host = presenceHost()
      const token = host ? await host(scope, withReason) : await presenceToken((r, b) => daemonCliPost(scope, r, b), withReason)
      if (!token) throw new KesselPasswordCancelled()
      out = await daemonCliPost<unknown>(scope, FIRST_RUN_KESSEL_PATH, { ...body, adminAgentConfirmToken: token })
    }
    void get().load(scope)
    const seat = parseKesselSeat(out)
    if (!seat) throw new Error(`The server didn't say where ${LEAD_AGENT_NAME} is.`)
    // 0.46.20: the setup made Kessel's switches off; one confirm turns them
    // on (a cancel leaves them off and the toast says where to turn them on).
    if (out && typeof out === 'object') await turnOnAfterHire(scope, out as HireTurnOn)
    return seat
  },
  restart: async (opts = {}, scope = primaryScope()) => {
    const key = scope.id
    const epoch = epochOf(key)
    try {
      const doc = parseFirstRunDoc(await daemonCliPost<unknown>(scope, FIRST_RUN_RESTART_PATH, opts.kessel ? { kessel: true } : {}))
      if (epoch === epochOf(key)) set((s) => ({ entries: { ...s.entries, [key]: { doc, error: null } } }))
      return { kind: 'restarted' }
    } catch (e) {
      const asked = askedOf(e)
      if (asked) return asked
      throw e
    }
  },
  kesselWelcome: async (scope = primaryScope()) => {
    await daemonCliPost<unknown>(scope, FIRST_RUN_KESSEL_WELCOME_PATH, {})
  },
  startChiefOfStaff: async (scope = primaryScope()) => {
    const out = await daemonCliPost<unknown>(scope, FIRST_RUN_COS_START_PATH, {})
    void get().load(scope)
    const id = out && typeof out === 'object' ? str((out as Record<string, unknown>).workspaceId) : null
    if (!id) throw new Error(`The server didn't say where ${LEAD_AGENT_NAME} is.`)
    return id
  },
}))

/** The window switched servers: drop its checklist, then load the new
 *  server's if something is watching. */
export function resetWindowFirstRun(): void {
  const scope = primaryScope()
  dropEntry(scope.id)
  if (primaryWatchers > 0) void useFirstRunStore.getState().load(scope)
}

onActiveHostChange(() => resetWindowFirstRun())

export function resetFirstRunForTests(): void {
  for (const key of new Set([...epochs.keys(), ...loadInflight.keys()])) epochs.set(key, epochOf(key) + 1)
  loadInflight.clear()
  loadAgain.clear()
  primaryWatchers = 0
  useFirstRunStore.setState({ entries: {} })
}

/** Load now, and again on every event from that server that can change a
 *  row or the list: `first_run_changed`, `llm_accounts_changed`,
 *  `projects_changed`, `tunnel_status_changed`, `tunnel_identity_changed`,
 *  `pair_code_changed`, and each socket (re)connect (events missed while
 *  it was down). Returns the unsubscribe fn. */
export function watchFirstRun(scope: ServerScope = primaryScope()): () => void {
  const primary = scope.isPrimary
  if (primary) primaryWatchers += 1
  const reload = (): void => void useFirstRunStore.getState().load(scope)
  reload()
  const offs = [
    onFirstRunChanged(scope, reload),
    onLlmAccountsChanged(scope, reload),
    onProjectsChanged(scope, reload),
    onTunnelStatusChanged(scope, reload),
    onTunnelIdentityChanged(scope, reload),
    onPairCodeChanged(scope, reload),
    onAppHello(scope, reload),
  ]
  let done = false
  return () => {
    if (done) return
    done = true
    if (primary) primaryWatchers = Math.max(0, primaryWatchers - 1)
    for (const off of offs) off()
  }
}
