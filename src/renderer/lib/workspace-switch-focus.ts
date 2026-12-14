// After a workspace switch, focus the input the user asked for
// (Settings → Workspaces / Agents → Workspace settings → "When moving between workspaces,
// auto-select").
//
// The compose bar only mounts once the terminal pane is ready/connecting
// with a sessionId — often later than restoreWorkspace(). The App.tsx
// 200ms "refocus terminal" poll used to win that race. Composer mode
// must NOT fall back to the terminal until we have given the bar time
// to appear, and the idle/click steal paths must honor the same pref.
//
// One rule everywhere (Agents switch, Home entry/pick/⌘N, the compose
// bar's own mount): "Message agent" goes to the Thread's composer when the
// Thread is open for that agent, else the agent message box. Never while
// a dialog is open or the user is typing in some other field; `off` moves
// nothing.
//
// The watch after a switch only moves focus when the room itself changes
// (a compose bar mounts); a name tip, tooltip or popover mounting is not a
// page change. And the moment the user moves focus themselves (a key or a
// pointer, then focus lands somewhere), the pending auto-focus is dropped:
// keyboard-focusing a Home group icon must not jump to the message box.

import { usePageViewStore, isRoomPage } from '@/stores/page-view'
import { useSettingsStore } from '@/stores/settings'
import { useCommandPaletteStore } from '@/stores/command-palette'
import { useRunningAgentsStore } from '@/stores/running-agents'
import { dialogOnTop } from '@/lib/dialog-keys'

let applyGen = 0
let observer: MutationObserver | null = null
let observerTimer: ReturnType<typeof setTimeout> | null = null
let removeUserFocusGuard: (() => void) | null = null
/** True while this module calls `.focus()`, so the guard can tell our own
 *  focus moves from the user's. */
let selfFocusing = false

function focusOwn(el: HTMLElement): void {
  selfFocusing = true
  try {
    el.focus()
  } finally {
    selfFocusing = false
  }
}

/** How long one apply keeps watching for a late compose bar (a remote
 *  room's Thread loads over the network). After that, a bar that mounts
 *  later does not pull the caret away from whatever the user picked. */
export const COMPOSE_WATCH_MS = 10_000

/** Walk ancestors. Inactive tabs stay mounted under `display:none` /
 *  `aria-hidden` (TerminalArea). getComputedStyle on the textarea itself
 *  is still `inline`/`block` — you have to look up. Focusing those bars
 *  sends keystrokes to a hidden session (looks like “another workspace”). */
export function isEffectivelyHidden(el: Element | null): boolean {
  let node: HTMLElement | null = el instanceof HTMLElement ? el : null
  while (node) {
    if (node.getAttribute('aria-hidden') === 'true') return true
    if (node.hidden || node.style.display === 'none') return true
    try {
      const style = window.getComputedStyle(node)
      if (style.display === 'none' || style.visibility === 'hidden') return true
    } catch {
      /* jsdom / detached */
    }
    node = node.parentElement
  }
  return false
}

const THREAD_COMPOSE_SLOT = '[data-testid="agent-session-thread-compose-slot"]'
const THREAD_COMPOSE_TEXTAREA = `${THREAD_COMPOSE_SLOT} [data-compose-bar] textarea`
const COMPOSE_TEXTAREA = '[data-compose-bar] textarea'

function firstVisibleTextarea(
  root: ParentNode,
  selector: string,
): HTMLTextAreaElement | null {
  const nodes = root.querySelectorAll(selector)
  for (const el of nodes) {
    if (!(el instanceof HTMLTextAreaElement)) continue
    if (isEffectivelyHidden(el)) continue
    return el
  }
  return null
}

/** Visible Message-the-agent box. Split mounts PTY compose first, then
 *  Thread — prefer the Thread-column bar when that slot is on screen. */
export function findVisibleComposeTextarea(
  root: ParentNode = document,
): HTMLTextAreaElement | null {
  return (
    firstVisibleTextarea(root, THREAD_COMPOSE_TEXTAREA) ??
    firstVisibleTextarea(root, COMPOSE_TEXTAREA)
  )
}

/** Click on Thread compose-slot padding (not the textarea) should still
 *  put the caret in the bar — App.tsx capture-click otherwise refocuses
 *  the terminal. Interactive children keep their own focus. */
export function focusThreadComposeSlotTextarea(
  slot: EventTarget | null,
  clickTarget: EventTarget | null,
): boolean {
  if (!(slot instanceof HTMLElement)) return false
  if (
    clickTarget instanceof Element &&
    clickTarget.closest('textarea, input, button, select, [contenteditable="true"]')
  ) {
    return false
  }
  const textarea = findVisibleComposeTextarea(slot)
  if (!textarea) return false
  textarea.focus()
  return true
}

function focusVisibleTerminal(): boolean {
  const terminals = document.querySelectorAll('[data-terminal-container]')
  for (const el of terminals) {
    if (!(el instanceof HTMLElement)) continue
    if (isEffectivelyHidden(el)) continue
    focusOwn(el)
    return true
  }
  return false
}

const MODAL_SELECTOR =
  '[aria-modal="true"], [role="dialog"], [role="alertdialog"], dialog[open]'

/** A dialog / popover is on screen (they mount only while open), or the
 *  command palette / running-agents overlay is up. */
export function isModalOpen(): boolean {
  if (useCommandPaletteStore.getState().isOpen) return true
  if (useRunningAgentsStore.getState().isOpen) return true
  if (typeof document === 'undefined') return false
  for (const el of document.querySelectorAll(MODAL_SELECTOR)) {
    if (!isEffectivelyHidden(el)) return true
  }
  return false
}

/** A dialog or a page is on top of the room: the cursor isn't put back in the
 *  terminal. */
export function roomIsCovered(): boolean {
  return dialogOnTop() || useSettingsStore.getState().settingsOpen || !isRoomPage(usePageViewStore.getState().page)
}

/** The caret is in a visible text field that is not a compose bar or a
 *  terminal (a search box, a rename field, a form): leave it there. A
 *  compose bar or terminal is ours to move (a switch away from it). */
export function isTypingElsewhere(): boolean {
  if (typeof document === 'undefined') return false
  const el = document.activeElement
  if (!(el instanceof HTMLElement) || el === document.body) return false
  const editable =
    el.tagName === 'INPUT' ||
    el.tagName === 'TEXTAREA' ||
    el.tagName === 'SELECT' ||
    el.isContentEditable
  if (!editable) return false
  if (el.closest('[data-compose-bar], [data-terminal-container]')) return false
  return !isEffectivelyHidden(el)
}

function shouldApply(): boolean {
  if (useSettingsStore.getState().settingsOpen) return false
  if (!isRoomPage(usePageViewStore.getState().page)) return false
  if (preferredWorkspaceSwitchFocus() === 'off') return false
  if (isModalOpen() || isTypingElsewhere()) return false
  return true
}

export function preferredWorkspaceSwitchFocus(): 'terminal' | 'composer' | 'off' {
  const pref = useSettingsStore.getState().workspaceSwitchFocus
  return pref === 'composer' || pref === 'off' ? pref : 'terminal'
}

/** Compose-bar mount (`TerminalComposeBar`): may this bar take the caret?
 *  Only with "Message agent", only when a switch could (no dialog, not
 *  typing elsewhere), and a PTY bar yields to a visible Thread composer in
 *  the same room (split view mounts both; Thread first). Focus already
 *  inside this bar (its stash drawer's list, a button) stays where it is:
 *  a session change with the stash open must not pull the keys away. */
export function composeBarMayTakeFocus(textarea: HTMLTextAreaElement): boolean {
  if (preferredWorkspaceSwitchFocus() !== 'composer') return false
  if (isEffectivelyHidden(textarea)) return false
  const active = typeof document === 'undefined' ? null : document.activeElement
  const bar = textarea.closest('[data-compose-bar]')
  if (bar && active instanceof HTMLElement && active !== textarea && bar.contains(active)) return false
  // Another message box on screen that the person is in keeps the caret:
  // a Thread box, or any box with words in it. A bar whose session arrives
  // (the terminal finishing loading under the Thread)
  // never takes the caret from the words being typed.
  if (
    active instanceof HTMLTextAreaElement &&
    active !== textarea &&
    active.closest('[data-compose-bar]') &&
    !isEffectivelyHidden(active) &&
    (active.value.length > 0 || active.closest(THREAD_COMPOSE_SLOT))
  ) {
    return false
  }
  if (isModalOpen() || isTypingElsewhere()) return false
  if (textarea.closest(THREAD_COMPOSE_SLOT)) return true
  // Thread first: the terminal's bar yields to a Thread box on screen in
  // the same pane, or in the same session body (the pinned Chat draws its
  // Thread column outside the terminal pane).
  for (const room of [textarea.closest('[data-terminal-pane-wrapper]'), textarea.closest('[data-testid="agent-session-terminal"]')]) {
    if (room && firstVisibleTextarea(room, THREAD_COMPOSE_TEXTAREA)) return false
  }
  return true
}

/** Files just attached to a Thread's box: the box takes the caret, at the
 *  end of its words, so the person can type (or press Return to send the
 *  files). Only `.focus()`: nothing scrolls, the pointer stays put. Not a
 *  hidden box (another tab or chat), not while a dialog is up (one opened
 *  while the file was on its way), not out of another text field or
 *  another agent's message box the person moved to meanwhile. Used by the
 *  desktop Thread box and the Zen box (Gardens). Returns whether it moved
 *  the caret. */
export function focusComposeAfterAttach(textarea: HTMLTextAreaElement | null): boolean {
  if (!textarea || !textarea.isConnected || isEffectivelyHidden(textarea)) return false
  if (isModalOpen()) return false
  const active = typeof document === 'undefined' ? null : document.activeElement
  // The box itself holding the caret is never "elsewhere" (a Zen box is a
  // text field outside `[data-compose-bar]`).
  if (active !== textarea && isTypingElsewhere()) return false
  if (
    active instanceof HTMLTextAreaElement &&
    active !== textarea &&
    active.closest('[data-compose-bar]') &&
    !isEffectivelyHidden(active)
  ) {
    return false
  }
  if (active !== textarea) textarea.focus({ preventScroll: true })
  const end = textarea.value.length
  textarea.setSelectionRange(end, end)
  return true
}

function dashPaneRoot(workspaceId: string): HTMLElement | null {
  if (typeof document === 'undefined') return null
  const escaped =
    typeof CSS !== 'undefined' && typeof CSS.escape === 'function'
      ? CSS.escape(workspaceId)
      : workspaceId.replace(/\\/g, '\\\\').replace(/"/g, '\\"')
  const el = document.querySelector(`[data-dash-pane-ws="${escaped}"]`)
  return el instanceof HTMLElement ? el : null
}

/** Projects dashboard ⌘1…⌘9 (and Esc-to-pane): focus the configured
 *  input **inside that pane**, not the first visible bar on the page.
 *  Composer pref never falls through to the kessel textarea. */
export function tryFocusPreferredInputInDashboardPane(workspaceId: string): boolean {
  const pane = dashPaneRoot(workspaceId)
  if (!pane || isEffectivelyHidden(pane)) return false
  // prd-projects-threads-v1 §3.3: an agent tile in Thread view takes the
  // keys in its Thread's message box; in Chatter view there is no input
  // (the pane just flashes), nor in Heartbeats. Terminal view goes on as
  // below.
  const tileView = (pane.hasAttribute('data-tile-view') ? pane : pane.querySelector('[data-tile-view]'))?.getAttribute('data-tile-view')
  if (tileView === 'chatter' || tileView === 'heartbeats') return false
  if (tileView === 'thread') {
    const textarea = firstVisibleTextarea(pane, THREAD_COMPOSE_TEXTAREA)
    if (!textarea) return false
    textarea.focus()
    return true
  }
  // Explicit pane gestures (⌘N, Esc-to-pane): `off` lands on the terminal.

  if (preferredWorkspaceSwitchFocus() === 'composer') {
    const textarea = findVisibleComposeTextarea(pane)
    if (!textarea) return false
    textarea.focus()
    return true
  }

  const terminals = pane.querySelectorAll('[data-terminal-container]')
  for (const el of terminals) {
    if (!(el instanceof HTMLElement)) continue
    if (isEffectivelyHidden(el)) continue
    el.focus()
    return true
  }
  const fallback = pane.querySelector('textarea')
  if (fallback instanceof HTMLTextAreaElement && !isEffectivelyHidden(fallback)) {
    fallback.focus()
    return true
  }
  return false
}

/** One-shot: focus the configured target if it is already in the DOM.
 *  Returns true when something was focused (or we should stop trying). */
export function tryFocusPreferredWorkspaceInput(): boolean {
  if (typeof document === 'undefined') return true
  if (!shouldApply()) return true

  if (preferredWorkspaceSwitchFocus() === 'composer') {
    const textarea = findVisibleComposeTextarea()
    if (textarea) {
      focusOwn(textarea)
      return true
    }
    return false
  }
  return focusVisibleTerminal()
}

function stopWatching(): void {
  if (observer) {
    observer.disconnect()
    observer = null
  }
  if (observerTimer !== null) {
    clearTimeout(observerTimer)
    observerTimer = null
  }
}

function stopUserFocusGuard(): void {
  if (removeUserFocusGuard) {
    removeUserFocusGuard()
    removeUserFocusGuard = null
  }
}

/** Drop everything still pending from the last apply. */
function cancelPendingSwitchFocus(): void {
  applyGen++
  stopWatching()
  stopUserFocusGuard()
}

/** For one apply's watch: once the user presses a key or a pointer and
 *  focus then lands anywhere we did not put it, the user chose where they
 *  are; cancel the pending moves. Focus moved by other code without a user
 *  gesture (a list restoring its own focus after the switch) does not
 *  count, so the composer still wins those. */
function startUserFocusGuard(gen: number): void {
  stopUserFocusGuard()
  let userInput = false
  const onUserInput = (): void => {
    userInput = true
  }
  const onFocusIn = (): void => {
    if (gen !== applyGen || selfFocusing || !userInput) return
    cancelPendingSwitchFocus()
  }
  const timer = setTimeout(() => {
    if (gen === applyGen) stopUserFocusGuard()
  }, COMPOSE_WATCH_MS)
  document.addEventListener('keydown', onUserInput, true)
  document.addEventListener('pointerdown', onUserInput, true)
  document.addEventListener('mousedown', onUserInput, true)
  document.addEventListener('focusin', onFocusIn, true)
  removeUserFocusGuard = () => {
    clearTimeout(timer)
    document.removeEventListener('keydown', onUserInput, true)
    document.removeEventListener('pointerdown', onUserInput, true)
    document.removeEventListener('mousedown', onUserInput, true)
    document.removeEventListener('focusin', onFocusIn, true)
  }
}

/** Did this batch of DOM changes bring a compose bar (or its textarea)
 *  onto the page? Name tips, tooltips and popovers portalled into body
 *  are not a page change. */
function addsComposeBar(records: MutationRecord[]): boolean {
  for (const record of records) {
    for (const node of record.addedNodes) {
      if (!(node instanceof Element)) continue
      if (node.matches(COMPOSE_TEXTAREA) || node.querySelector(COMPOSE_TEXTAREA)) return true
    }
  }
  return false
}

function watchForComposeBar(gen: number): void {
  stopWatching()
  if (typeof MutationObserver === 'undefined' || !document.body) return
  observer = new MutationObserver((records) => {
    if (gen !== applyGen) return
    if (!addsComposeBar(records)) return
    if (tryFocusPreferredWorkspaceInput()) {
      stopWatching()
    }
  })
  observer.observe(document.body, { childList: true, subtree: true })
  observerTimer = setTimeout(() => {
    if (gen === applyGen) stopWatching()
  }, COMPOSE_WATCH_MS)
}

/** Focus the configured workspace-switch input. Composer mode waits for
 *  the bar to mount (observer + retries) instead of immediately focusing
 *  the terminal. */
export function applyWorkspaceSwitchFocus(): void {
  if (typeof document === 'undefined' || typeof window === 'undefined') return
  if (!shouldApply()) return

  const gen = ++applyGen
  stopWatching()
  startUserFocusGuard(gen)

  const run = (giveUpToTerminal: boolean): void => {
    if (gen !== applyGen) return
    if (tryFocusPreferredWorkspaceInput()) {
      stopWatching()
      return
    }
    if (giveUpToTerminal && preferredWorkspaceSwitchFocus() === 'composer') {
      focusVisibleTerminal()
    }
  }

  run(false)
  if (preferredWorkspaceSwitchFocus() === 'composer') {
    watchForComposeBar(gen)
  }

  requestAnimationFrame(() => {
    if (gen !== applyGen) return
    run(false)
    window.setTimeout(() => run(false), 50)
    window.setTimeout(() => run(false), 150)
    window.setTimeout(() => run(false), 400)
    window.setTimeout(() => run(false), 800)
    window.setTimeout(() => run(true), 2000)
  })
}

/** The cursor a page took was just put back in `el` (covered-room-focus.ts). */
let givenBack: Element | null = null
export function noteCursorGivenBack(el: Element): void {
  givenBack = el
}

/** Moving between pages applies the setting too: Home → Agents (and back)
 *  shows another room, and the caret left in the room we left is now in a
 *  hidden or parked compose bar (WebKit keeps focus there, so the idle
 *  refocus never sees an empty focus). Applied a frame after the page
 *  change so the new page has painted; `applyWorkspaceSwitchFocus` then
 *  retries while that room's composer mounts. Returns the unsubscribe. */
export function installRoomPageSwitchFocus(): () => void {
  let frame: number | null = null
  const unsub = usePageViewStore.subscribe((state, prev) => {
    if (state.page === prev.page || !isRoomPage(state.page)) return
    givenBack = null
    if (frame !== null) cancelAnimationFrame(frame)
    frame = requestAnimationFrame(() => {
      frame = null
      // Back from a page over the same agent, with the cursor where it was:
      // that isn't a switch.
      const back = givenBack
      givenBack = null
      if (back && document.activeElement === back) return
      applyWorkspaceSwitchFocus()
    })
  })
  return () => {
    if (frame !== null) cancelAnimationFrame(frame)
    unsub()
  }
}

/** Cancel in-flight retries (jsdom tests). */
export function __resetWorkspaceSwitchFocusForTests(): void {
  cancelPendingSwitchFocus()
}
