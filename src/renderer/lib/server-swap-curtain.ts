// The server swap curtain: a still copy of the window, taken at the click
// that switches servers, held over the connecting screen and the new
// server's app until that app paints its first content, then faded out.
//
// A switch still unmounts the old server's app at once (its sockets,
// terminals and polling stop exactly as before); only a picture of it
// stays. The copy is plain DOM outside React: no sockets, no frames or media
// (they are swapped for empty boxes so nothing reloads), `inert` and
// aria-hidden, so no click or key can reach it. The curtain holding it takes
// every press itself: a click on the old screen's picture never lands on the
// new server's app hidden under it. The first press or key press takes the
// curtain down, so the person sees the live app at once. It sits below the
// top bar (clipped at the bar's bottom edge, which is where it stops taking
// presses too), so the live bar above it (the connecting bar, then the new
// app's) shows through and is what the person uses.
//
// Memory stays bounded: one copy at a time, gone SWAP_CURTAIN_LINGER_MS
// after the new app's first paint at the latest, SWAP_CURTAIN_MAX_MS after
// the click at the latest, and at once on a sign-in or a failed connect.
// Import-free so the gate and the app can both use it.

/** Above the app's own layers and modals (1000), below calls (9000+) and
 *  toasts (9999). */
export const SWAP_CURTAIN_Z = 1500
/** The longest the curtain stays: a slow server shows the connecting screen. */
export const SWAP_CURTAIN_MAX_MS = 3000
/** The longest it stays once the new app has painted. */
export const SWAP_CURTAIN_LINGER_MS = 800
export const SWAP_CURTAIN_FADE_MS = 180
const MAX_CANVAS_COPIES = 16
/** Elements that would load or run something if copied: an empty box each. */
const STAND_IN = new Set(['iframe', 'video', 'audio', 'object', 'embed', 'portal'])
/** Left out of the copy altogether. */
const SKIP = new Set(['script', 'link', 'template'])
/** Attributes that would tie the copy to the live page (lookups by id or
 *  test id, radio groups, labels and form owners). */
const SCRUB_ATTRS = ['id', 'data-testid', 'name', 'autofocus', 'for', 'form']
const SVG_NS = 'http://www.w3.org/2000/svg'

export type SwapCurtainDrop = 'content' | 'linger' | 'timeout' | 'gate' | 'signin' | 'replaced' | 'unmount' | 'press'

interface Curtain {
  el: HTMLElement
  style: HTMLStyleElement
  maxTimer: ReturnType<typeof setTimeout>
  lingerTimer: ReturnType<typeof setTimeout> | null
  /** Stops listening for the press or key that takes it down. */
  unlisten: () => void
}

let curtain: Curtain | null = null
/** How long the last copy took to build, ms (for the switch trace). */
let lastBuildMs = 0
/** Curtains still fading out (removed on finish, or at once by the next). */
const fading = new Set<HTMLElement>()

/** Is a curtain held over the window now (not fading)? */
export function swapCurtainUp(): boolean {
  return curtain !== null
}

function prefersReducedMotion(): boolean {
  try {
    return typeof window.matchMedia === 'function' && window.matchMedia('(prefers-reduced-motion: reduce)').matches
  } catch {
    return false
  }
}

function standIn(src: Element): HTMLElement {
  const box = document.createElement('div')
  const cls = src.getAttribute('class')
  if (cls) box.setAttribute('class', cls)
  const style = src.getAttribute('style')
  if (style) box.setAttribute('style', style)
  return box
}

interface CopyState {
  canvases: number
  scrolled: Array<[HTMLElement, number, number]>
}

/** A still copy of `src`: elements and text only, nothing that loads. */
function stillCopy(src: Node, state: CopyState): Node | null {
  if (src.nodeType === 3) return src.cloneNode(false)
  if (src.nodeType !== 1) return null
  const el = src as Element
  const tag = el.localName
  if (SKIP.has(tag)) return null
  // A custom element would run its constructor once copied: a box instead.
  const out = STAND_IN.has(tag) || tag.includes('-') ? standIn(el) : (el.cloneNode(false) as Element)
  // An icon's gradients and masks are found by id inside its own <svg>.
  for (const a of SCRUB_ATTRS) if (a !== 'id' || out.namespaceURI !== SVG_NS) out.removeAttribute(a)
  if (tag === 'canvas' && state.canvases < MAX_CANVAS_COPIES) {
    state.canvases += 1
    copyPixels(el as HTMLCanvasElement, out as HTMLCanvasElement)
  }
  const h = el as HTMLElement
  // A parked subtree (Settings or Zen over the shell, a kept page) paints
  // nothing: its box alone keeps the structure, and the copy stays cheap.
  const parked = h.hidden || h.style?.display === 'none'
  if (tag !== 'canvas' && !STAND_IN.has(tag) && !parked) {
    for (let c = el.firstChild; c; c = c.nextSibling) {
      const k = stillCopy(c, state)
      if (k) out.appendChild(k)
    }
  }
  if (!parked && (h.scrollTop || h.scrollLeft)) state.scrolled.push([out as HTMLElement, h.scrollTop, h.scrollLeft])
  return out
}

function copyPixels(from: HTMLCanvasElement, to: HTMLCanvasElement): void {
  try {
    if (!from.width || !from.height) return
    to.getContext('2d')?.drawImage(from, 0, 0)
  } catch {
    /* a GPU canvas may not read back: it stays its background */
  }
}

/** The bottom of the window's top bar, in the root's own CSS pixels. */
function barBottom(root: HTMLElement): number {
  const rootRect = root.getBoundingClientRect()
  const scale = root.clientHeight > 0 && rootRect.height > 0 ? rootRect.height / root.clientHeight : 1
  for (const bar of Array.from(root.querySelectorAll<HTMLElement>('[data-chrome="bar"]'))) {
    const r = bar.getBoundingClientRect()
    if (r.width > 0 && r.height > 0) return Math.max(0, Math.round((r.bottom - rootRect.top) / scale))
  }
  return 0
}

/**
 * Hold a still copy of `root` over the window. Returns false (and holds
 * nothing) when there is nothing to show or the old shell is parked under
 * Zen, which stays live across the switch.
 */
export function raiseSwapCurtain(root: HTMLElement): boolean {
  if (typeof document === 'undefined' || !root.firstElementChild) return false
  if (root.querySelector('[data-zen-parked]')) return false
  dropSwapCurtain('replaced', false)
  const t0 = performance.now()
  const state: CopyState = { canvases: 0, scrolled: [] }
  const copy = stillCopy(root, state) as HTMLElement
  copy.style.width = '100%'
  copy.style.height = '100%'
  // The copy is inert; the curtain itself is not, so it is what a press on
  // the picture hits (an inert box would let the press through to the new
  // server's app under it).
  copy.setAttribute('inert', '')
  const el = document.createElement('div')
  el.setAttribute('data-server-swap-curtain', '')
  el.setAttribute('aria-hidden', 'true')
  const top = barBottom(root)
  el.setAttribute(
    'style',
    `position:fixed;inset:0;z-index:${SWAP_CURTAIN_Z};pointer-events:auto;overflow:hidden;` +
      `background:var(--color-bg);contain:strict;` +
      (top > 0 ? `clip-path:inset(${top}px 0 0 0);-webkit-clip-path:inset(${top}px 0 0 0);` : ''),
  )
  el.appendChild(copy)
  // The connecting screen's bar (and its server menu) stays above the copy.
  const style = document.createElement('style')
  style.textContent = `[data-gate-connecting] > [data-chrome="bar"]{position:relative;z-index:${SWAP_CURTAIN_Z + 1}}`
  document.head.appendChild(style)
  document.body.appendChild(el)
  for (const [node, y, x] of state.scrolled) {
    node.scrollTop = y
    node.scrollLeft = x
  }
  lastBuildMs = performance.now() - t0
  // A press on the picture goes nowhere, and takes the curtain down; so does
  // the first key press. That key is consumed too (an Enter or Space must not
  // press something on the new screen the person hasn't seen yet), except a
  // shortcut with ⌘ or Ctrl (Settings, the server menu), which goes through.
  const onPress = (e: Event): void => {
    e.preventDefault()
    e.stopPropagation()
    dropSwapCurtain('press')
  }
  const onKey = (e: KeyboardEvent): void => {
    if (!e.metaKey && !e.ctrlKey) {
      e.preventDefault()
      e.stopPropagation()
    }
    dropSwapCurtain('press')
  }
  el.addEventListener('pointerdown', onPress)
  el.addEventListener('mousedown', onPress)
  el.addEventListener('click', onPress)
  window.addEventListener('keydown', onKey, true)
  curtain = {
    el,
    style,
    maxTimer: setTimeout(() => dropSwapCurtain('timeout'), SWAP_CURTAIN_MAX_MS),
    lingerTimer: null,
    unlisten: () => window.removeEventListener('keydown', onKey, true),
  }
  return true
}

/** How long the last curtain took to build at the click, ms. */
export function swapCurtainBuildMs(): number {
  return lastBuildMs
}

/** The new server's app painted its first frame: the curtain goes soon. */
export function swapCurtainAppPainted(): void {
  if (!curtain || curtain.lingerTimer !== null) return
  curtain.lingerTimer = setTimeout(() => dropSwapCurtain('linger'), SWAP_CURTAIN_LINGER_MS)
}

/** The new server's app painted its first content: fade the curtain out. */
export function swapCurtainContentPainted(): void {
  dropSwapCurtain('content')
}

/**
 * Take the curtain down: a short fade (opacity only) unless `fade` is false,
 * motion is reduced, or the window is hidden. A drop without a fade also
 * clears any curtain still fading.
 */
export function dropSwapCurtain(_reason: SwapCurtainDrop, fade = true): void {
  if (!fade) {
    for (const f of fading) f.remove()
    fading.clear()
  }
  const c = curtain
  if (!c) return
  curtain = null
  clearTimeout(c.maxTimer)
  if (c.lingerTimer !== null) clearTimeout(c.lingerTimer)
  c.unlisten()
  c.style.remove()
  const el = c.el
  const hidden = typeof document !== 'undefined' && document.visibilityState === 'hidden'
  if (!fade || hidden || prefersReducedMotion() || typeof el.animate !== 'function') {
    el.remove()
    return
  }
  // The end value is set first, so the frame after the fade never shows
  // the copy again (no fill: 'forwards' left behind).
  el.style.opacity = '0'
  fading.add(el)
  const done = (): void => {
    fading.delete(el)
    el.remove()
  }
  const anim = el.animate([{ opacity: 1 }, { opacity: 0 }], {
    duration: SWAP_CURTAIN_FADE_MS,
    easing: 'cubic-bezier(0.2, 0, 0, 1)',
  })
  anim.onfinish = done
  anim.oncancel = done
  // A window that stops animating still loses the copy.
  setTimeout(done, SWAP_CURTAIN_FADE_MS + 250)
}

/** Run `fn` once the DOM as it is now has been painted (the next frame,
 *  then a task after it). Returns a cancel. */
export function afterNextPaint(fn: () => void): () => void {
  let cancelled = false
  let timer: ReturnType<typeof setTimeout> | null = null
  const run = (): void => {
    timer = setTimeout(() => {
      if (!cancelled) fn()
    }, 0)
  }
  const raf = typeof requestAnimationFrame === 'function' ? requestAnimationFrame(run) : null
  if (raf === null) run()
  return () => {
    cancelled = true
    if (raf !== null && typeof cancelAnimationFrame === 'function') cancelAnimationFrame(raf)
    if (timer !== null) clearTimeout(timer)
  }
}

/** Tests: drop everything at once. */
export function resetSwapCurtainForTests(): void {
  dropSwapCurtain('unmount', false)
}
