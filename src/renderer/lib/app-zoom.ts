// The app zoom (Cmd+= / Cmd+-, Settings → General) is CSS `zoom` on <html>,
// applied by `applyAppZoomToDocument`. It puts two coordinate spaces in the
// page, measured the same in WebKit (macOS, Linux) and Chromium (Windows):
//
//   - window px: getBoundingClientRect, clientX/Y, window.innerWidth and
//     innerHeight. What the person sees.
//   - CSS px: what `left`/`top`/`width` on an element mean. Under the zoom,
//     the page draws each CSS px `zoom` window px wide, so a position:fixed
//     `left: 600px` shows at 900 at 150 %. `100vw` is the window's width in
//     CSS px too, so it also draws `zoom` times wider than the window.
//
// Anything that places a floating box from a measured rect converts the
// rect AND the window size to CSS px first, then places and clamps in CSS
// px. Sizes that must fit the window use `var(--k2-vw)` / `var(--k2-vh)`
// (globals.css): the window's width and height in CSS px at any zoom.

/** The app zoom (1 = 100 %), 1 when unset or not a positive number. */
/** The app chrome zoom keys (⌘= / ⌘- / ⌘0, no Shift, no Control: ⌃⌘0 is
 *  Switch Home / Server, and ⌃⌘= / ⌃⌘- are not zoom either). */
export function appZoomKey(e: Pick<KeyboardEvent, 'metaKey' | 'ctrlKey' | 'shiftKey' | 'key' | 'code'>): 'in' | 'out' | 'reset' | null {
  if (!e.metaKey || e.shiftKey || e.ctrlKey) return null
  if (e.key === '=' || e.key === '+' || e.code === 'Equal') return 'in'
  if (e.key === '-' || e.code === 'Minus') return 'out'
  if (e.key === '0') return 'reset'
  return null
}

export function appZoom(): number {
  const z = typeof window !== 'undefined' ? window.__k2Zoom : undefined
  return typeof z === 'number' && Number.isFinite(z) && z > 0 ? z : 1
}

/** A window-px length or coordinate in CSS px. */
export function clientToCssPx(clientPx: number): number {
  return clientPx / appZoom()
}

export interface CssRect {
  top: number
  bottom: number
  left: number
  right: number
  width: number
  height: number
}

/** A getBoundingClientRect result (window px) in CSS px. */
export function clientRectToCss(rect: CssRect): CssRect {
  const z = appZoom()
  return {
    top: rect.top / z,
    bottom: rect.bottom / z,
    left: rect.left / z,
    right: rect.right / z,
    width: rect.width / z,
    height: rect.height / z,
  }
}

/** The visible window in CSS px: what a position:fixed box can use. */
export function cssViewport(): { width: number; height: number } {
  const z = appZoom()
  return { width: window.innerWidth / z, height: window.innerHeight / z }
}

/**
 * getBoundingClientRect px per CSS px, measured on <html>: the zoom where
 * the engine reports window px (WebKit, Chromium), 1 where it would report
 * CSS px. With nothing laid out (tests, a hidden page) it is the app zoom.
 */
export function measuredScale(): number {
  if (typeof document === 'undefined') return appZoom()
  const root = document.documentElement
  const css = root.offsetWidth
  const measured = root.getBoundingClientRect().width
  if (!(css > 0) || !(measured > 0)) return appZoom()
  const r = measured / css
  // Only a ratio that looks like a zoom (not a scrollbar's few px).
  return Math.abs(r - 1) < 0.02 ? 1 : r
}

/** What `boxScale` answers, and the zoom it was read at. */
let boxes = { zoom: 1, scale: 1 }

/**
 * getBoundingClientRect px per CSS px, as this engine reports boxes: the zoom
 * in WebKit 26 and later and in Chromium, 1 in WebKit 17 and 18 (a pointer and
 * `innerWidth` are window px in all of them). Read once per zoom change, so it
 * may be asked on every frame. A zoom nobody applied yet counts as the first
 * kind.
 */
export function boxScale(): number {
  const z = appZoom()
  return boxes.zoom === z ? boxes.scale : z
}

/**
 * How much too wide the engine draws a grid column written in container units
 * (a call's tiles, Voice/VideoStage.tsx) right now: 1 where it is right. WebKit
 * 27 counts the page's zoom twice there, so at 120 % such a column is 1.2
 * times too wide. Measured, never told from a version, so it ends with the
 * fault, and in this one form: for a width or a height older engines are wrong
 * too, so a size written there needs its own answer. 1 with nothing laid out.
 */
export function cqColumnError(): number {
  if (typeof document === 'undefined' || !document.body) return 1
  const box = document.createElement('div')
  box.style.cssText = 'position:absolute;top:0;left:0;visibility:hidden;width:1000px;height:1000px;container-type:size'
  const grid = document.createElement('div')
  grid.style.cssText = 'display:grid;grid-template-columns:min(calc(100cqw - 0px), calc(100cqh * 2))'
  const column = document.createElement('div')
  grid.append(column)
  box.append(grid)
  document.body.append(box)
  const error = column.getBoundingClientRect().width / box.getBoundingClientRect().width
  box.remove()
  return Number.isFinite(error) && error > 0 && Math.abs(error - 1) > 0.01 ? error : 1
}

/** Puts zoom `z` on the page: <html> zoom, `--k2-app-zoom` (which also
 *  drives `--k2-vw` / `--k2-vh` and the terminals' inverse zoom) and the
 *  `k2-app-zoomed` class. `window.__k2Zoom` is the caller's.
 *
 *  Where the engine gets a column in container units wrong under the zoom,
 *  also `--k2-cq-column-scale`, which puts it right. Elsewhere it isn't set. */
export function applyAppZoomToDocument(z: number): void {
  const root = document.documentElement
  root.style.setProperty('--k2-app-zoom', String(z))
  root.classList.toggle('k2-app-zoomed', z !== 1)
  root.style.zoom = z === 1 ? '' : String(z)
  // One of the two exactly: the measured ratio is a rounding away from it.
  const measured = z === 1 ? 1 : measuredScale()
  boxes = { zoom: z, scale: Math.abs(measured - 1) < Math.abs(measured - z) ? 1 : z }
  const error = z === 1 ? 1 : cqColumnError()
  if (error === 1) root.style.removeProperty('--k2-cq-column-scale')
  else root.style.setProperty('--k2-cq-column-scale', (1 / error).toFixed(5))
}
