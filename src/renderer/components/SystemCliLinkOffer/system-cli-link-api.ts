// The after-switch card's calls (12-09): the root-owned
// /usr/local/bin/k2 that still runs K2.app's command. The app decides
// nothing here: k5_system_cli_link_offer says whether to ask (a Mac, the
// switch committed, no other account on K2, not asked before, a link into
// K2.app left); k5_system_cli_link_answer runs macOS's admin prompt and
// records the answer so the card never comes back.

import { invoke } from '@tauri-apps/api/core'
import { BRAND_ID } from '@/lib/brand'

export interface CliLinkOffer {
  /** The links it would repoint (`/usr/local/bin/k2`, …). */
  links: string[]
  /** What they run now (inside K2.app) and after (this app's command). */
  from: string
  to: string
  /** The one command a person runs themselves. */
  manualCommand: string
}

export interface CliLinkAnswer {
  outcome: 'repointed' | 'declined' | 'failed' | 'nothing'
  manualCommand: string | null
  detail: string
}

/** The offer, or null (nothing to ask; any other brand never asks). */
export async function fetchCliLinkOffer(brandId: string = BRAND_ID): Promise<CliLinkOffer | null> {
  if (brandId !== 'k5') return null
  return (await invoke<CliLinkOffer | null>('k5_system_cli_link_offer')) ?? null
}

/** The person's answer: `repoint` asks macOS for an admin, else the no. */
export function answerCliLinkOffer(repoint: boolean): Promise<CliLinkAnswer> {
  return invoke<CliLinkAnswer>('k5_system_cli_link_answer', { repoint })
}
