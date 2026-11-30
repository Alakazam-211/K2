/**
 * The handover's entry points, each a lazy chunk behind `BRIDGE_BUILT`, so
 * a build of any other brand folds them to null and bundles none of
 * `components/K5Bridge` (handover v2 §18: partner builds carry none of it).
 * The web client gets null too (`bridgeServes`).
 */
import { lazy, type ComponentType, type LazyExoticComponent } from 'react'
import { BRIDGE_BUILT, bridgeServes } from './serve'
import type { BridgeStatus } from './api'

type Lazy<P = object> = LazyExoticComponent<ComponentType<P>> | null

const on = BRIDGE_BUILT && bridgeServes()

/** The sheet and its auto-open rule (App). */
export const K5BridgeHostLazy: Lazy = on ? lazy(() => import('@/components/K5Bridge/K5BridgeHost')) : null
/** "K5 is ready" (TopBar). */
export const K5ReadyPillLazy: Lazy = on ? lazy(() => import('@/components/K5Bridge/K5ReadyPill')) : null
/** Settings → General's row. */
export const K5BridgeSettingsRowLazy: Lazy = on ? lazy(() => import('@/components/K5Bridge/K5BridgeSettingsRow')) : null
/** States 5 and 5′ (index.tsx, before ConnectionGate). */
export const K5BridgeScreenLazy: Lazy<{ status: BridgeStatus }> = on
  ? lazy(() => import('@/components/K5Bridge/K5BridgeScreen'))
  : null

/** What the app starts in: `normal`, or a screen's status. Never throws:
 *  a build or an app without the command is normal. */
export async function bridgeBootStatus(): Promise<BridgeStatus | null> {
  if (!on) return null
  try {
    const { bridgeStatus } = await import('./api')
    const s = await bridgeStatus()
    return s.mode === 'moved' || s.mode === 'pending' ? s : null
  } catch {
    return null
  }
}
