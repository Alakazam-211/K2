/**
 * "You're in K5 now", one toast, once, at the first start after this
 * computer switched from K2 (0.47.5: three of five testers couldn't tell
 * the switch had worked).
 *
 * - **When:** the takeover's own record says this version finished a switch
 *   here (`k5_takeover_status`'s `switchedAt`). Never after a normal update,
 *   a new install or Start fresh: they have no such record.
 * - **Once per switch:** the switch's time is kept on this computer when the
 *   toast shows. Not shown within {@link GIVE_UP_MS} of the start (something
 *   else stayed up): the next start tries again.
 * - **Never over anything:** "What's new" (with its "Enjoying …?" card)
 *   opens at this same first start, and "Create your admin user" can. It
 *   waits until the server says What's new was read, no dialog is up, and a
 *   pane can show it, twice in a row.
 */
import { TAKES_OVER, takeoverStatus } from '@/lib/k5-k2-import-apply'
import { PRODUCT_NAME } from '@/lib/brand'
import { daemonCliGet } from '@/lib/daemon-cli'
import { primaryScope } from '@/kessel/server-scope'
import { adminUserNeeded } from '@/components/OwnerAccountPrompt/OwnerAccountPrompt'
import { toastHasPlace } from '@/components/Toast/Toast'
import { useToastStore } from '@/stores/toast'

/** Design's words (12-12). All three live in the home the switch moved, on
 *  a Mac and on Linux: the agents and their chats, and the saved servers'
 *  list (connect-hosts.json). Themes and the app's other choices kept on
 *  this computer don't come along, so it doesn't say "settings". */
export const SWITCHED_TEXT = `You’re in ${PRODUCT_NAME} now. Your agents, chats and servers are here.`

/** The switch (its `switchedAt`) the notice was shown for. */
export const LS_SWITCHED_SHOWN = 'k2.switchedNotice.shown'
export const LOOK_EVERY_MS = 2000
export const GIVE_UP_MS = 10 * 60_000
/** Long enough to read while the first screen settles; × closes it. */
export const SHOW_MS = 20_000

/** Nothing else is up, or about to open by itself. */
async function roomForIt(): Promise<boolean> {
  if (document.querySelector('[data-scrim]') || !toastHasPlace()) return false
  if (await adminUserNeeded()) return false
  try {
    // Until it is read, "What's new" is open or about to be.
    const news = await daemonCliGet<{ has_new?: unknown }>(primaryScope(), 'whats_new')
    return news.has_new === false && !document.querySelector('[data-scrim]')
  } catch {
    return false
  }
}

/** Show it when there is room. Returns the stop (the window closed). Never
 *  throws. */
export function watchForSwitchedNotice(): () => void {
  let stopped = false
  let timer: ReturnType<typeof setTimeout> | undefined
  void (async () => {
    if (!TAKES_OVER) return
    const at = await takeoverStatus().then(
      (s) => s.switchedAt,
      () => null
    )
    if (stopped || typeof at !== 'number' || localStorage.getItem(LS_SWITCHED_SHOWN) === String(at)) return
    const until = Date.now() + GIVE_UP_MS
    let clear = 0
    const look = async (): Promise<void> => {
      clear = (await roomForIt()) ? clear + 1 : 0
      if (stopped) return
      if (clear >= 2) {
        localStorage.setItem(LS_SWITCHED_SHOWN, String(at))
        useToastStore.getState().addToast(SWITCHED_TEXT, 'info', SHOW_MS)
      } else if (Date.now() < until) timer = setTimeout(() => void look(), LOOK_EVERY_MS)
    }
    timer = setTimeout(() => void look(), LOOK_EVERY_MS)
  })().catch((e: unknown) => console.debug('[k5] the switched notice:', e))
  return () => {
    stopped = true
    clearTimeout(timer)
  }
}
