// Whose keys are they while a dialog is open?
//
// A dialog the person asked for (a press on a control, Enter in a one-line
// field, a shortcut, a menu command, in the last two seconds) takes the cursor
// and gives it back when it closes. One that opened by itself leaves a cursor
// that is in a text field, an editor or a terminal where it is: the typing goes
// on there, and Tab or a press goes into the dialog. With the cursor anywhere
// else, or where the dialog asks for a secret (a password typed next must never
// land in a message box), the dialog takes it, but holds Enter until the person
// has done something in it.
//
// `useDialogCancel` (components/ui/dialog-cancel.tsx) registers every dialog
// here. `lib/dialog-enter.ts` decides which Enter runs a dialog's main answer.

import { SETTINGS_OVERLAY_Z } from '@/lib/overlay-layers'

const ASKED_MS = 2000
/** Typing that goes on from before a dialog opened has no pause this long. */
const PAUSE_MS = 700
/** A dialog's own first focus comes within this; later, somebody moved it. */
const OWN_FOCUS_MS = 500
/** Presses and keys that start something, newest last input first: typing
 *  after a press is typing. */
let askedAt = Number.NEGATIVE_INFINITY
let typedAt = Number.NEGATIVE_INFINITY

/** Fields that take one line: Enter submits them, so what it opens was asked
 *  for. A message box, an editor and a terminal never count, whatever height
 *  they are. */
const ONE_LINE = new Set(['text', 'search', 'email', 'url', 'tel', 'password', 'number'])
const MANY_LINES = 'textarea, [contenteditable=""], [contenteditable="true"], [contenteditable="plaintext-only"], [role="textbox"], [data-terminal-container]'
/** What a press starts something on. A press anywhere else asks for nothing. */
const CONTROLS = 'button, a[href], summary, label, select, input, [role="button"], [role="link"], [role="tab"], [role="switch"], [role="option"], [role^="menuitem"], [data-context-menu-item]'
/** Clipboard and undo keys belong to the typing around them. */
const TYPING_CHORDS = new Set(['a', 'c', 'v', 'x', 'y', 'z'])
/** A right-click menu has the keys wherever the cursor is; another menu only when
 *  the cursor isn't typing (the message box's own "/" menu is part of typing). */
const RIGHT_CLICK_MENU = '[data-context-menu]'

function oneLine(el: Element): boolean {
  return el instanceof HTMLInputElement && ONE_LINE.has(el.type) && !el.closest('[data-compose-bar]')
}

/** Whether the cursor in `el` types text: a field, an editor or a terminal. */
export function takesText(el: Element | null): boolean {
  if (!el) return false
  return (el instanceof HTMLInputElement && ONE_LINE.has(el.type)) || el.closest(MANY_LINES) !== null
}

/** The person asked for what opens next (a native menu command: the page sees
 *  no key and no press for it). */
export function noteAsked(): void {
  askedAt = performance.now()
}

interface Open {
  id: number
  box: () => HTMLElement | null
  /** The rest of the window waits for its answer. */
  dim: boolean
  openedAt: number
  /** The page it opened on (null: the workspace). */
  openedOn: string | null
  /** It can't be closed now (a change in flight). */
  busy: () => boolean
  /** Steps aside for a page: closes when a shortcut opens one (a search, a list). */
  stepAside?: () => void
  /** Opened by itself and left the cursor outside. */
  waiting: boolean
  /** Enter does nothing until the person acts in the dialog. */
  held: boolean
}

const open: Open[] = []
/** Where each dialog's cursor goes back to. */
const backOf = new WeakMap<Element, Element[]>()
/** What has the cursor (null: nothing), and the last few that had it: a menu
 *  item is gone by the time its dialog closes, the message box before it isn't. */
let cursor: Element | null = null
let trail: Element[] = []
let pressing = false
/** The last input was a pointer's, so a control it landed on isn't where the
 *  person was: the field or terminal before it is. */
let byPointer = false

/** The last one opened that is in sight. */
const top = (): Open | undefined => open.findLast(inSight)
function inSight(o: Open): boolean {
  const el = o.box()
  return !!el && el.isConnected && !isHidden(el) && !underPage(el, o.openedOn)
}

/** `el` is in a dialog that is in sight, whatever page is open. */
export const inDialogOnTop = (el: Element): boolean => open.some((o) => inSight(o) && !!o.box()?.contains(el))

/** The page over the workspace, null for none (lib/covered-room-focus.ts says). */
let pageOver: string | null = null
const pageWatchers = new Set<() => void>()
export function notePageOver(page: string | null): void {
  if (page === pageOver) return
  pageOver = page
  for (const watch of pageWatchers) watch()
}
/** The page over the workspace now (null: none), and a way to hear it change
 *  (components/ui/working-layer.ts). */
export const currentPageOver = (): string | null => pageOver
export function onPageOver(watch: () => void): () => void {
  pageWatchers.add(watch)
  return () => pageWatchers.delete(watch)
}
/** Set on a dialog at work, and its dim, while a page opened after the work
 *  started covers it (components/ui/working-layer.ts): it is out of sight. */
export const COVERED_BY_PAGE_ATTR = 'data-covered-by-page'

/** Another page has opened over the one this opened on: it waits there, as it
 *  is, and nothing done on the page answers it. Only a dialog on a layer below
 *  Settings can be left like that; the usual dialog layer is above every page. */
function underPage(el: HTMLElement, openedOn: string | null): boolean {
  if (pageOver === null || pageOver === openedOn) return false
  let at: HTMLElement | null = el
  while (at && getComputedStyle(at).position !== 'fixed') at = at.parentElement
  return at !== null && Number(getComputedStyle(at).zIndex) < SETTINGS_OVERLAY_Z
}

/** The dims that are up (`DialogScrim` raises and lowers its own), and the page
 *  each came up on. */
const dims = new Map<HTMLElement, string | null>()
export function dimOpened(el: HTMLElement): () => void {
  dims.set(el, pageOver)
  markHolders()
  // Its tab hidden and shown again (`display: none`): its size says so.
  const watch = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(markHolders)
  watch?.observe(el)
  return () => {
    watch?.disconnect()
    dims.delete(el)
    markHolders()
  }
}

/** What a dim drawn inside it has to reach past: a pane, the bodies round it and
 *  their column, each a layer of its own or cut to its corners. They say so
 *  (`data-dim-in`) while a dim is up and on screen in them, and globals.css lifts
 *  them and drops the cut. Worked out afresh each time, so two dims, a pane that
 *  closes or a chat that is parked leave no mark behind. Call it when a dialog's
 *  place in the page moves. */
const HOLDERS = '.mosaic-tile, [data-toast-host], [data-home-chat-pane], [data-tab-group-index]'
let marked = new Set<Element>()
export function markHolders(): void {
  const now = new Set<Element>()
  for (const el of dims.keys()) {
    if (!el.isConnected || offScreen(el)) continue
    for (let at = el.parentElement?.closest(HOLDERS); at; at = at.parentElement?.closest(HOLDERS)) now.add(at)
  }
  for (const el of marked) if (!now.has(el)) el.removeAttribute('data-dim-in')
  for (const el of now) el.setAttribute('data-dim-in', '')
  marked = now
}

/** A dialog the app drew is on top of the window, and in sight: one kept mounted
 *  behind another page or tab isn't. Dialogs sign in and out themselves, so this
 *  asks nothing of the page while none is open, and nothing drawn by a widget
 *  can answer it. */
export function dialogOnTop(): boolean {
  return open.some((o) => o.dim && inSight(o)) || dimsInSight() > 0
}

const dimsInSight = (): number => [...dims].filter(([el, page]) => el.isConnected && !isHidden(el) && !underPage(el, page)).length

/** A dialog's dim says "answer this first": the app's own shortcuts and menu
 *  commands that open a page, a tab or another agent do nothing while one is up.
 *  A surface that steps aside closes first, and the command goes on: except
 *  'close' (Command-W), which is done then, and 'toggle' (the surface's own
 *  shortcut), which sees to it itself. `e` types nothing either way. Asked where a shortcut or a menu command is handled, never
 *  where a page opens: a dialog's own link may open one. */
export function commandHeld(e?: KeyboardEvent, command: 'open' | 'close' | 'toggle' = 'open'): boolean {
  if (!dialogOnTop()) return false
  // One that steps aside over a question doesn't uncover it: the question holds.
  const all = open.filter((o) => o.dim && inSight(o))
  // One that can't be closed now (a clone running) is no question to answer
  // first: a page may open over it. A tab nobody can see is still not closed,
  // and a dim more than there are such dialogs is somebody's question.
  const up = command === 'close' ? all : all.filter((o) => !o.busy())
  if (up.length === 0 && all.length > 0 && dimsInSight() <= all.length) return false
  const aside = up.every((o) => o.stepAside) ? up.at(-1)?.stepAside : undefined
  if (aside && command === 'toggle') return false
  aside?.()
  if (aside && command === 'open') return false
  e?.preventDefault()
  return true
}

function isHidden(el: HTMLElement): boolean {
  // The room under a page is covered, not hidden (App marks it `inert`); so is
  // a dialog at work that a page opened over.
  return el.closest(`[inert], [${COVERED_BY_PAGE_ATTR}]`) !== null || offScreen(el)
}

function offScreen(el: HTMLElement): boolean {
  // A chat kept alive in the background is off the window, not `display: none`.
  if (el.closest('[data-pinned-chat-hidden-host]')) return true
  for (let e: HTMLElement | null = el; e; e = e.parentElement) if (getComputedStyle(e).display === 'none') return true
  return getComputedStyle(el).visibility === 'hidden'
}

function acted(o: Open): void {
  o.waiting = false
  o.held = false
}

/** Hidden with its tab or page, or under a page: it answers nothing until it is
 *  back. One that looks after its own keys (a Garden sheet, the tour) never is. */
export function outOfSight(id: number): boolean {
  const o = open.find((x) => x.id === id)
  return !!o && !inSight(o)
}

/** Opened by itself, and the cursor is still in a text field outside it: Esc
 *  is that field's. */
export function leavesKeysTo(id: number, target: EventTarget | null): boolean {
  const o = open.find((x) => x.id === id)
  return !!o?.waiting && target instanceof Element && takesText(target) && !o.box()?.contains(target)
}

function focusBox(o: Open): void {
  o.box()?.focus({ preventScroll: true })
}

/** Say a dialog that left the cursor alone: focus, which would have, hasn't moved. */
function announce(box: HTMLElement): void {
  const named = box.matches('[aria-label], [aria-labelledby]') ? box : box.querySelector('[aria-label], [aria-labelledby]')
  const ids = named?.getAttribute('aria-labelledby')?.split(/\s+/) ?? []
  const say = named?.getAttribute('aria-label') ?? ids.map((i) => document.getElementById(i)?.textContent ?? '').join(' ')
  const live = document.createElement('div')
  live.setAttribute('aria-live', 'assertive')
  live.className = 'sr-only'
  document.body.appendChild(live)
  live.textContent = `${say.trim() || 'A question'} (press Tab to go to it)`
  setTimeout(() => live.remove(), 5000)
}

/** A dialog opened. `asked`: the caller says the person asked for it
 *  (`DialogCancelOptions`). `dim`: the rest of the window waits for its answer.
 *  Returns what to run when it closes. */
export function dialogOpened(id: number, box: () => HTMLElement | null, opts: { asked?: boolean | 'slow'; secret?: boolean; dim: boolean; stepAside?: () => void; busy?: () => boolean }): () => void {
  const el = box()
  if (!el) return () => {}
  const outside = trail.filter((x) => !el.contains(x))
  // One that stepped aside for a dialog over it is back, not opening.
  const again = backOf.get(el)
  const back = again ?? outside.filter((x) => (!byPointer || takesText(x)) && !x.matches('[data-dialog-box]'))
  backOf.set(el, back)
  const was = cursor && el.contains(cursor) ? outside[0] : cursor
  const now = performance.now()
  const o: Open = { id, box, dim: opts.dim, stepAside: opts.stepAside, busy: opts.busy ?? (() => false), openedOn: pageOver, openedAt: now, waiting: false, held: false }
  open.push(o)
  // A new dialog needs nothing here: opened right after a press, it was asked for.
  // Where the page can't see the press (a file picker, a frame), pass `asked: true`;
  // where a request comes between, `asked: 'slow'`. Left out, Enter only waits for a
  // press or Tab in it.
  // Typing clears `askedAt`: while it stands, the press is the last thing they did.
  const asked = opts.asked === true || now - askedAt < (opts.asked ? Infinity : ASKED_MS)
  if (asked || again) {
    if (opts.dim && !again) {
      // After the dialog's own first focus, which wins.
      requestAnimationFrame(() => {
        if (top() === o && !box()?.contains(document.activeElement)) focusBox(o)
      })
    }
  } else if (was && was.isConnected && takesText(was) && !opts.secret && !el.querySelector('input[type="password"]')) {
    o.waiting = true
    if (el.contains(document.activeElement)) (was as HTMLElement).focus({ preventScroll: true })
    announce(el)
  } else {
    o.held = true
    const own = document.activeElement
    if (!el.contains(own) || !takesText(own)) focusBox(o)
  }
  return () => {
    const at = open.indexOf(o)
    if (at >= 0) open.splice(at, 1)
    queueMicrotask(() => {
      if (el.isConnected) return
      giveBack(back)
      // Closed by a press outside, which takes the cursor next: again once it is let go.
      if (pressing) window.addEventListener('pointerup', () => giveBack(back), { once: true })
    })
  }
}

/** Unless something else has taken the cursor since. */
function giveBack(to: Element[]): void {
  if (document.activeElement !== document.body) return
  for (const el of to) {
    if (!el.isConnected) continue
    ;(el as HTMLElement).focus({ preventScroll: true })
    // One that is hidden now doesn't take it.
    if (document.activeElement === el) return
  }
}

const startsSomething = (at: Element | null): boolean => !!at?.closest(CONTROLS) && !takesText(at)

function onPointerDown(e: PointerEvent): void {
  pressing = byPointer = true
  const at = e.target instanceof Element ? e.target : null
  askedAt = startsSomething(at) ? performance.now() : Number.NEGATIVE_INFINITY
  const o = top()
  if (o && at && o.box()?.contains(at)) acted(o)
}

function onKeyDown(e: KeyboardEvent): void {
  if (['Shift', 'Control', 'Alt', 'Meta', 'CapsLock'].includes(e.key)) return
  byPointer = false
  const now = performance.now()
  const at = e.target instanceof Element ? e.target : null
  const paused = now - typedAt > PAUSE_MS
  typedAt = now
  const o = top()
  if (o && (o.waiting || o.held)) {
    const inside = !!at && !!o.box()?.contains(at)
    if (e.key === 'Tab' && o.waiting && !inside) {
      e.preventDefault()
      e.stopImmediatePropagation()
      acted(o)
      focusBox(o)
      return
    }
    // Without a dim the window behind stays usable: its buttons keep their Enter.
    if (o.held && e.key === 'Enter' && (inside || (o.dim ? !takesText(at) : at === document.body))) {
      e.preventDefault()
      e.stopImmediatePropagation()
      return
    }
    if (inside && (e.key === 'Tab' || e.key.startsWith('Arrow') || paused)) acted(o)
  }
  const mod = e.metaKey || e.ctrlKey || e.altKey || e.shiftKey
  const enter = e.key === 'Enter'
  // Command and Enter sends a message: typing, like any Enter there.
  const chord = (e.metaKey || (e.ctrlKey && !at?.matches('[data-k2-shadow-input]'))) && !enter && !TYPING_CHORDS.has(e.key.toLowerCase())
  const press = (enter || e.key === ' ') && !takesText(at)
  const submit = enter && !mod && !e.isComposing && !!at && oneLine(at)
  const menu = enter && document.querySelector(RIGHT_CLICK_MENU) !== null
  askedAt = chord || press || submit || menu ? now : Number.NEGATIVE_INFINITY
}

function onFocusIn(e: FocusEvent): void {
  const at = e.target instanceof Element ? e.target : null
  if (!at || at === cursor) return
  const o = top()
  if (o?.waiting && o.box()?.contains(at)) {
    // Its own field, a moment after it opened by itself: back to the typing. Later,
    // the person went in (a screen reader moves the cursor without a key or a press).
    if (performance.now() - o.openedAt < OWN_FOCUS_MS && cursor?.isConnected && !o.box()?.contains(cursor)) {
      ;(cursor as HTMLElement).focus({ preventScroll: true })
      return
    }
    acted(o)
  }
  cursor = at
  trail = [at, ...trail.filter((x) => x !== at)].slice(0, 5)
}

if (typeof window !== 'undefined') {
  window.addEventListener('pointerdown', onPointerDown, true)
  // A screen reader presses a button with a click alone.
  window.addEventListener('click', (e) => { if (e.target instanceof Element && startsSomething(e.target)) noteAsked() }, true)
  window.addEventListener('keydown', onKeyDown, true)
  window.addEventListener('focusin', onFocusIn, true)
  window.addEventListener('pointerup', () => { pressing = false })
  // The cursor left for nothing (the window losing focus keeps it).
  window.addEventListener('focusout', () => queueMicrotask(() => { if (document.activeElement === document.body && cursor?.isConnected) cursor = null }), true)
}
