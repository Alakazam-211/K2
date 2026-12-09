/**
 * The words of K5's first screen beside an idle K2 home (Rosson 12-05: one
 * confirm, a password on every system, never the vault password). Built
 * only for the brand that takes over (`entry.ts`), so the app replaced is
 * named as such and this app by its own name.
 */
import { PRODUCT_NAME } from '@/lib/brand'

/** The app this one takes over from. */
const OLD = 'K2'
const NEW = PRODUCT_NAME

export const F = {
  title: `${OLD} is on this computer`,
  body: `Switch from ${OLD} to bring your server list, sign-ins and vault into ${NEW}, or start fresh with nothing of ${OLD}’s.`,
  switchFromK2: `Switch from ${OLD}`,
  fresh: 'Start fresh',
  passwordLine: `Confirm the switch with your login password. ${NEW} moves ${OLD}’s home and starts in its place.`,
  loginPassword: 'Your login password',
  confirmWithPassword: 'Confirm with your password',
  waitingInK2: `Finish the switch in ${OLD}: confirm there with Touch ID or your password.`,
  working: `Switching from ${OLD}…`,
  rolledBack: `The switch didn’t finish, so ${OLD} is back as it was. Nothing was lost.`,
  notDone: 'Not confirmed, so nothing was changed.',
  k2NotOpened: `${OLD} couldn’t be opened. Open ${OLD} and pick Download ${NEW} there.`,
  k2Failed: `${OLD} couldn’t finish the switch.`,
  k2Stopped: `The switch in ${OLD} was cancelled or timed out. Nothing was changed.`,
  cancel: 'Cancel',
  back: 'Back',
  openNew: `Open ${NEW}`,
  reopenFailed: `The switch is done, but ${NEW} couldn’t start again by itself. Open ${NEW} to finish.`,
  stillSwitching: `Still switching… If it doesn’t finish, open ${NEW} again: it picks up where it stopped.`,
}
