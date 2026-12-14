// The Style's motion, read live from its tokens, for motion driven from
// script (Web Animations): the setup list's fold and the sidebar's floor
// move together on the slow one; a Home chat chip row on the fast one. Terminal: 300ms linear; Glass: 320ms
// cubic-bezier(0.22, 1, 0.36, 1). The medium motion (a row moving to its
// new place): Terminal 150ms linear; Glass 180ms on the same curve.
//
// What script reads from a stylesheet, and the packed app. The app's build
// rewrites the sheet: 320ms becomes .32s, 0.5px .5px, 0px sometimes 0, #ffffff
// #fff, rgba(255, 255, 255, 0.07) #ffffff12. Development serves it as written,
// so a reader that trips over the short form fails only in the packed app.
//   - Times: cssTimeMs below, and nothing else (motion-timing.test.ts holds
//     every reader to it).
//   - Lengths and plain numbers: parseFloat reads both forms. It can't read a
//     calc(), which a custom property keeps as written in either build: work
//     those out through a hidden element (lib/claim-shape.ts).
//   - Colours: a parser must take #rgb, #rgba, #rrggbb, #rrggbbaa and rgb()
//     (components/Wiki/wiki-3d-scene.ts); one handed on whole, to a canvas or
//     another sheet, needs nothing.
//   - Ordinary properties (padding, gap, colour) come back worked out, in px
//     and rgb(), in both.

/** Used when the Style's `--motion-duration-slow` can't be read. */
export const SLOW_MOTION_FALLBACK_MS = 300

/** A CSS time (`320ms`, `0.3s`, `.32s`) in ms; null when it isn't one. Every
 *  script that reads a time from a stylesheet reads it with this: the packed
 *  app's build writes `320ms` as `.32s`, so a plain parseFloat gets 0.32 there
 *  and 320 only in development (motion-timing.test.ts). */
export function cssTimeMs(raw: string): number | null {
  const m = /^\s*([\d.]+)\s*(ms|s)\s*$/.exec(raw)
  if (!m) return null
  const n = Number(m[1])
  if (!Number.isFinite(n)) return null
  return m[2] === 's' ? n * 1000 : n
}

/** Used when the Style's `--motion-duration-medium` can't be read. */
export const MEDIUM_MOTION_FALLBACK_MS = 180

function motionTiming(token: string, fallbackMs: number): { duration: number; easing: string } {
  const css = getComputedStyle(document.documentElement)
  const duration = cssTimeMs(css.getPropertyValue(token)) ?? fallbackMs
  const easing = css.getPropertyValue('--motion-ease-standard').trim() || 'ease-out'
  return { duration, easing }
}

/** `--motion-duration-slow` and `--motion-ease-standard`, as WAAPI timing. */
export function slowMotionTiming(): { duration: number; easing: string } {
  return motionTiming('--motion-duration-slow', SLOW_MOTION_FALLBACK_MS)
}

/** `--motion-duration-medium` and `--motion-ease-standard`, as WAAPI timing. */
export function mediumMotionTiming(): { duration: number; easing: string } {
  return motionTiming('--motion-duration-medium', MEDIUM_MOTION_FALLBACK_MS)
}

/** Used when the Style's `--motion-duration-fast` can't be read. */
export const FAST_MOTION_FALLBACK_MS = 120

/** `--motion-duration-fast` and `--motion-ease-standard`, as WAAPI timing. */
export function fastMotionTiming(): { duration: number; easing: string } {
  return motionTiming('--motion-duration-fast', FAST_MOTION_FALLBACK_MS)
}
