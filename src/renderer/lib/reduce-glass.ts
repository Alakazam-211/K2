// "Reduce glass" (Settings → Themes → Glass): draw Glass's Frost as solid
// tiles. Per computer, like the rest of the look: one localStorage key, no
// daemon. No key means follow the system's Reduce transparency setting, so
// nothing changes for anyone who never touches it.

export type ReduceGlassMode = 'system' | 'on' | 'off'

export const REDUCE_GLASS_KEY = 'k2.reduceGlass'

/** The saved choice. Anything unreadable is "follow the system". */
export function readReduceGlass(): ReduceGlassMode {
  try {
    const v = localStorage.getItem(REDUCE_GLASS_KEY)
    return v === 'on' || v === 'off' ? v : 'system'
  } catch {
    return 'system'
  }
}

/** Save a choice ("system" clears the key). True when it was read back. */
export function writeReduceGlass(mode: ReduceGlassMode): boolean {
  try {
    if (mode === 'system') localStorage.removeItem(REDUCE_GLASS_KEY)
    else localStorage.setItem(REDUCE_GLASS_KEY, mode)
    return readReduceGlass() === mode
  } catch {
    return false
  }
}
