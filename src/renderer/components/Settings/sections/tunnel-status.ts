// Settings → Tunnel: what the status card says. One answer to "can this
// server be reached from outside, at which address, and what do I do next",
// worked out from the daemon's tunnel status and config plus what this
// window is doing (signing in, turning on). Pure, so every state is tested.

import type { HealthTone } from './ConnectionsParts'
import { boxHost } from '@/lib/hosts'
import { PRODUCT_NAME } from '@/lib/brand'
import { ACCOUNT_NAME, ACCOUNT_SITE } from '@/lib/brand-copy'

export type TunnelState =
  | 'loading'
  | 'read-failed'
  | 'not-set-up'
  | 'ready'
  | 'paused'
  | 'released'
  | 'connecting'
  | 'reachable'
  | 'repair'
  | 'failed'
  | 'missing-helper'

/** The one next step the card offers. */
export type TunnelAction = 'turn-on' | 'turn-off' | 'try-again' | 'repair' | 'check-again' | null

export interface TunnelFacts {
  /** The daemon answered GET /cli/tunnel/status at least once. */
  loaded: boolean
  /** Why the last status read failed (null = it didn't). */
  readError: string | null
  running: boolean
  /** false = the person turned it off (persists across restarts). */
  enabled?: boolean
  /** This computer gave up its address. */
  released?: boolean
  frpcInstalled: boolean
  /** The SERVER's OS (`macos` / `windows` / `linux`, from the daemon's
   *  status; this window may be viewing a remote server). Absent from
   *  daemons before 0.47.6: the advice is then neutral. */
  os?: string | null
  /** Where the server looks for its bundled frpc (0.47.6+). */
  frpcExpected?: string | null
  /** A token is saved, so there is something to turn on. */
  tokenSet: boolean
  /** The address label (`alex` for alex.k2.dev), '' when none. */
  subdomain: string
  signedIn: boolean
  /** The signed-in account owns at least one address. */
  hasAddresses: boolean
  /** A Turn on or address switch is in flight from this window. */
  starting: boolean
  /** Why the last Turn on failed (null = it didn't). */
  startError: string | null
  /** Running, but the encrypted listener holds another name's certificate. */
  listenerName: string | null
}

export interface TunnelSummary {
  state: TunnelState
  tone: HealthTone
  /** The status word beside the dot. */
  word: string
  /** One plain sentence: what this means and what to do. */
  hint: string
  action: TunnelAction
  /** The server's own reason, shown quietly after the hint. */
  detail: string | null
  /** A page that helps with the next step (null = none). */
  link?: { href: string; label: string } | null
}

export const FRP_RELEASES_URL = 'https://github.com/fatedier/frp/releases'

/** What to do when the server's frpc is missing, by the server's OS:
 *  Windows Security quarantines frpc.exe as a false positive, Homebrew is
 *  macOS only, Linux has a package manager. An unknown OS (a daemon from
 *  before 0.47.6) gets advice that fits any of them. */
export function missingHelperAdvice(
  os: string | null | undefined,
  frpcExpected: string | null | undefined,
): { hint: string; link: TunnelSummary['link'] } {
  switch (os) {
    case 'windows':
      return {
        hint:
          'Windows Security probably removed frpc.exe, the helper program the connection needs. On the server, open Windows Security → Virus & threat protection → Protection history, choose Allow on device (or Restore) for frpc.exe, then choose Check again.' +
          (frpcExpected ? ` ${PRODUCT_NAME} looks for it at ${frpcExpected}.` : ''),
        link: null,
      }
    case 'macos':
      return {
        hint: "The connection needs a helper program called frpc, and it isn't on this server. Install it with Homebrew or from the frp releases page, then choose Check again.",
        link: { href: FRP_RELEASES_URL, label: 'Open the frp releases page' },
      }
    case 'linux':
      return {
        hint: `The connection needs a helper program called frpc, and it isn't on this server. Reinstall ${PRODUCT_NAME}, or install frpc with the package manager, then choose Check again.`,
        link: null,
      }
    default:
      return {
        hint: `The connection needs a helper program called frpc, and it isn't on this server. Reinstall ${PRODUCT_NAME}, or get frpc from the frp releases page, then choose Check again.`,
        link: { href: FRP_RELEASES_URL, label: 'Open the frp releases page' },
      }
  }
}

export const hostOf = (sub: string): string => boxHost(sub)

export function summarizeTunnel(f: TunnelFacts): TunnelSummary {
  const sub = f.subdomain.trim()
  const host = sub ? hostOf(sub) : ''
  const base = { detail: null as string | null }
  if (!f.loaded) {
    if (f.readError) return { ...base, state: 'read-failed', tone: 'error', word: 'Unknown', hint: '', action: 'try-again', detail: f.readError }
    return { ...base, state: 'loading', tone: 'neutral', word: 'Checking…', hint: '', action: null }
  }
  if (f.starting) {
    return {
      ...base,
      state: 'connecting',
      tone: 'neutral',
      word: 'Connecting…',
      hint: host ? `Connecting ${host}. This takes a few seconds.` : 'Connecting. This takes a few seconds.',
      action: null,
    }
  }
  if (f.running) {
    if (f.listenerName && sub && f.listenerName.toLowerCase() !== sub.toLowerCase()) {
      return {
        ...base,
        state: 'repair',
        tone: 'warn',
        word: 'Needs a repair',
        hint: `The connection is on, but its security certificate is still for ${hostOf(f.listenerName)}, so apps can't connect directly. Repair it; the connection stays on.`,
        action: 'repair',
      }
    }
    return {
      ...base,
      state: 'reachable',
      tone: 'ok',
      word: 'Reachable',
      hint: `Your phone and other computers can reach this server at this address. Add it under Connected Servers on another computer, or pair ${PRODUCT_NAME} Companion.`,
      action: 'turn-off',
    }
  }
  if (!f.frpcInstalled) {
    const advice = missingHelperAdvice(f.os, f.frpcExpected)
    return {
      ...base,
      state: 'missing-helper',
      tone: 'error',
      word: "Can't turn on",
      hint: advice.hint,
      action: 'check-again',
      link: advice.link,
    }
  }
  if (f.startError) {
    return {
      ...base,
      state: 'failed',
      tone: 'error',
      word: "Couldn't turn on",
      hint: host
        ? `${PRODUCT_NAME} couldn't connect ${host}. Check this computer is online, then try again.`
        : `${PRODUCT_NAME} couldn't connect this server. Check this computer is online, then try again.`,
      action: 'try-again',
      detail: f.startError,
    }
  }
  if (f.released) {
    return {
      ...base,
      state: 'released',
      tone: 'warn',
      word: 'No handle',
      hint: f.signedIn
        ? 'This computer gave up its handle. Choose one below to use it here again.'
        : 'This computer gave up its handle. Sign in below and choose one to use it here again.',
      action: null,
    }
  }
  if (!f.tokenSet && !sub) {
    return {
      ...base,
      state: 'not-set-up',
      tone: 'neutral',
      word: 'Not set up',
      hint: !f.signedIn
        ? `Not reachable from the internet yet. Sign in to your ${ACCOUNT_NAME} account below to choose this server's handle.`
        : f.hasAddresses
          ? "Not reachable from the internet yet. Choose this server's handle below, then turn it on."
          : `Not reachable from the internet yet. Your ${ACCOUNT_NAME} account has no handles; get one at ${ACCOUNT_SITE}.`,
      action: null,
    }
  }
  if (f.enabled === false) {
    return {
      ...base,
      state: 'paused',
      tone: 'neutral',
      word: 'Off',
      hint: 'You turned the connection off. It stays off, even after a restart, until you turn it on here.',
      action: 'turn-on',
    }
  }
  return {
    ...base,
    state: 'ready',
    tone: 'neutral',
    word: 'Off',
    hint: host
      ? `Not reachable from the internet. Turn it on to reach this server at ${host}.`
      : 'Not reachable from the internet. Turn it on to reach this server.',
    action: 'turn-on',
  }
}
