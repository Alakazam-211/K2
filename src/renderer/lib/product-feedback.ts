// Send feedback to K2 (prd-k2-product-feedback-v1, 0.46.11) — thin client
// over `/cli/product-feedback/*` on the WINDOW's server (PF6): the daemon
// owns the outbox, sends it, retries it and scrubs it. Not the tickets
// (`/cli/feedback/*`, asking an agent's own human).
//
// Every shape is parsed defensively: the daemon is the truth, and an older
// server has no route (`PRODUCT_FEEDBACK_FEATURE`), in which case the dialog
// offers Copy as text and the brand's contact address instead.

import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import { CLI_NAME, COMPANY_NAME, CONTACT_EMAIL, PRODUCT_NAME } from '@/lib/brand'

export const PRODUCT_FEEDBACK_FEATURE = 'product-feedback-v1' as const
/** prd-feedback-screenshot-v1: the server takes one screenshot per feedback. */
export const PRODUCT_FEEDBACK_SCREENSHOT_FEATURE = 'product-feedback-screenshot-v1' as const
/** docs/product-feedback-replies-v1.md (0.46.20): the makers' replies and
 *  statuses, their read marks, answering (`reply`) and `send`'s `follows`. */
export const PRODUCT_FEEDBACK_REPLIES_FEATURE = 'product-feedback-replies-v1' as const
/** The tab with the person's feedback and the makers' news. */
export const YOUR_FEEDBACK_LABEL = 'Sent'
/** The daemon's limits (`k2_core::product_feedback::screenshot`). */
export const MAX_SCREENSHOT_BYTES = 2 * 1024 * 1024
export const MAX_SCREENSHOT_SIDE = 4096
/** The button's tooltip and label, and the dialog's title (PRD §3). */
export const SEND_FEEDBACK_LABEL = `Send feedback to ${PRODUCT_NAME}`
/** Where people write when their server can't send (the brand file's
 *  links.contact_email). */
export const CONTACT_ADDRESS = CONTACT_EMAIL
export const MAX_TEXT_BYTES = 20_000

export type FeedbackCategory = 'bug' | 'idea' | 'praise' | 'other'
/** The dialog's picker (no Praise tab). 'praise' stays a
 *  valid category for `k2 send-feedback` and for rows already sent. */
export const CATEGORIES: readonly { value: FeedbackCategory; label: string }[] = [
  { value: 'bug', label: 'Bug' },
  { value: 'idea', label: 'Idea' },
  { value: 'other', label: 'Other' },
]

export type FeedbackState = 'queued' | 'sending' | 'sent' | 'failed' | 'refused' | 'cancelled'

/** The PRD's line under the text box (PF2). */
export const WHATS_SENT_LINE =
  `Sent to ${COMPANY_NAME} with your ${PRODUCT_NAME} and OS versions. Nothing else from your computer unless you tick the box below.`
/** The consent checkbox and its line (PF25). */
export const DIAGNOSTICS_LABEL = `Include details about ${PRODUCT_NAME} on this computer`
export const DIAGNOSTICS_HINT =
  `Versions, settings that are on, recent errors and the end of ${PRODUCT_NAME}'s log, with passwords, keys and names taken out. You can read all of it first.`
/** The hint at the top of the Send tab: agents can send it too. */
export const ASK_AGENT_HINT =
  `Or ask your agent: in its chat, say \u201cSend this issue as feedback to ${PRODUCT_NAME}\u201d and it sends the feedback to us itself, with ${CLI_NAME} send-feedback.`
export const REMEMBER_LABEL = 'Remember this for my feedback on this server'

export interface FeedbackService {
  state: 'unknown' | 'ok' | 'unreachable' | 'paused' | 'limited' | 'held'
  message: string | null
}

/** Whether agents may report problems on their own (0.46.17): `off`, `cli`
 *  (problems with the commands agents run) or `all` (anything about the
 *  product). */
export type AgentReportsAnswer = 'off' | 'cli' | 'all'

/** A part of the details an agent may attach, in the daemon's words. */
export interface AttachPart {
  id: string
  label: string
}

/** The agent opt-in as the daemon reports it
 *  (plan-agent-reports-opt-in-app-v1). */
export interface AgentReports {
  /** Null while nobody has answered: agents send nothing. */
  answer: AgentReportsAnswer | null
  /** The part ids agents may attach, in the daemon's order. */
  attach: string[]
  /** When a person answered (ms), and who: `owner` or a username. */
  askedAt: number | null
  askedBy: string | null
  /** Every part an agent may be allowed to attach, in order. */
  parts: AttachPart[]
}

export interface FeedbackSettings {
  enabled: boolean
  agents: boolean
  agentDiagnostics: boolean
  /** Null from an older daemon (no `agentsAsked` or `attachParts`): it has
   *  the old switches only. */
  agentReports: AgentReports | null
  /** The signed-in person's remembered choice (null for an agent). */
  rememberDiagnostics: boolean | null
  /** The owner or an admin (a person). */
  canEdit: boolean
  canSend: boolean
  why: string | null
  message: string | null
  endpoint: string
  pending: number
  service: FeedbackService
}

export interface DiagnosticsSection {
  id: string
  title: string
  text: string
}

export interface DiagnosticsDraft {
  draftId: string
  sections: DiagnosticsSection[]
  bytes: number
}

export interface SentItem {
  id: string
  createdAt: number
  category: FeedbackCategory
  text: string
  senderKind: 'person' | 'agent'
  client: string
  sender: string
  mine: boolean
  state: FeedbackState
  error: string | null
  errorMessage: string | null
  sentAt: number | null
  hasDiagnostics: boolean
  diagnostics: DiagnosticsSection[] | null
  hasScreenshot: boolean
  /** Only on `show`: the picture's facts, and whether the server still
   *  keeps it (it is deleted once sent, refused or cancelled). */
  screenshot: SentScreenshot | null
}

/** Where a picture came from: K2's window, or an image the person chose. */
export type ScreenshotSource = 'window' | 'file'
/** How a window picture was taken: drawn from the page (labelled blanks
 *  for terminals, web frames, 3D and video) or the webview's own snapshot. */
export type ScreenshotCapture = 'page' | 'webview'

export interface SentScreenshot {
  bytes: number
  width: number
  height: number
  source: ScreenshotSource
  capture: ScreenshotCapture | null
  onBox: boolean
}

/** A picture the daemon checked and keeps for an hour (the draft). */
export interface ScreenshotDraft {
  draftId: string
  /** Lowercase hex sha256 of the stored PNG: Send names the draft by it. */
  sha256: string
  bytes: number
  width: number
  height: number
  source: ScreenshotSource
  capture: ScreenshotCapture | null
  expiresAt: number
}

/** The daemon's own stored bytes, to show the person what will be sent. */
export interface ScreenshotImage {
  dataUrl: string
  sha256: string
  bytes: number
  width: number
  height: number
  source: ScreenshotSource
  capture: ScreenshotCapture | null
}

function str(v: unknown): string {
  return typeof v === 'string' ? v : ''
}
function strOrNull(v: unknown): string | null {
  return typeof v === 'string' && v !== '' ? v : null
}
function num(v: unknown): number {
  return typeof v === 'number' && Number.isFinite(v) ? v : 0
}
function source(v: unknown): ScreenshotSource {
  return v === 'window' ? 'window' : 'file'
}
function capture(v: unknown): ScreenshotCapture | null {
  return v === 'page' || v === 'webview' ? v : null
}
const SHA256_HEX = /^[0-9a-f]{64}$/

function parseSentScreenshot(v: unknown): SentScreenshot | null {
  if (v === null || typeof v !== 'object') return null
  const r = v as Record<string, unknown>
  return {
    bytes: num(r.bytes),
    width: num(r.width),
    height: num(r.height),
    source: source(r.source),
    capture: capture(r.capture),
    onBox: r.onBox === true,
  }
}

const STATES: readonly FeedbackState[] = ['queued', 'sending', 'sent', 'failed', 'refused', 'cancelled']
const CATS: readonly FeedbackCategory[] = ['bug', 'idea', 'praise', 'other']

function parseSections(v: unknown): DiagnosticsSection[] {
  if (!Array.isArray(v)) return []
  return v
    .filter((s): s is Record<string, unknown> => s !== null && typeof s === 'object')
    .map((s) => ({ id: str(s.id), title: str(s.title), text: str(s.text) }))
    .filter((s) => s.id !== '')
}

/** The agent opt-in from a settings answer; null from an older daemon. */
export function parseAgentReports(r: Record<string, unknown>): AgentReports | null {
  if (!('agentsAsked' in r) && !('attachParts' in r)) return null
  const parts: AttachPart[] = []
  for (const p of Array.isArray(r.attachParts) ? r.attachParts : []) {
    if (!p || typeof p !== 'object') continue
    const id = str((p as Record<string, unknown>).id)
    if (!id || parts.some((x) => x.id === id)) continue
    parts.push({ id, label: str((p as Record<string, unknown>).label) || id })
  }
  const asked = r.agentsAsked === true
  const answer: AgentReportsAnswer | null = !asked ? null : r.agents !== true ? 'off' : r.agentPlatform === true ? 'all' : 'cli'
  const attach = Array.isArray(r.agentAttach) ? r.agentAttach.filter((a): a is string => typeof a === 'string' && a !== '') : []
  return {
    answer,
    attach: answer === 'off' ? [] : attach,
    askedAt: typeof r.agentsAskedAt === 'number' ? r.agentsAskedAt : null,
    askedBy: strOrNull(r.agentsAskedBy),
    parts,
  }
}

export function parseSettings(raw: unknown): FeedbackSettings {
  const r = (raw ?? {}) as Record<string, unknown>
  const svc = (r.service ?? {}) as Record<string, unknown>
  const svcState = str(svc.state)
  return {
    enabled: r.enabled === true,
    agents: r.agents === true,
    agentDiagnostics: r.agentDiagnostics === true,
    agentReports: parseAgentReports(r),
    rememberDiagnostics: typeof r.rememberDiagnostics === 'boolean' ? r.rememberDiagnostics : null,
    canEdit: r.canEdit === true,
    canSend: r.canSend === true,
    why: strOrNull(r.why),
    message: strOrNull(r.message),
    endpoint: str(r.endpoint),
    pending: num(r.pending),
    service: {
      state: (['ok', 'unreachable', 'paused', 'limited', 'held'] as const).find((s) => s === svcState) ?? 'unknown',
      message: strOrNull(svc.message),
    },
  }
}

export function parseItem(raw: unknown): SentItem | null {
  if (raw === null || typeof raw !== 'object') return null
  const r = raw as Record<string, unknown>
  const id = str(r.id)
  if (!id) return null
  const state = STATES.find((s) => s === r.state) ?? 'queued'
  return {
    id,
    createdAt: num(r.createdAt),
    category: CATS.find((c) => c === r.category) ?? 'other',
    text: str(r.text),
    senderKind: r.senderKind === 'agent' ? 'agent' : 'person',
    client: str(r.client),
    sender: str(r.sender),
    mine: r.mine === true,
    state,
    error: strOrNull(r.error),
    errorMessage: strOrNull(r.errorMessage),
    sentAt: typeof r.sentAt === 'number' ? r.sentAt : null,
    hasDiagnostics: r.hasDiagnostics === true,
    diagnostics: Array.isArray(r.diagnostics) ? parseSections(r.diagnostics) : null,
    hasScreenshot: r.hasScreenshot === true,
    screenshot: parseSentScreenshot(r.screenshot),
  }
}

/** The refusal's own line (`{error, message}` bodies), else the error's. */
export function refusalMessage(err: unknown): string {
  const body = (err as { body?: unknown } | null)?.body
  if (body && typeof body === 'object') {
    const m = (body as Record<string, unknown>).message
    if (typeof m === 'string' && m) return m
  }
  return err instanceof Error ? err.message : String(err)
}

export async function fetchFeedbackSettings(scope: ServerScope): Promise<FeedbackSettings> {
  return parseSettings(await daemonCliGet(scope, 'product-feedback/settings'))
}

export async function saveFeedbackSettings(
  scope: ServerScope,
  patch: Partial<Pick<FeedbackSettings, 'enabled' | 'agents' | 'agentDiagnostics'>> & { rememberDiagnostics?: boolean },
): Promise<FeedbackSettings> {
  return parseSettings(await daemonCliPost(scope, 'product-feedback/settings', patch))
}

/** A person's answer to the agent question, as one POST: `agents`,
 *  `agentPlatform` and `agentAttach` always together, so the daemon never
 *  sees the parts alone (409 `answer_agents_first`). No sends
 *  `{agents: false, agentPlatform: false, agentAttach: "none"}`. */
export function agentReportsBody(answer: AgentReportsAnswer, attach: readonly string[]): Record<string, unknown> {
  if (answer === 'off') return { agents: false, agentPlatform: false, agentAttach: 'none' }
  return { agents: true, agentPlatform: answer === 'all', agentAttach: attach.length ? [...attach] : 'none' }
}

export async function saveAgentReports(
  scope: ServerScope,
  answer: AgentReportsAnswer,
  attach: readonly string[],
): Promise<FeedbackSettings> {
  return parseSettings(await daemonCliPost(scope, 'product-feedback/settings', agentReportsBody(answer, attach)))
}

export async function collectDiagnostics(
  scope: ServerScope,
  args: { client: 'desktop' | 'web'; page: string | null; k2Version: string | null; includeClientFaults: boolean },
): Promise<DiagnosticsDraft> {
  const r = (await daemonCliPost(scope, 'product-feedback/diagnostics', args)) as Record<string, unknown>
  const draftId = str(r?.draftId)
  if (!draftId) throw new Error('The server answered without a preview.')
  return { draftId, sections: parseSections(r.sections), bytes: num(r.bytes) }
}

export interface SendArgs {
  /** "Still happening": the ticket this one follows (a closed report of the
   *  caller's). Only to a server with {@link PRODUCT_FEEDBACK_REPLIES_FEATURE}. */
  follows?: string | null
  category: FeedbackCategory
  text: string
  contactEmail: string | null
  client: 'desktop' | 'web'
  k2Version: string | null
  locale: string | null
  diagnostics: { draftId: string; drop: string[]; edited: Record<string, string> } | null
  /** The screenshot the person confirmed: the draft and the hash of the
   *  bytes they saw (the daemon refuses any other hash, 409
   *  `screenshot_changed`). Only to a server with
   *  {@link PRODUCT_FEEDBACK_SCREENSHOT_FEATURE}. */
  screenshot?: { draftId: string; sha256: string } | null
}

/** A saved report. `held` names why it waits (0.47.6: `needs_connect`, a
 *  server not paired with Connect yet) and `message` says it. */
export async function sendFeedback(
  scope: ServerScope,
  a: SendArgs,
): Promise<{ id: string; state: FeedbackState; held: string | null; message: string | null }> {
  const body: Record<string, unknown> = { category: a.category, text: a.text, client: a.client }
  if (a.contactEmail) body.contactEmail = a.contactEmail
  if (a.k2Version) body.k2Version = a.k2Version
  if (a.locale) body.locale = a.locale
  if (a.diagnostics) body.diagnostics = a.diagnostics
  if (a.screenshot) body.screenshot = { draftId: a.screenshot.draftId, sha256: a.screenshot.sha256 }
  if (a.follows) body.follows = a.follows
  const r = (await daemonCliPost(scope, 'product-feedback/send', body)) as Record<string, unknown>
  const id = str(r?.id)
  if (!id) throw new Error('The server answered without an id.')
  return { id, state: STATES.find((s) => s === r.state) ?? 'queued', held: strOrNull(r.held), message: strOrNull(r.message) }
}

export async function listSent(scope: ServerScope): Promise<{ items: SentItem[]; all: boolean }> {
  const r = (await daemonCliGet(scope, 'product-feedback/list', { limit: 100 })) as Record<string, unknown>
  const items = Array.isArray(r?.items) ? r.items.map(parseItem).filter((i): i is SentItem => i !== null) : []
  return { items, all: r?.all === true }
}

export async function showSent(scope: ServerScope, id: string): Promise<SentItem | null> {
  const r = (await daemonCliGet(scope, 'product-feedback/show', { id })) as Record<string, unknown>
  return parseItem(r?.item)
}

export async function retrySent(scope: ServerScope, id: string): Promise<void> {
  await daemonCliPost(scope, 'product-feedback/retry', { id })
}

export async function cancelSent(scope: ServerScope, id: string): Promise<void> {
  await daemonCliPost(scope, 'product-feedback/cancel', { id })
}

function parseDraft(r: Record<string, unknown> | null | undefined): ScreenshotDraft {
  const draftId = str(r?.draftId)
  const sha256 = str(r?.sha256)
  if (!draftId || !SHA256_HEX.test(sha256)) throw new Error('The server answered without the screenshot.')
  return {
    draftId,
    sha256,
    bytes: num(r?.bytes),
    width: num(r?.width),
    height: num(r?.height),
    source: source(r?.source),
    capture: capture(r?.capture),
    expiresAt: num(r?.expiresAt),
  }
}

function parseImage(r: Record<string, unknown> | null | undefined): ScreenshotImage {
  const dataUrl = str(r?.dataUrl)
  const sha256 = str(r?.sha256)
  if (!dataUrl.startsWith('data:image/png;base64,') || !SHA256_HEX.test(sha256)) {
    throw new Error('The server answered without the picture.')
  }
  return {
    dataUrl,
    sha256,
    bytes: num(r?.bytes),
    width: num(r?.width),
    height: num(r?.height),
    source: source(r?.source),
    capture: capture(r?.capture),
  }
}

/** Upload the flattened PNG (base64, or a `data:image/png;base64,` URL) as
 *  a draft on the window's server. People only (a passport is refused,
 *  403 `screenshot_people_only`). A window picture says how it was taken;
 *  a file has no `capture`. */
export async function uploadScreenshot(
  scope: ServerScope,
  a: { image: string; source: 'window'; capture: ScreenshotCapture } | { image: string; source: 'file' },
): Promise<ScreenshotDraft> {
  const body: Record<string, unknown> = { image: a.image, source: a.source }
  if (a.source === 'window') body.capture = a.capture
  return parseDraft((await daemonCliPost(scope, 'product-feedback/screenshot', body)) as Record<string, unknown>)
}

/** The draft's stored bytes: what the final-picture view shows. */
export async function fetchScreenshotDraft(scope: ServerScope, draftId: string): Promise<ScreenshotImage> {
  return parseImage((await daemonCliGet(scope, 'product-feedback/screenshot', { draftId })) as Record<string, unknown>)
}

/** A row's picture while the server still keeps it (queued or failed). */
export async function fetchSentScreenshot(scope: ServerScope, id: string): Promise<ScreenshotImage> {
  return parseImage((await daemonCliGet(scope, 'product-feedback/screenshot', { id })) as Record<string, unknown>)
}

/** Remove: the server forgets the draft. Whether it was still there. */
export async function forgetScreenshot(scope: ServerScope, draftId: string): Promise<boolean> {
  const r = (await daemonCliPost(scope, 'product-feedback/screenshot/forget', { draftId })) as Record<string, unknown>
  return r?.forgotten === true
}

// ── the makers' news (docs/product-feedback-replies-v1.md, 0.46.20) ────

/** A report's status as the makers set it. `unknown`: a word this client
 *  doesn't know yet (the line the server gives is still shown). */
export type FeedbackStatus = 'received' | 'need_more_info' | 'planned' | 'fixed' | 'wont_fix' | 'duplicate' | 'unknown'
const FEEDBACK_STATUSES: readonly FeedbackStatus[] = ['received', 'need_more_info', 'planned', 'fixed', 'wont_fix', 'duplicate']
/** The statuses that close a report (it takes no answer; "Still happening"). */
export const CLOSED_STATUSES: readonly FeedbackStatus[] = ['fixed', 'wont_fix', 'duplicate']

export interface FeedbackReply {
  replyId: string
  /** `reply`: a message (maybe with a status change); `status`: only the
   *  status changed (no author or text). */
  kind: 'reply' | 'status'
  createdAt: number
  author: string
  text: string
  status: FeedbackStatus
  /** "Fixed in 0.46.21", as the server words it. */
  statusLine: string
  unread: boolean
}

/** An answer from this server to the makers. */
export interface FeedbackAnswer {
  messageId: string
  createdAt: number
  text: string
  state: FeedbackState
  errorMessage: string | null
}

export interface ReplyTicket {
  ticketId: string
  /** The outbox row it answers (`pf_…`): the Sent row it belongs under. */
  clientId: string
  status: FeedbackStatus | null
  statusLine: string | null
  closed: boolean
  /** This person may answer it now (sent, not closed). */
  canReply: boolean
  unread: number
  /** What was sent, while the server still keeps it. */
  feedback: { id: string; text: string; category: FeedbackCategory; createdAt: number } | null
  replies: FeedbackReply[]
  answers: FeedbackAnswer[]
}

export interface RepliesAnswer {
  tickets: ReplyTicket[]
  unread: number
  /** The server stopped asking because the makers blocked it (403
   *  box_blocked): the line to show. */
  blockedMessage: string | null
}

function feedbackStatus(v: unknown): FeedbackStatus {
  return FEEDBACK_STATUSES.find((s) => s === v) ?? 'unknown'
}

/** A status as people read it, when the server gave no line. */
export function statusLine(status: FeedbackStatus, version: string | null = null): string {
  switch (status) {
    case 'received':
      return 'Received'
    case 'need_more_info':
      return 'Needs more from you'
    case 'planned':
      return version ? `Planned for ${version}` : 'Planned'
    case 'fixed':
      return version ? `Fixed in ${version}` : 'Fixed'
    case 'wont_fix':
      return 'Won’t fix'
    case 'duplicate':
      return 'Duplicate'
    case 'unknown':
      return 'Updated'
  }
}

/** The replies answer, read defensively (a ticket without an id, or with
 *  neither news nor answers, is left out; a message without text too). */
export function parseReplies(raw: unknown): RepliesAnswer {
  const r = (raw ?? {}) as Record<string, unknown>
  const tickets: ReplyTicket[] = []
  for (const t of Array.isArray(r.tickets) ? r.tickets : []) {
    if (!t || typeof t !== 'object') continue
    const o = t as Record<string, unknown>
    const ticketId = str(o.ticketId)
    if (!ticketId) continue
    const replies: FeedbackReply[] = []
    for (const x of Array.isArray(o.replies) ? o.replies : []) {
      if (!x || typeof x !== 'object') continue
      const y = x as Record<string, unknown>
      const replyId = str(y.replyId)
      const kind = y.kind === 'status' ? 'status' : 'reply'
      const text = str(y.text)
      if (!replyId || (kind === 'reply' && !text)) continue
      const status = feedbackStatus(y.status)
      replies.push({
        replyId,
        kind,
        createdAt: num(y.createdAt),
        author: kind === 'reply' ? str(y.author) || `${PRODUCT_NAME} team` : '',
        text: kind === 'reply' ? text : '',
        status,
        statusLine: str(y.statusLine) || statusLine(status, strOrNull(y.version)),
        unread: y.unread === true,
      })
    }
    const answers: FeedbackAnswer[] = []
    for (const x of Array.isArray(o.answers) ? o.answers : []) {
      if (!x || typeof x !== 'object') continue
      const y = x as Record<string, unknown>
      const messageId = str(y.messageId)
      if (!messageId) continue
      answers.push({
        messageId,
        createdAt: num(y.createdAt),
        text: str(y.text),
        state: STATES.find((s) => s === y.state) ?? 'queued',
        errorMessage: strOrNull(y.errorMessage),
      })
    }
    if (replies.length === 0 && answers.length === 0) continue
    const f = o.feedback && typeof o.feedback === 'object' ? (o.feedback as Record<string, unknown>) : null
    const status = o.status === null || o.status === undefined ? null : feedbackStatus(o.status)
    tickets.push({
      ticketId,
      clientId: str(o.clientId),
      status,
      statusLine: strOrNull(o.statusLine) ?? (status ? statusLine(status, strOrNull(o.statusVersion)) : null),
      closed: o.closed === true,
      canReply: o.canReply === true,
      unread: replies.filter((x) => x.unread).length,
      feedback:
        f && str(f.id)
          ? { id: str(f.id), text: str(f.text), category: CATS.find((c) => c === f.category) ?? 'other', createdAt: num(f.createdAt) }
          : null,
      replies,
      answers,
    })
  }
  const fetch = (r.fetch ?? {}) as Record<string, unknown>
  const blockedMessage = fetch.blocked === true ? strOrNull(fetch.message) ?? `${COMPANY_NAME} blocked this server’s feedback.` : null
  return { tickets, unread: tickets.reduce((n, t) => n + t.unread, 0), blockedMessage }
}

/** Answer the makers about a sent report (`POST reply`): the server keeps
 *  it and sends it at once. */
export async function sendReply(scope: ServerScope, id: string, text: string): Promise<{ messageId: string; state: FeedbackState }> {
  const r = (await daemonCliPost(scope, 'product-feedback/reply', { id, text })) as Record<string, unknown>
  const messageId = str(r?.messageId)
  if (!messageId) throw new Error('The server answered without a message id.')
  return { messageId, state: STATES.find((s) => s === r.state) ?? 'queued' }
}

/** The longest answer, in bytes (the daemon's limit). */
export const MAX_REPLY_BYTES = 4000

/** The replies this caller may read (the daemon's rule). `open`: this
 *  window's first read, so the server asks K2 for new ones soon. */
export async function fetchReplies(scope: ServerScope, opts?: { open?: boolean; unread?: boolean }): Promise<RepliesAnswer> {
  const params: Record<string, string> = {}
  if (opts?.open) params.open = '1'
  if (opts?.unread) params.unread = '1'
  return parseReplies(await daemonCliGet(scope, 'product-feedback/replies', params))
}

/** Mark these replies read for the caller (the ones it can read only). */
export async function markRepliesRead(scope: ServerScope, replyIds: readonly string[]): Promise<number> {
  if (replyIds.length === 0) return 0
  const r = (await daemonCliPost(scope, 'product-feedback/replies/read', { replyIds: [...replyIds] })) as Record<string, unknown>
  return num(r?.unread)
}

/** The chip a ticket's status shows: the server's line ("Fixed in
 *  0.46.21"), toned by the status. */
export function ticketChip(t: Pick<ReplyTicket, 'status' | 'statusLine'>): { label: string; tone: 'muted' | 'ok' | 'warn' | 'error' } {
  const label = t.statusLine ?? (t.status ? statusLine(t.status) : 'No answer yet')
  switch (t.status) {
    case 'fixed':
      return { label, tone: 'ok' }
    case 'need_more_info':
    case 'planned':
      return { label, tone: 'warn' }
    default:
      return { label, tone: 'muted' }
  }
}

export type TextPart = { kind: 'text'; text: string } | { kind: 'link'; text: string; href: string }

const HTTPS_LINK = /https:\/\/[^\s<>"'`]+/g
const TRAILING = /[.,;:!?)\]}'"]+$/

/** A reply's text as plain parts, with `https://` links (only those)
 *  made links. Trailing punctuation stays text; a link that doesn't parse
 *  as an https URL with a host stays text. */
export function linkify(text: string): TextPart[] {
  const out: TextPart[] = []
  let at = 0
  for (const m of text.matchAll(HTTPS_LINK)) {
    const start = m.index ?? 0
    let link = m[0]
    const tail = TRAILING.exec(link)?.[0] ?? ''
    if (tail) link = link.slice(0, link.length - tail.length)
    let ok = false
    try {
      const u = new URL(link)
      ok = u.protocol === 'https:' && u.hostname !== ''
    } catch {
      ok = false
    }
    if (!ok) continue
    if (start > at) out.push({ kind: 'text', text: text.slice(at, start) })
    out.push({ kind: 'link', text: link, href: link })
    at = start + link.length
  }
  if (at < text.length) out.push({ kind: 'text', text: text.slice(at) })
  return out
}

/** "Copy as text" (PF7): what the person wrote, ready for an email. */
export function feedbackAsText(a: { category: FeedbackCategory; text: string; k2Version: string | null }): string {
  const lines = [`To: ${CONTACT_ADDRESS}`, `Feedback about ${PRODUCT_NAME} (${a.category})`]
  if (a.k2Version) lines.push(`${PRODUCT_NAME} ${a.k2Version}`)
  lines.push('', a.text.trim())
  return lines.join('\n')
}

/** The chip a Sent row shows. */
export function stateChip(state: FeedbackState): { label: string; tone: 'muted' | 'ok' | 'warn' | 'error' } {
  switch (state) {
    case 'queued':
      return { label: 'Queued', tone: 'muted' }
    case 'sending':
      return { label: 'Sending', tone: 'muted' }
    case 'sent':
      return { label: 'Sent', tone: 'ok' }
    case 'failed':
      return { label: 'Failed', tone: 'error' }
    case 'refused':
      return { label: 'Refused', tone: 'error' }
    case 'cancelled':
      return { label: 'Cancelled', tone: 'muted' }
  }
}

/** UTF-8 length (the daemon's limit is in bytes). */
export function utf8Bytes(s: string): number {
  return new TextEncoder().encode(s).length
}

/** Whether `edited` only deletes lines of `original` (the daemon refuses
 *  anything else, so the preview never offers it). */
export function onlyDeletesLines(original: string, edited: string): boolean {
  const orig = original.split('\n')
  let i = 0
  for (const line of edited.split('\n')) {
    while (i < orig.length && orig[i] !== line) i++
    if (i === orig.length) return false
    i++
  }
  return true
}
