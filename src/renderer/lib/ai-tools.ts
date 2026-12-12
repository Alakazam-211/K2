// The AI tools setup offers, and which of them Kessel can run on. One list:
// Kessel's sheet, the choice of tools and their words all read it, so a tool
// Kessel learns to run on is added here (and in the daemon, which refuses
// any other: `first_run_routes::signed_in_tool`).

import { CLI_INSTALL_LABELS, isInstallableCli } from '@/lib/ensure-cli'
import { LEAD_AGENT_NAME } from '@/lib/brand-copy'

/** The tools Kessel can use, in the checklist's order. */
export const KESSEL_TOOLS: readonly string[] = ['claude', 'codex', 'grok']

/** The tools the choice also offers that only other agents can run on yet,
 *  in the order it shows them. */
export const OTHER_AGENT_TOOLS: readonly string[] = ['gemini', 'agy']

/** Antigravity: it has no token on this server, so the server never lists
 *  it; it signs in by itself, in the agent's terminal. */
export const ANTIGRAVITY = 'agy'

/** Tools that ask something in their own terminal before an agent's first
 *  answer: Antigravity signs in there (Continue with Google, or enterprise
 *  SSO) and asks whether to trust the folder; the Gemini CLI waits for its
 *  sign-in there even with an API key on the server. */
export const ASKS_IN_TERMINAL: readonly string[] = ['agy', 'gemini']

export function kesselRunsOn(tool: string): boolean {
  return KESSEL_TOOLS.includes(tool)
}

/** A tool's name on screen ("Codex", "Antigravity"). */
export function aiToolLabel(tool: string): string {
  return isInstallableCli(tool) ? CLI_INSTALL_LABELS[tool] : tool
}

/** What a person with `display` can do, where Kessel can't run on it. */
export function kesselCantRunText(display: string): string {
  return `${LEAD_AGENT_NAME} can’t run on ${display} yet; your other agents can.`
}

/** "Claude, Codex and Grok", or with `last` "or". */
export function listWords(words: readonly string[], last: 'and' | 'or' = 'and'): string {
  if (words.length <= 1) return words.join('')
  return `${words.slice(0, -1).join(', ')} ${last} ${words[words.length - 1]}`
}
