/**
 * The words of the K2 → K5 handover (K2 Design, k2-dexter/.k2/prds/
 * k5-bridge/design.md, with the 11-28 "servers don't move" wording and the
 * v2 additions G–J). One place, so the Steward reads them together.
 *
 * Built only for the brand that serves the handover (`serve.ts`), so the
 * product names are this brand's own and the new app's.
 */
import { LOGIN_NAME, PRODUCT_NAME } from '@/lib/brand'

/** This app (the one handing over). */
const OLD = PRODUCT_NAME
/** The app that replaces it (the signed successor block names it too). */
export const NEW_APP = 'K5'
const NEW = NEW_APP

export const W = {
  // State 1: the top-bar pill.
  pill: `${NEW} is ready`,
  pillTitle: `${OLD} is becoming ${NEW}`,

  // State 2: the sheet.
  sheetTitle: `${OLD} is becoming ${NEW}`,
  sheetBody: `Same app, new name. Download ${NEW} and it opens already signed in, with your server list, chats and agents. Nothing on your servers changes.`,
  whatChanges: 'What changes',
  whatChangesItems: ['The name and the icon'],
  whatStays: 'What stays the same',
  whatStaysItems: ['Your servers, agents, chats and files', 'Your sign-ins and your vault'],
  afterSwitch: `After the switch, you use ${NEW} instead of ${OLD} on this computer.`,
  download: `Download ${NEW}`,
  remindLater: 'Remind me later',

  // deb, rpm and Arch: the package command instead of a download.
  packageIntro: `${NEW} installs from a package here. Run this in a terminal:`,
  copy: 'Copy',
  copied: 'Copied',

  // State 3: the Settings → General row (Design's guess: the sheet's body
  // with the after-the-switch line).
  settingsTitle: `${OLD} is becoming ${NEW}`,
  settingsDetail: `Same app, new name. Download ${NEW} and it opens already signed in, with your server list, chats and agents. After the switch, you use ${NEW} instead of ${OLD} on this computer.`,

  // States 4a–4c: the steps.
  stepDownload: `Downloading ${NEW}`,
  stepMoveWithServer: 'Bringing over your server list, sign-ins and this computer’s server',
  stepMove: 'Bringing over your server list and sign-ins',
  stepOpen: `Opening ${NEW}`,
  cancel: 'Cancel',
  dontQuit: `This takes a moment. Don’t quit ${OLD}.`,

  // State 4a′: the confirm view.
  confirmTitle: 'Confirm the switch',
  confirmBody: `${NEW} is downloaded and checked. When you confirm, ${OLD} hands these to ${NEW}, once:`,
  itemServerList: 'This app’s server list',
  itemSignIns: 'Your sign-ins to those servers',
  itemConnect: `Your ${LOGIN_NAME} sign-in`,
  itemVault: 'Your vault key',
  itemVaultMac: `${NEW} then gives your vault a new key, so ${OLD}’s copy stops working.`,
  itemServer: 'This computer’s server',
  itemServerSub: `${NEW} takes it over. Its agents keep running.`,
  confirmMuted: `They go straight from ${OLD} to ${NEW} and aren’t saved to any new file. Nothing on your servers changes.`,
  confirmTouchId: 'Confirm with Touch ID',
  confirmPassword: 'Confirm with your password',
  confirmWindowsHello: 'Confirm with Windows Hello',
  waitingTouchId: 'Waiting for Touch ID…',
  waitingPassword: 'Waiting for your password…',
  waitingWindowsHello: 'Waiting for Windows Hello…',
  notConfirmed: 'Not confirmed, so nothing was handed over.',

  // 6a–6c.
  downloadStopped: 'The download stopped. Check your connection, then try again.',
  stoppedAt: (got: string, total: string) => `Stopped at ${got} of ${total}`,
  needSpace: (size: string) => `${NEW} needs ${size} free. Free some space, then try again.`,
  tryAgain: 'Try again',
  moveFailed: `The switch didn’t finish, so ${OLD} still works as before. ${NEW} shows what went wrong.`,
  // A check K5 didn't pass, before anything was read (no Design words yet).
  checkFailed: `${NEW} didn’t pass ${OLD}’s checks, so nothing was handed over. Try again later.`,
  close: 'Close',
  openNew: `Open ${NEW}`,
  of: (got: string, total: string) => `${got} of ${total}`,

  // State 5: the moved screen.
  movedTitle: `${OLD} has moved to ${NEW}`,
  movedServer: `${NEW} now runs this computer’s server.`,
  movedTrashed: `${NEW} has moved ${OLD} to the Trash.`,
  movedKept: `You can remove ${OLD} when no one on this computer uses it.`,
  cleanupLine: `${OLD}’s old copies of your sign-ins and vault key are still on this Mac.`,
  cleanupRunning: 'Removing them…',
  cleanupRetry: 'Try again',

  // State 5′: the interrupted screen.
  interruptedTitle: `The switch to ${NEW} was interrupted`,
  interruptedBody: `Open ${NEW} to finish or undo it. ${OLD} stays paused until then.`,
  interruptedGoneBody: `${NEW} isn’t on this computer any more. Download it, and it finishes or undoes the switch. ${OLD} stays paused until then.`,
  restore: `Restore ${OLD}`,
  restoreTouchId: `Restore ${OLD} with Touch ID`,
  restorePassword: `Restore ${OLD} with your password`,
  restoreWindowsHello: `Restore ${OLD} with Windows Hello`,
  restoreMuted: `Restore ${OLD} cancels the switch. You’ll confirm with Touch ID or your password.`,
  restoreMutedWindows: `Restore ${OLD} cancels the switch. You’ll confirm with Windows Hello.`,
  restoreMutedLinux: `Restore ${OLD} cancels the switch. You’ll confirm with your login password.`,
  loginPassword: 'Your login password',
  restoreNotConfirmed: 'Not confirmed, so nothing was changed.',
  // v2.4: a switch that stopped mid-way (provisional words).
  midSwitchTitle: `${NEW} stopped mid-switch`,
  secondConfirm: `${NEW} was still bringing things over when it stopped. Restore ${OLD} anyway?`,
  moveBack: `Move back to ${OLD}`,
  restoring: `Restoring ${OLD}…`,
  restoredToast: `The switch to ${NEW} was cancelled. ${OLD} works as before.`,
  finishingTitle: `${NEW} is finishing the switch`,
  finishingBody: `${OLD} can’t open while it runs.`,
} as const

/** Bytes as the steps show them: "148 MB". */
export function mb(bytes: number): string {
  return `${Math.max(0, Math.round(bytes / 1_000_000))} MB`
}
