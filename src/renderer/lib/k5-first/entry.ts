/**
 * K5's first screen beside an idle K2 home (ruling (a): the app writes
 * nothing and starts no daemon until the person chooses). A lazy chunk
 * behind `FIRST_SCREEN_BUILT`, so every other brand's bundle folds it to
 * null and carries none of it; the web client never shows it (the switch
 * is this computer's app's).
 */
import { lazy, type ComponentType, type LazyExoticComponent } from 'react'
import { BRAND_ID } from '@/lib/brand'
import { isWebClient } from '@/lib/is-web'
import { homeWaiting } from '@/lib/k5-k2-import-apply'

export const FIRST_SCREEN_BUILT: boolean = import.meta.env.VITE_K2_BRIDGE_RECEIVE === '1'

const on = FIRST_SCREEN_BUILT && BRAND_ID === 'k5' && !isWebClient()

/** The screen (index.tsx, before ConnectionGate). `unfinished`: the
 *  launch's hold (k11-unfinished) instead of the choice. */
export const K5FirstScreenLazy: LazyExoticComponent<ComponentType<{ unfinished?: boolean }>> | null = on
  ? lazy(() => import('@/components/K5First/K5FirstScreen'))
  : null

/** Whether the app starts on the first screen. Never throws: a build or an
 *  app without the command starts as usual. */
export async function firstScreenWaiting(): Promise<boolean> {
  if (!on) return false
  try {
    return await homeWaiting()
  } catch {
    return false
  }
}
