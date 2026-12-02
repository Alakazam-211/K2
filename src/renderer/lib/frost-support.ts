// Glass's Frost fallback (prd-themes-terminal-glass-v1 §3.2 G5/G6): reduced
// transparency, or no working backdrop-filter, turns Frost into a solid tile.
// Decided by what this webview reports, never by which OS it is. The result is
// stamped as <html data-frost="tile">, and overrides.css does the rest.
//
// "Reduced transparency" has three inputs:
// - the person's own choice in Settings (Reduce glass: follow the system, on
//   or off), saved on this computer (lib/reduce-glass);
// - the webview's `prefers-reduced-transparency` query (WebView2 answers it);
// - the system setting read natively, for webviews that don't answer the
//   query (WKWebView on macOS): the app's `system_reduce_transparency`
//   command, read at start and again whenever the window gains focus, which
//   is when someone comes back from System Settings.

import { invoke } from '@tauri-apps/api/core'
import type { DesktopOs } from './desktop-chrome'
import { desktopOsFromNavigator } from './desktop-chrome'
import { REDUCE_GLASS_KEY, readReduceGlass, writeReduceGlass, type ReduceGlassMode } from './reduce-glass'

/** The one switch for G6: add a platform here to ship Glass tile-only on it
 *  when its webview can't draw Frost properly. Empty until the real-webview
 *  gate names one. */
export const TILE_ONLY_PLATFORMS: readonly DesktopOs[] = []

const REDUCED_TRANSPARENCY = '(prefers-reduced-transparency: reduce)'

/** The system's answer read natively, or null before it answers or where it
 *  can't (off macOS, the browser client). */
let nativeReduce: boolean | null = null

/** A choice this window couldn't save (storage full or blocked): it still
 *  shows here until the next launch, another window's change, or a save. */
let unsavedChoice: ReduceGlassMode | null = null

export function backdropFilterWorks(): boolean {
  if (typeof CSS === 'undefined' || typeof CSS.supports !== 'function') return false
  return CSS.supports('backdrop-filter', 'blur(1px)') || CSS.supports('-webkit-backdrop-filter', 'blur(1px)')
}

export function prefersReducedTransparency(): boolean {
  try {
    return typeof window.matchMedia === 'function' && window.matchMedia(REDUCED_TRANSPARENCY).matches
  } catch {
    return false
  }
}

/** Whether the system asks for less transparency, by either input. */
export function systemReducesTransparency(): boolean {
  return prefersReducedTransparency() || nativeReduce === true
}

export function frostIsTileOnly(
  forced: readonly DesktopOs[] = TILE_ONLY_PLATFORMS,
  mode: ReduceGlassMode = unsavedChoice ?? readReduceGlass(),
): boolean {
  if (typeof navigator !== 'undefined' && forced.includes(desktopOsFromNavigator(navigator))) return true
  // A webview that can't blur gets tiles whatever the setting says.
  if (!backdropFilterWorks()) return true
  if (mode === 'on') return true
  if (mode === 'off') return false
  return systemReducesTransparency()
}

/** Stamp the current answer on <html>. Safe to call repeatedly. */
export function stampFrostSupport(): void {
  if (typeof document === 'undefined') return
  const html = document.documentElement
  if (frostIsTileOnly()) html.setAttribute('data-frost', 'tile')
  else html.removeAttribute('data-frost')
}

/** The native input: true or false from the system, null for no answer. */
export function setSystemReduceTransparency(value: boolean | null): void {
  nativeReduce = value
  stampFrostSupport()
}

/** Save the Settings choice and restamp this window (other windows restamp
 *  from the storage event). Returns whether it was saved. */
export function setReduceGlass(mode: ReduceGlassMode): boolean {
  const saved = writeReduceGlass(mode)
  unsavedChoice = saved ? null : mode
  stampFrostSupport()
  return saved
}

/** Reads the system setting natively. Rejects or answers null where there is
 *  no such reading. */
export type NativeReduceReader = () => Promise<boolean | null | undefined>

const readNativeReduce: NativeReduceReader = () => invoke<boolean | null>('system_reduce_transparency')

function refreshNative(read: NativeReduceReader): void {
  let pending: Promise<boolean | null | undefined>
  try {
    pending = read()
  } catch {
    return
  }
  void Promise.resolve(pending).then(
    (value) => {
      const next = typeof value === 'boolean' ? value : null
      if (next !== nativeReduce) setSystemReduceTransparency(next)
    },
    () => {
      // No native reading here (the browser client): the media query decides.
    },
  )
}

/** Stamp now, and again whenever the system setting or the saved choice
 *  changes. Once per window. Returns a cleanup, for tests. */
export function installFrostSupport(read: NativeReduceReader = readNativeReduce): () => void {
  stampFrostSupport()
  if (typeof window === 'undefined') return () => {}
  const cleanups: (() => void)[] = []
  if (typeof window.matchMedia === 'function') {
    const mq = window.matchMedia(REDUCED_TRANSPARENCY)
    if (mq && typeof mq.addEventListener === 'function') {
      mq.addEventListener('change', stampFrostSupport)
      cleanups.push(() => mq.removeEventListener('change', stampFrostSupport))
    }
  }
  const onStorage = (e: StorageEvent): void => {
    if (e.key !== REDUCE_GLASS_KEY && e.key !== null) return
    unsavedChoice = null
    stampFrostSupport()
  }
  const onFocus = (): void => refreshNative(read)
  window.addEventListener('storage', onStorage)
  window.addEventListener('focus', onFocus)
  cleanups.push(() => {
    window.removeEventListener('storage', onStorage)
    window.removeEventListener('focus', onFocus)
  })
  refreshNative(read)
  return () => cleanups.forEach((fn) => fn())
}
