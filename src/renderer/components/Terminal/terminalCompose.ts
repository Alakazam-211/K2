// Composer Phase 1b — pure helpers for the compose bar.
// Kept in their own module (no React, no daemon client, no stores) so the
// keybinding + MsgResponse→status mapping are unit-testable in isolation
// (fail-loud) without dragging in the host-aware fetch client.

import { isComposeSurfaceImagePath } from '@/lib/compose-surface-drop'

// ── Wire shape — mirrors `crates/k2-daemon/src/workspace_msg.rs::MsgResponse`
// (the canonical `{success, target_session_id, attempts, reason, hint}`
// JSON). The send-message route returns `success` / `pty_died` /
// `pty_stalled` from `send_message_to_session`, plus a `worker_join`
// failure shape if the blocking task panics (dispatcher.rs).
export interface MsgResponse {
  success: boolean
  target_session_id: string | null
  attempts: number
  reason: string | null
  hint: string | null
}

// ── Status lane state ────────────────────────────────────────────────
// Drives the small status row beneath the textarea:
//   injecting… → delivered ✓ / pty_died ⚠ / pty_stalled ⚠ (try again) / busy ⚠
export type ComposeStatus =
  | { kind: 'idle' }
  | { kind: 'injecting' }
  | { kind: 'delivered' }
  | { kind: 'pty_died'; hint: string | null }
  | { kind: 'pty_stalled'; hint: string | null }
  | { kind: 'busy'; reason: string | null; hint: string | null }
  | { kind: 'error'; message: string }

/**
 * Map a daemon `MsgResponse` onto the status-lane state. Pure + exported
 * so the mapping is unit-testable without rendering the component.
 *
 * `success` → delivered. Otherwise dispatch on the canonical reason code;
 * anything that is not `pty_died`/`pty_stalled` (e.g. the dispatcher's
 * `worker_join`) collapses to the generic `busy` lane so a new/unknown
 * reason code can never silently render as "delivered".
 */
export function mapMsgResponseToStatus(resp: MsgResponse): ComposeStatus {
  if (resp.success) return { kind: 'delivered' }
  switch (resp.reason) {
    case 'pty_died':
      return { kind: 'pty_died', hint: resp.hint }
    case 'pty_stalled':
      return { kind: 'pty_stalled', hint: resp.hint }
    default:
      return { kind: 'busy', reason: resp.reason, hint: resp.hint }
  }
}

/**
 * Enter = send, Shift+Enter = newline. Pure + exported so the keybinding
 * is unit-testable without a DOM. IME composition (`isComposing`) must
 * NOT submit — a CJK candidate-commit Enter is part of composing the
 * text, not a send.
 */
export function shouldSendOnKey(e: {
  key: string
  shiftKey: boolean
  isComposing: boolean
}): boolean {
  return e.key === 'Enter' && !e.shiftKey && !e.isComposing
}

/**
 * Esc / Ctrl+C / Ctrl+B from the compose box inject the same PTY bytes
 * the terminal would send. Compose stays focused — no focus flip.
 * Cmd+C is copy (not interrupt). Cmd+B is not STX.
 * Empty Enter/Return is a separate PTY CR (`composeEmptyEnterSequence`).
 * Mid-IME composition must not fire.
 */
export function composeInterruptSequence(e: {
  key: string
  ctrlKey: boolean
  metaKey: boolean
  altKey: boolean
  isComposing: boolean
}): string | null {
  if (e.isComposing) return null
  if (e.key === 'Escape' && !e.ctrlKey && !e.metaKey && !e.altKey) return '\x1b'
  if ((e.key === 'c' || e.key === 'C') && e.ctrlKey && !e.metaKey && !e.altKey) {
    return '\x03'
  }
  if ((e.key === 'b' || e.key === 'B') && e.ctrlKey && !e.metaKey && !e.altKey) {
    return '\x02'
  }
  return null
}

/**
 * Empty Enter/Return from compose injects CR into the PTY (confirm a
 * TUI prompt) without sending a message. Shift+Enter stays a newline;
 * a non-empty draft (or a selected slash command) still sends.
 */
export function composeEmptyEnterSequence(e: {
  key: string
  shiftKey: boolean
  isComposing: boolean
  canSend: boolean
}): string | null {
  if (e.canSend) return null
  if (!shouldSendOnKey(e)) return null
  return '\r'
}

/**
 * Composer 1c (D4) — renderer-hide predicate. The composer shows for every
 * person who can reach the room: the owner, and any login (Admin or Member)
 * on a remote server. Rosson 2026-10-16: people who log in can always
 * message agents — their role decides it on the daemon
 * (`authorize_send_message`), not the per-agent "Let agents on other
 * servers message this agent" switch, which covers federated agents only.
 * So the switch is deliberately NOT an input here. Only a view-only room
 * (which sends nothing to its server) hides the bar.
 */
export function composerPermitted(input: { readOnly: boolean }): boolean {
  return !input.readOnly
}

/**
 * Whether TerminalPane should mount the agent compose bar.
 *
 * Mount on the first paint (idle / spawning / connecting / ready / error)
 * so measure-first spawn sees the bar's real height — it is not a fixed
 * px (editor font size changes the row). Hide only on exited: the PTY
 * is gone. Send stays disabled until `sessionId` exists (the bar chrome
 * is still there). Soft-resync keeps the bar mounted (`ready` →
 * `connecting`) so focus/draft are not interrupted.
 */
export function shouldShowTerminalComposeBar(phase: {
  kind: string
  sessionId?: string
}): boolean {
  return phase.kind !== 'exited'
}

/** Raster/vector stills we can thumbnail in the composer (not PDF). */
export function isComposePreviewImagePath(path: string): boolean {
  return isComposeSurfaceImagePath(path)
}

/** Strip compose-drop quoting (`'path with space.png'` or backslash escapes). */
export function unquoteComposePath(token: string): string {
  const t = token.trim()
  if (t.length >= 2 && ((t.startsWith("'") && t.endsWith("'")) || (t.startsWith('"') && t.endsWith('"')))) {
    return t.slice(1, -1)
  }
  return t.replace(/\\(.)/g, '$1')
}

/**
 * Image file paths currently sitting in the compose draft (quoted or bare).
 * Order preserved; duplicates dropped.
 */
export function extractImagePathsFromDraft(draft: string): string[] {
  const found: string[] = []
  const seen = new Set<string>()
  const push = (raw: string) => {
    const p = unquoteComposePath(raw)
    if (!isComposePreviewImagePath(p) || seen.has(p)) return
    seen.add(p)
    found.push(p)
  }
  const quoted = /'([^']+)'/g
  let m: RegExpExecArray | null
  while ((m = quoted.exec(draft)) !== null) push(m[1])
  const unquoted =
    /(?:^|[\s])((?:\/|[A-Za-z]:\\)[^\s']+\.(?:png|jpe?g|gif|webp|bmp|heic|heif|svg))\b/gi
  while ((m = unquoted.exec(draft)) !== null) push(m[1])
  return found
}

/** Drop one attached path (quoted or bare) from the draft. */
export function removePathFromDraft(draft: string, path: string): string {
  const escaped = path.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  let next = draft.replace(new RegExp(`\\s*'${escaped}'\\s*`, 'g'), ' ')
  next = next.replace(new RegExp(`(?:^|\\s)${escaped}(?=\\s|$)`, 'g'), ' ')
  return next.replace(/[ \t]+/g, ' ').trim()
}

/** Composer `/` picker — only these two go out as a `command` field. */
export const COMPOSE_SLASH_COMMANDS = [
  { command: '/compact', title: 'compact context' },
  { command: '/goal', title: 'set a goal' },
] as const

export type ComposeSlashCommandItem = (typeof COMPOSE_SLASH_COMMANDS)[number]
export type ComposeSlashCommand = ComposeSlashCommandItem['command']

/** `/model` (0.46.13): in the `/` menu, but not a command that rides a
 *  message: it opens the model picker (`useComposeModel`), and the daemon
 *  switches this chat only (`POST /cli/sessions/model`). */
export const COMPOSE_MODEL_COMMAND = '/model'

/** One `/` menu row: a command that rides the message, or `/model`. */
export interface ComposeSlashMenuItem {
  readonly command: string
  readonly title: string
}

/** The `/` menu: the two message commands, then `/model`. */
export const COMPOSE_SLASH_MENU: readonly ComposeSlashMenuItem[] = [
  ...COMPOSE_SLASH_COMMANDS,
  { command: COMPOSE_MODEL_COMMAND, title: 'switch model' },
]

/** [`filterComposeSlashCommands`] over the whole `/` menu (`/model` too). */
export function filterComposeSlashMenu(query: string): readonly ComposeSlashMenuItem[] {
  const q = query.trim().toLowerCase()
  if (!q || q === '/') return COMPOSE_SLASH_MENU
  const needle = q.startsWith('/') ? q : `/${q}`
  return COMPOSE_SLASH_MENU.filter((item) => item.command.startsWith(needle))
}

/** `/model ` typed (the word and a space, maybe a search after it): the
 *  picker's search text (`/model op` → `op`). Null otherwise: `/model`
 *  alone is still the `/` menu's typeahead; `/modelx` is nothing. */
export function composeModelTyped(draft: string): string | null {
  const m = /^\/model\s([\s\S]*)$/i.exec(draft)
  return m ? m[1].trim() : null
}

/**
 * Normalize a composer slash-command. Empty/whitespace → null. Optional
 * missing slash, case-insensitive exact match → canonical `/compact` or
 * `/goal`. Unknown (`/exit`, `/loop`, `/compact now`) → null (the daemon
 * 400s those; the picker never offers them).
 */
export function normalizeComposeSlashCommand(
  raw: string | null | undefined,
): ComposeSlashCommand | null {
  const trimmed = (raw ?? '').trim()
  if (!trimmed) return null
  const withSlash = (trimmed.startsWith('/') ? trimmed : `/${trimmed}`).toLowerCase()
  for (const item of COMPOSE_SLASH_COMMANDS) {
    if (item.command === withSlash) return item.command
  }
  return null
}

/**
 * First-token typeahead query. Menu opens only when the draft starts
 * with `/` and the user is still typing that token (no whitespace):
 * `^/[^\s]*$`. Mid-sentence `/tmp/foo` after other text, a leading
 * space (` /c`), or `/c more` must not open the picker.
 */
export function composeSlashTypeaheadQuery(draft: string): string | null {
  if (!/^\/[^\s]*$/.test(draft)) return null
  return draft
}

/**
 * Case-insensitive prefix filter on the command string. `'/'` and
 * empty → both commands. `'/c'` / `'comp'` → `/compact`. Unknown
 * prefixes (`'/x'`, `'/exit'`) → no matches.
 */
export function filterComposeSlashCommands(
  query: string,
): readonly ComposeSlashCommandItem[] {
  const q = query.trim().toLowerCase()
  if (!q || q === '/') return COMPOSE_SLASH_COMMANDS
  const needle = q.startsWith('/') ? q : `/${q}`
  return COMPOSE_SLASH_COMMANDS.filter((item) => item.command.startsWith(needle))
}

/** True when the draft is a typeahead query with at least one match. */
export function composeSlashMenuOpenFromDraft(draft: string): boolean {
  const query = composeSlashTypeaheadQuery(draft)
  if (query == null) return false
  return filterComposeSlashCommands(query).length > 0
}

/**
 * Strip the leading first-token slash word and any following
 * whitespace. Leaves a non-slash draft untouched.
 */
export function consumeComposeSlashToken(draft: string): string {
  return draft.replace(/^\/[^\s]*/, '').replace(/^\s+/, '')
}

/**
 * Exact unique command for the space-commit path. `/compact` / `/goal`
 * (optional trailing rest is ignored) → canonical command. Prefixes
 * (`/c`) and unknowns (`/exit`) → null.
 */
export function composeSlashExactCommand(query: string): ComposeSlashCommand | null {
  const token = query.match(/^\/[^\s]*/)?.[0]
  if (!token || token === '/') return null
  return normalizeComposeSlashCommand(token)
}

/**
 * Space after an exact unique command (/compact or /goal plus a
 * trailing space and optional remainder). A non-exact prefix plus
 * space (e.g. /c) does not commit.
 */
export function composeSlashSpaceCommit(draft: string): {
  command: ComposeSlashCommand
  remainder: string
} | null {
  if (!/^\/[^\s]+ /.test(draft)) return null
  const command = composeSlashExactCommand(draft)
  if (!command) return null
  return { command, remainder: consumeComposeSlashToken(draft) }
}

export type ComposeSlashMenuKeyResult =
  | { kind: 'close' }
  | { kind: 'move'; highlight: number }
  | { kind: 'select' }

/**
 * Menu-open key path. Must run before send (Enter) and before
 * compose send-history (ArrowUp/ArrowDown). No wrap; 0 matches does
 * not steal Enter.
 */
export function composeSlashMenuKeyAction(input: {
  menuOpen: boolean
  matchCount: number
  highlight: number
  key: string
  shiftKey?: boolean
  isComposing?: boolean
}): ComposeSlashMenuKeyResult | null {
  if (!input.menuOpen) return null
  if (input.key === 'Escape') return { kind: 'close' }
  if (input.matchCount < 1) return null
  if (input.key === 'ArrowDown') {
    return {
      kind: 'move',
      highlight: Math.min(input.highlight + 1, input.matchCount - 1),
    }
  }
  if (input.key === 'ArrowUp') {
    return {
      kind: 'move',
      highlight: Math.max(input.highlight - 1, 0),
    }
  }
  if (input.key === 'Enter' && !input.shiftKey && !input.isComposing) {
    return { kind: 'select' }
  }
  return null
}

/** Keyboard highlight when the menu opens: the already-selected command, else 0. */
export function composeSlashInitialHighlight(
  matches: readonly { command: string }[],
  selected: string | null | undefined,
): number {
  if (matches.length === 0) return 0
  if (!selected) return 0
  const i = matches.findIndex((m) => m.command === selected)
  return i >= 0 ? i : 0
}

/** Empty draft + selected slash command + Backspace/Delete → clear the command. */
export function composeSlashBackspaceClearsCommand(input: {
  draft: string
  command: string | null | undefined
  key: string
  isComposing?: boolean
}): boolean {
  if (input.isComposing) return false
  if (input.key !== 'Backspace' && input.key !== 'Delete') return false
  if (input.draft.length > 0) return false
  return normalizeComposeSlashCommand(input.command) != null
}

/** Send is allowed when the draft is non-empty OR a command is selected. */
export function composeCanSend(input: {
  draft: string
  sending: boolean
  command?: string | null
}): boolean {
  if (input.sending) return false
  if (input.draft.trim().length > 0) return true
  return normalizeComposeSlashCommand(input.command) != null
}

/** Placeholder for the docked compose bar. Uses the workspace agent name
 *  when we have one; otherwise the generic "the agent". */
export function composeMessagePlaceholder(agentName: string | undefined | null): string {
  const name = (agentName ?? '').trim()
  return name ? `Message ${name}` : 'Message the agent'
}

/** The placeholder cut to one line of `width` px with an ellipsis, by
 *  `measure` (the box's own font). A textarea's placeholder can't take
 *  `text-overflow` (it wraps, or clips mid-letter), so the words are cut
 *  here. Unmeasured (width 0: hidden, or no layout) it stays whole. */
export function fitComposePlaceholder(text: string, width: number, measure: (s: string) => number): string {
  if (!(width > 0) || measure(text) <= width) return text
  const ell = '…'
  let lo = 0
  let hi = text.length
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2)
    if (measure(text.slice(0, mid).trimEnd() + ell) <= width) lo = mid
    else hi = mid - 1
  }
  return lo > 0 ? text.slice(0, lo).trimEnd() + ell : ell
}

/** A Thread send made before the Thread has its address waits, and its
 *  Send says so. */
export function composeWaitingLabel(name: string | null | undefined): string {
  const n = (name ?? '').trim()
  return n ? `Sends when ${n} is ready` : 'Sends when the agent is ready'
}

/** A waiting Thread send that gave up (THREAD_ADDR_WAIT_MS): who, and why
 *  in plain words (the address lookup's `overlayAddrProblem`). */
export function composeThreadUnreachableText(
  name: string | null | undefined,
  why: string | null | undefined,
): string {
  const n = (name ?? '').trim()
  const who = n ? `${n}'s` : "the agent's"
  const reason = (why ?? '').trim().replace(/[.\s]+$/, '') || 'its address never came'
  return `Can't reach ${who} Thread: ${reason}.`
}

/** Resolve the Agents-list name for this pane's workspace path. */
export function composeAgentNameFromProjects(
  projects: Array<{
    path: string
    name: string
    workspaces?: Array<{ worktreePath: string | null }>
  }>,
  workspacePath: string,
): string {
  if (!workspacePath) return ''
  const exact = projects.find((p) => p.path === workspacePath)
  if (exact?.name?.trim()) return exact.name.trim()
  for (const p of projects) {
    if (p.workspaces?.some((w) => w.worktreePath === workspacePath) && p.name?.trim()) {
      return p.name.trim()
    }
  }
  return ''
}

/** Wire shape of `GET /cli/terminal/compose-history`. */
export interface ComposeHistoryItem {
  id: string
  body: string
  author: string
  created_at: number
}

/**
 * localStorage key for the box's caret: beside its saved draft (`draftKey`,
 * already split per Thread or terminal box and per server). The caret was
 * once kept under `k2:composer:caret:<owner>`, one key for an agent's
 * Thread box AND its terminal box, so the empty terminal box's caret 0 put
 * the Thread box's caret at the start of its words (0.47.0).
 */
export function composeCaretStorageKey(draftKey: string): string {
  return `${draftKey}:caret`
}

/** The old shared key (before 0.47.0): never read, only removed. */
export function legacyComposeCaretStorageKey(draftOwner: string): string {
  return `k2:composer:caret:${draftOwner}`
}

/** A short hash of the words a caret was saved for (FNV-1a, 32 bits). */
export function composeCaretTextHash(text: string): string {
  let h = 0x811c9dc5
  for (let i = 0; i < text.length; i++) {
    h ^= text.charCodeAt(i)
    h = Math.imul(h, 0x01000193)
  }
  return (h >>> 0).toString(36)
}

export function clampComposeCaret(offset: number, textLen: number): number {
  if (!Number.isFinite(offset)) return textLen
  return Math.max(0, Math.min(textLen, Math.floor(offset)))
}

/**
 * The caret saved for exactly these words, else the end of them (keep
 * typing). A caret saved for other words (another box, an older draft, a
 * send's empty box) is never put back.
 */
export function readComposeCaret(
  key: string,
  text: string,
): { start: number; end: number } {
  const textLen = text.length
  const fallback = { start: textLen, end: textLen }
  if (!key) return fallback
  try {
    const raw = localStorage.getItem(composeCaretStorageKey(key))
    if (!raw) return fallback
    const parsed = JSON.parse(raw) as { start?: unknown; end?: unknown; len?: unknown; hash?: unknown }
    if (parsed.len !== textLen || parsed.hash !== composeCaretTextHash(text)) return fallback
    const start = clampComposeCaret(Number(parsed.start), textLen)
    const end = clampComposeCaret(Number(parsed.end), textLen)
    return { start, end: Math.max(start, end) }
  } catch {
    return fallback
  }
}

/** Saves the caret with the words it belongs to. An empty box saves none. */
export function writeComposeCaret(
  key: string,
  start: number,
  end: number,
  text: string,
): void {
  if (!key) return
  if (text.length === 0) {
    clearComposeCaret(key)
    return
  }
  try {
    const s = clampComposeCaret(start, text.length)
    const e = clampComposeCaret(end, text.length)
    localStorage.setItem(
      composeCaretStorageKey(key),
      JSON.stringify({ start: s, end: Math.max(s, e), len: text.length, hash: composeCaretTextHash(text) }),
    )
  } catch {
    /* storage disabled */
  }
}

export function clearComposeCaret(key: string): void {
  if (!key) return
  try {
    localStorage.removeItem(composeCaretStorageKey(key))
  } catch {
    /* storage disabled */
  }
}

/**
 * Compose-bar send-history key. ArrowUp recalls only when the caret is
 * collapsed at offset 0. Mid-draft Up returns null so the caret can
 * move. ArrowDown always reports `newer`; the caller no-ops at draft
 * index `-1` (does not preventDefault).
 */
export function composeHistoryKeyAction(input: {
  key: string
  selectionStart: number | null
  selectionEnd: number | null
}): 'older' | 'newer' | null {
  if (input.key === 'ArrowUp') {
    if (input.selectionStart === 0 && input.selectionEnd === 0) return 'older'
    return null
  }
  if (input.key === 'ArrowDown') return 'newer'
  return null
}

/**
 * Walk compose send history. `index` `-1` is the pre-Up draft;
 * `0` is newest. `items` is newest-first. `draft` is the stashed
 * pre-Up text (or empty) restored when walking back to `-1`.
 */
export function applyComposeHistoryNav(input: {
  action: 'older' | 'newer'
  index: number
  draft: string
  items: readonly string[]
}): { index: number; text: string; preventDefault: boolean } {
  const { action, index, draft, items } = input
  if (items.length === 0) {
    return { index: -1, text: draft, preventDefault: false }
  }
  if (action === 'older') {
    const next = index < 0 ? 0 : Math.min(index + 1, items.length - 1)
    return { index: next, text: items[next] ?? draft, preventDefault: true }
  }
  if (index < 0) {
    return { index: -1, text: draft, preventDefault: false }
  }
  if (index === 0) {
    return { index: -1, text: draft, preventDefault: true }
  }
  const next = index - 1
  return { index: next, text: items[next] ?? draft, preventDefault: true }
}

/** Cap before the compose textarea scrolls internally. */
export const COMPOSE_TEXTAREA_MAX_HEIGHT = 160

/**
 * Pixel height for the compose textarea. Empty draft stays one line —
 * never let the placeholder wrap drive `scrollHeight` (cold start /
 * hidden tabs / narrow first layout inflate to the max cap).
 */
export function composeTextareaHeight(opts: {
  value: string
  scrollHeight: number
  fontSize: number
  maxHeight?: number
}): number {
  const font = opts.fontSize > 0 ? opts.fontSize : 13
  const singleLine = Math.round(font * 1.4 + 8)
  const cap = opts.maxHeight ?? COMPOSE_TEXTAREA_MAX_HEIGHT
  if (!opts.value) return singleLine
  return Math.min(Math.max(opts.scrollHeight, singleLine), cap)
}

/**
 * Scrollbar after a compose height measurement. Hidden below the cap —
 * the box fits, and a resting gutter is what made WKWebView wrap early.
 * `auto` only when the chosen height is the cap and the text can scroll.
 */
export function composeTextareaOverflowY(opts: {
  value: string
  scrollHeight: number
  fontSize: number
  maxHeight?: number
}): 'hidden' | 'auto' {
  const height = composeTextareaHeight(opts)
  const cap = opts.maxHeight ?? COMPOSE_TEXTAREA_MAX_HEIGHT
  return height >= cap ? 'auto' : 'hidden'
}

type ComposeAutosizeEl = {
  value: string
  readonly scrollHeight: number
  style: { height: string; overflowY: string }
  /** The box around the field: held at its height while measuring. */
  readonly parentElement?: { readonly offsetHeight: number; style: { minHeight: string } } | null
}

/**
 * Size the compose textarea from its content.
 * Measure with the gutter hidden and height 0 so wrap width stays the
 * resting width (`height: auto` plus `overflow-y: auto` reserves a
 * scrollbar before `scrollHeight` is read). Empty drafts never read
 * `scrollHeight` — `composeTextareaHeight` ignores it on purpose.
 *
 * The field's parent is held at its height while the field is at 0
 * (ZenCompose does the same). Without it, reading `scrollHeight` lays the
 * page out with the box collapsed: a message list above it grows, the
 * browser clamps that list's `scrollTop` to its new (smaller) maximum, and
 * when the box grows back the list has lost the box's height off its
 * bottom. On every keystroke: a ticket's discussion jumped up to the top
 * of the last message while typing (Rosson 2026-10-24).
 */
export function applyComposeTextareaAutosize(el: ComposeAutosizeEl, fontSize: number): void {
  if (!el.value) {
    const empty = { value: '', scrollHeight: 0, fontSize }
    el.style.height = `${composeTextareaHeight(empty)}px`
    el.style.overflowY = composeTextareaOverflowY(empty)
    return
  }
  const box = el.parentElement ?? null
  const held = box ? box.style.minHeight : ''
  if (box) box.style.minHeight = `${box.offsetHeight}px`
  el.style.overflowY = 'hidden'
  el.style.height = '0px'
  const measured = { value: el.value, scrollHeight: el.scrollHeight, fontSize }
  el.style.height = `${composeTextareaHeight(measured)}px`
  el.style.overflowY = composeTextareaOverflowY(measured)
  if (box) box.style.minHeight = held
}
