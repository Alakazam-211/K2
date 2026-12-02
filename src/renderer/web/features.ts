/**
 * Hosted web (`VITE_WEB`) feature matrix — desktop-only surfaces amputated.
 *
 * `true` = surface enabled (desktop / Tauri). `false` = hidden or no-op
 * on the hosted SPA. All flags derive from `isWebClient()` so desktop
 * builds stay byte-identical when `VITE_WEB` is unset.
 *
 * Wire high-traffic UI entry points only; do not rewrite the app around
 * this module. See PRD prd-hosted-web-client-and-edge-delivery-v1.md §7 / §9.6.
 */

import { isWebClient } from '@/lib/is-web'
import {
  getDesktopChrome,
  isMacPlatform,
  TRAFFIC_LIGHT_SPACER_PX as DESKTOP_TRAFFIC_LIGHT_SPACER_PX,
} from '@/lib/desktop-chrome'

const desktop = !isWebClient()
const chrome = getDesktopChrome()

export const webFeatures = {
  /** Native embedded Browser pane (WKWebView child). */
  browserPane: desktop,
  /** Tauri app auto-updater (check / download / install & relaunch). */
  appUpdater: desktop,
  /**
   * Settings → General → Developer tools (open Chromium DevTools via Tauri).
   * Desktop only — hosted web has no `open_app_devtools` invoke target.
   */
  appDevTools: desktop,
  /**
   * macOS FDA / Accessibility / Mic permissions Settings section. macOS
   * only: its checks and System Settings links do nothing on Windows or
   * Linux (`commands/permissions.rs` reports "granted" there).
   */
  permissions: desktop && isMacPlatform(),
  /** Multi-host ServerSwitcher + Add server (hosted web is single same-origin). */
  multiHost: desktop,
  /**
   * prd-zen-mode-v1 Z2 — Zen Mode (Home's second face). Desktop only: the
   * hosted web client shows no Zen toggle and never calls `/cli/zen/*`.
   * Windows has its own switch in `lib/zen/zen-platform.ts` (on since G-Win).
   */
  zen: desktop,
  /**
   * Settings → Compute → "This computer" (make this machine a compute node).
   * Desktop only: the hosted web client has no local daemon to install a
   * node on; it still shows the focused server's nodes.
   */
  computeLocal: desktop,
  /** This computer's own server (the desktop app's daemon); hosted web has none. */
  localDaemon: desktop,
  /**
   * macOS traffic-light (close/min/max) left inset. Owned by desktop-chrome:
   * only true on macOS desktop (0 on Win/Linux + hosted web).
   */
  trafficLightSpacer: chrome.trafficLightSpacer,
} as const

/** Width (px) reserved for traffic lights; 0 on web / Win / Linux. */
export const TRAFFIC_LIGHT_SPACER_PX = DESKTOP_TRAFFIC_LIGHT_SPACER_PX

export type WebFeatures = typeof webFeatures
