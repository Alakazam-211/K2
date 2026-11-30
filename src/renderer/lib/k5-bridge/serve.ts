/**
 * Whether this build carries the K2 → K5 handover's renderer half (handover
 * v2: the "K5 is ready" pill, the sheet, the moved and interrupted
 * screens). True only in a build of the brand that serves the handover
 * (vite.config.ts folds `import.meta.env.VITE_K2_BRIDGE_SERVE`), never in
 * the web client: the switch is this computer's app's, and a browser has
 * none.
 *
 * Every entry point checks this before it imports anything from
 * `components/K5Bridge`, so a partner brand's bundle has none of it.
 */
import { isWebClient } from '@/lib/is-web'

export const BRIDGE_BUILT: boolean = import.meta.env.VITE_K2_BRIDGE_SERVE === '1'

/** The handover's renderer half runs here. */
export function bridgeServes(): boolean {
  return BRIDGE_BUILT && !isWebClient()
}
