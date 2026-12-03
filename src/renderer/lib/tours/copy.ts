// Every word a guided tour shows, in one place for review and for the
// brand test (`copy.brand.test.ts`).
//
// Rules for this file:
//  - Copy says what a part is for, never where it is or how it looks: the
//    ring does the pointing.
//  - No product, command or lead-agent name typed out: use PRODUCT_NAME,
//    CLI_NAME, LEAD_AGENT_NAME and INFRA_ZONE from the brand modules.
//  - No shortcut typed out: take it from the person's own bindings
//    (`pageShortcutLabel`, `metaChordLabel`) and pass it in.
//  - A `click` step's sentence ends by saying what to click.

import { PRODUCT_NAME } from '@/lib/brand'

/** The callout's own words. */
export const TOUR_UI_COPY = {
  stop: 'Stop tour',
  back: 'Back',
  next: 'Next',
  done: 'Done',
  /** The callout's accessible name when its copy is empty (never in a
   *  real tour; the first sentence labels it). */
  fallbackLabel: 'Tour step',
} as const

/** `2 of 8`: the step among the ones this window shows. */
export function tourCountText(n: number, of: number): string {
  return `${n} of ${of}`
}

/** A shortcut after a sentence, when the person has one bound. */
function withShortcut(sentence: string, chord: string | null): string {
  return chord ? `${sentence.replace(/\.$/, '')} (${chord}).` : sentence
}

/** The internal tour that exercises the engine in tests (no person sees it). */
export const INTERNAL_TOUR_COPY = {
  agents: 'Agents is where every workspace on this server lives, each one an agent. Open Agents to go on.',
  home: `Chats is your own page in ${PRODUCT_NAME}: your agents and conversations from any server. Open Chats to go on.`,
  settings: (chord: string | null): string =>
    withShortcut('Settings holds everything else: AI tokens, servers and each workspace’s settings.', chord),
} as const
