// The Home | Server bar's toggle (variant F): one button at the far left
// holding two cards. The mode you're in sits in front; the other peeks behind,
// up and to the right. A click, ⌃⌘0 (rebindable: Switch Home / Server) or
// ⌃⌘M swaps them (nav-swap.ts).
//
// - Home card: your accent (the applied palette's), with the house.
// - Server card: the server's colour, with the server icon (this computer:
//   the monitor). Server colours are per server and come later; until then
//   every server uses the neutral grey that the hue rule falls back to, so the
//   path for a real colour is already here (`navServerTint`).
//
// Each card is its own object: a frost card in Glass, a cut tile in Terminal,
// with nothing drawn around the pair (nav-home-server.css). The button is the
// hit area and carries the focus ring.

import { useEffect } from 'react'
import { HomeIcon, MonitorIcon, ServerIcon } from '@/components/icons/K2Icons'
import { isMacPlatform } from '@/lib/desktop-chrome'
import type { NavMode } from '@/stores/nav-mode'
import { useSettingsStore } from '@/stores/settings'
import { pageComboLabel } from '@/lib/page-shortcuts'
import { effectiveKeybinding } from '@shared/hotkeys'
import { NAV_SWAP_ARIA, NAV_SWAP_LABEL, retainNavSwapKey, swapNavMode } from './nav-swap'
import { useTip } from '@/lib/tip'

/** The grey a server shows until it has its own colour. */
export const NAV_SERVER_NEUTRAL = 'var(--color-text-muted)'

/** A server's colour in this window. Every server is neutral for now. */
export function navServerTint(_hostKey: string): string {
  return NAV_SERVER_NEUTRAL
}

/** The toggle's accessible name and tooltip. The tooltip names the
 *  Switch Home / Server binding (⌃⌘0 unless rebound); ⌃⌘M if it had none. */
export function navToggleWords(
  mode: NavMode,
  serverLabel: string,
  isMac: boolean,
  keybindings: Record<string, string> = {},
): { label: string; title: string } {
  const now = mode === 'home' ? 'Home' : `Server, ${serverLabel}`
  const to = mode === 'home' ? `Server: ${serverLabel}` : 'Home'
  const bound = effectiveKeybinding(keybindings, 'toggleNavMode', isMac)
  const chord = bound ? pageComboLabel(bound, isMac) : isMac ? NAV_SWAP_LABEL.mac : NAV_SWAP_LABEL.other
  return { label: `Mode: ${now}. Switch to ${to}`, title: `Switch to ${to} (${chord})` }
}

/** aria-keyshortcuts: the bound chord (if any), then the fixed ⌃⌘M. */
export function navToggleKeyshortcuts(isMac: boolean, keybindings: Record<string, string> = {}): string {
  const bound = effectiveKeybinding(keybindings, 'toggleNavMode', isMac)
  const aria = bound ? bound.replace(/\bCtrl\b/g, 'Control') : null
  return [aria, isMac ? NAV_SWAP_ARIA.mac : NAV_SWAP_ARIA.other].filter(Boolean).join(' ')
}

export default function NavModeToggle({
  mode,
  hostKey,
  serverLabel,
  local,
  pending = false,
}: {
  mode: NavMode
  /** The window's server (the Server mode's server). */
  hostKey: string
  serverLabel: string
  /** This computer: the monitor icon. */
  local: boolean
  /** The pending bar (a server swap connecting): shown, but a click and the
   *  swap key do nothing until the server is up. */
  pending?: boolean
}): React.JSX.Element {
  const tip = useTip()
  useEffect(() => (pending ? undefined : retainNavSwapKey()), [pending])
  const isMac = isMacPlatform()
  const keybindings = useSettingsStore((s) => s.keybindings)
  const words = navToggleWords(mode, serverLabel, isMac, keybindings)
  const card = (kind: NavMode, tint: string, icon: React.ReactNode): React.JSX.Element => (
    <span
      data-nav-card={kind}
      data-k2-chamfer="chip"
      data-front={mode === kind ? '' : undefined}
      data-back={mode === kind ? undefined : ''}
      style={{ ['--nav-card-tint' as string]: tint }}
    >
      {icon}
    </span>
  )
  return (
    <button
      type="button"
      data-nav-toggle={mode}
      data-k2-focus=""
      aria-label={words.label}
      title={tip(pending ? undefined : words.title)}
      aria-keyshortcuts={pending ? undefined : navToggleKeyshortcuts(isMac, keybindings)}
      aria-disabled={pending || undefined}
      onClick={pending ? undefined : () => swapNavMode()}
      className="no-drag"
      style={{
        // @ts-expect-error -- Electron-specific CSS property
        WebkitAppRegion: 'no-drag',
      }}
    >
      <span data-nav-stack="" aria-hidden>
        {card('home', 'var(--color-accent)', <HomeIcon size={14} />)}
        {card('server', navServerTint(hostKey), local ? <MonitorIcon size={14} /> : <ServerIcon size={14} />)}
      </span>
    </button>
  )
}

/** The connecting screen's bar (GateChrome): the toggle's room, empty, so the
 *  picker after it sits where Server mode puts it. Only with a second server. */
export function NavModeToggleFootprint({ shown }: { shown: boolean }): React.JSX.Element | null {
  if (!shown) return null
  return <span data-nav-toggle-footprint="" aria-hidden />
}
