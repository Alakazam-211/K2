/**
 * The words of K5's first screen beside an idle K2 home, as K.11 (K5
 * Design's restart-flow redraw, 0.47.5) gives them. Built only for the
 * brand that takes over (`entry.ts`), so the app replaced is named as such
 * and this app by its own name (PRODUCT_NAME): only "K2" is written out.
 */
import { PRODUCT_NAME, SUPPORT_EMAIL } from '@/lib/brand'

/** The app this one takes over from. */
const OLD = 'K2'
const NEW = PRODUCT_NAME

export const F = {
  // k11-choice
  titleMac: `${OLD} is on this Mac`,
  titleOther: `${OLD} is on this computer`,
  switchLead: `Switch from ${OLD}:`,
  switchBodyMac: `confirm once in ${OLD}, and ${NEW} takes over your server list, sign-ins and vault, then restarts.`,
  /** Linux: the one confirm is the login password, on this screen. */
  switchBodyLinux: `confirm once with your login password, and ${NEW} takes over your server list, sign-ins and vault, then restarts.`,
  freshLead: 'Start fresh:',
  freshBody: `${NEW} starts empty, and ${OLD} stays as it is.`,
  switchFromK2: `Switch from ${OLD}`,
  fresh: 'Start fresh',
  // k11-fresh-confirm
  freshConfirmTitle: 'Start fresh?',
  freshConfirmBody: `${OLD} stays as it is, but you can’t switch from it later.`,
  // Linux: the login password
  passwordLine: `Confirm the switch with your login password. ${NEW} moves ${OLD}’s home and starts in its place.`,
  loginPassword: 'Your login password',
  confirmWithPassword: 'Confirm with your password',
  notDone: 'Not confirmed, so nothing was changed.',
  // k11-confirm-in-k2
  confirmInK2Title: `Confirm the switch in ${OLD}`,
  stepOneBefore: `In ${OLD}, choose `,
  stepOneBold: `Download ${NEW}`,
  stepOneAfter: '. It uses this copy, so nothing downloads.',
  stepTwo: 'Confirm with Touch ID or your password.',
  carriesOn: `${NEW} carries on by itself.`,
  waitingForK2: `Waiting for ${OLD}…`,
  k2NotOpened: `${OLD} couldn’t be opened. Open ${OLD} and pick Download ${NEW} there.`,
  // k11-switching
  switchingTitle: `Switching from ${OLD}…`,
  switchingBody: `${OLD} closes while ${NEW} takes over. Then ${NEW} restarts by itself.`,
  /** Instead of the line above while K2 is still gathering them. */
  handingOver: `Waiting for ${OLD} to hand over your servers and sign-ins. With many servers this can take a few minutes. Keep ${OLD} open.`,
  // k11-restart-failed
  doneTitle: 'The switch is done',
  restartFailed: `${NEW} couldn’t restart by itself.`,
  restart: `Restart ${NEW}`,
  // k11-still
  stillTitle: `Still switching from ${OLD}…`,
  stillBody: `This is taking longer than usual. ${NEW} restarts by itself when it’s done.`,
  stillHint: `You can also restart ${NEW} now: it finishes the switch, or undoes it, as it opens.`,
  // The returns to the choice (Callouts)
  cancelled: `The switch was cancelled in ${OLD}.`,
  timedOut: `The switch didn’t start in ${OLD} within 10 minutes.`,
  k2Closed: `${OLD} was closed before the switch started.`,
  expired: `${OLD} stopped waiting for ${NEW}.`,
  stoppedPrefix: 'The switch stopped: ',
  stoppedPlain: `The switch stopped in ${OLD}.`,
  undone: `The switch didn’t finish, so ${NEW} put ${OLD} back as it was.`,
  notHandedOver: `${OLD} didn’t hand over your servers and sign-ins in time, so nothing was changed. Keep ${OLD} open and choose Switch from ${OLD} again. If it stops again, wait 15 minutes, then confirm in ${OLD} once more.`,
  closedHandingOver: `${OLD} was closed before it had handed over your servers and sign-ins, so nothing was changed. Open ${OLD}, wait 15 minutes, then choose Switch from ${OLD} again and keep ${OLD} open.`,
  refused: `${NEW} couldn’t start the switch, so nothing was changed.`,
  moveToApplications: `Move ${NEW} to your Applications folder, then open it again.`,
  // k11-unfinished
  unfinishedTitle: `The switch from ${OLD} isn’t finished`,
  /** The engine's `RollbackIncomplete` (or the launch's hold): not
   *  committed, and the undo stopped part-way. Every launch's recovery
   *  undoes the journal again (`Takeover::recover`); after the veto it
   *  can't commit, so "again" is putting K2 back. */
  unfinishedBody: `${NEW} couldn’t finish the switch, or put ${OLD} back as it was. Each time ${NEW} opens, it tries again to put ${OLD} back.`,
  /** Before the commit nothing deletes the person's things: K2's app goes
   *  to the Trash only after a finished switch (`trash_old`); the home is
   *  renamed and linked, never removed (`home_move`); the workspace move
   *  isn't wired (`daemon_main`'s `before_rewrite`), so agents' folders
   *  aren't touched. The undo deletes only K5's own vault items. */
  unfinishedSafe: `Nothing of yours was deleted: ${OLD} is still on this computer with your chats and settings, and your agents’ own folders weren’t touched.`,
  /** No daemon runs on this screen, so the report dialog and
   *  `k5 send-feedback` can't send from it: the support address can. */
  unfinishedHelp: `If it stops here again, tell us what happened: write to ${SUPPORT_EMAIL}.`,
  cancel: 'Cancel',
}

/** `k11-k2-stopped`: the clause after "The switch stopped: ", keyed by the
 *  final reason K5 classified K2's code to (`import_record::classify`),
 *  never by K2's raw code. A reason not here gets "The switch stopped in
 *  K2." with no colon. */
export const STOPPED_CLAUSES: Readonly<Record<string, string>> = {
  'k5-not-genuine': `${OLD} couldn’t confirm that this copy of ${NEW} is genuine.`,
  'k5-too-old': `this copy of ${NEW} is older than ${OLD} accepts.`,
  'keychain-would-prompt': 'this Mac would have asked for your password to read the vault key.',
  'keychain-error': 'this Mac’s keychain returned an error.',
  'k2-not-waiting': `${OLD} had stopped waiting for ${NEW}.`,
}

/** `k11-refused`'s k2-too-old line; `version` is the K2 a switch needs
 *  (`plan::predecessor::bridge_version()`, sent as `k2Bridge`). The way
 *  holds in every K2 that can be below it (0.45 to 0.46.20): Settings →
 *  General opens on the tab with the app's version row, which has a
 *  "Check for updates" button and installs what it finds. The buttons
 *  after it differ by version and system, so none is named. */
export function updateK2First(version: string): string {
  return `Update ${OLD} to ${version} first: in ${OLD}, open Settings → General, check for updates and install it. Then come back here and switch.`
}
