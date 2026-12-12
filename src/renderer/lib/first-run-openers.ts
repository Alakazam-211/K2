// Setup checklist: what each row's `opens` value opens. Every opener opens
// the thing itself (Apple's installer, the sign-in sheet, the agent-reports
// card, the folder pick, the pairing block, the account prompt, the Kessel
// sheet, Kessel's Thread), never
// a page to go looking on. A value this client doesn't know does nothing.

import { useSettingsStore } from '@/stores/settings'
import { requestLlmSignIn } from '@/stores/llm-sign-in-request'
import { usePhonePairingFocusStore } from '@/stores/phone-pairing-focus'
import { useOwnerAccountPromptReopenStore } from '@/stores/owner-account-prompt-reopen'
import { promptEligible } from '@/components/OwnerAccountPrompt/OwnerAccountPrompt'
import { startAddWorkspace } from '@/lib/start-add-workspace'
import { useFirstRunStore, type FirstRunOpens } from '@/stores/first-run'
import { openKesselSheet } from '@/stores/kessel-sheet'
import { openWorkspaceChat } from '@/lib/open-workspace-thread'
import { useToastStore } from '@/stores/toast'
import { installGitTools, recheckGitTools } from '@/lib/git-tools'
import { copyToClipboard } from '@/components/common/chat-copy'
import { openAgentReportsCard } from '@/stores/agent-reports-card'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { startTunnelGuide } from '@/lib/tours/guide-tunnel'
import { startPhoneGuide } from '@/lib/tours/guide-phone'

/** `kessel_thread_cos` failed to start the hire; the daemon's reason follows. */
export const COS_START_FAILED_TEXT = "Couldn't start hiring your Chief of Staff"

/** Post "Let's hire my Chief of Staff." into Kessel's Thread as this person,
 *  then open Kessel's Chat tab in the view the person last had it in.
 *  A refusal is a toast. */
export async function startChiefOfStaffHire(): Promise<void> {
  try {
    const workspaceId = await useFirstRunStore.getState().startChiefOfStaff()
    await openWorkspaceChat(workspaceId)
  } catch (e) {
    const why = (e instanceof Error ? e.message : String(e)).replace(/^Error:\s*/, '')
    useToastStore.getState().addToast(why ? `${COS_START_FAILED_TEXT}: ${why}` : `${COS_START_FAILED_TEXT}.`, 'error', 6000)
  }
}

/** `dev_tools` couldn't open Apple's installer; the daemon's reason follows. */
export const DEV_TOOLS_INSTALL_FAILED_TEXT = "Couldn't open Apple's installer"

/** Open Apple's installer on the server's Mac (`POST /cli/git-tools/install`,
 *  `xcode-select --install`), then read the list again: the row says the
 *  installer is open (`note: installing`), or reads done when git already
 *  runs. A click while it is already open runs nothing again (the daemon
 *  answers `started: already_installing`). A refusal is a toast. */
export async function startDevToolsInstall(): Promise<void> {
  // Apple's installer must come up in front of this window: drop
  // always-on-top before it opens (the daemon then brings the installer
  // forward once it is up).
  await dropAlwaysOnTop()
  try {
    await installGitTools()
  } catch (e) {
    const why = (e instanceof Error ? e.message : String(e)).replace(/^Error:\s*/, '')
    useToastStore.getState().addToast(why ? `${DEV_TOOLS_INSTALL_FAILED_TEXT}: ${why}` : `${DEV_TOOLS_INSTALL_FAILED_TEXT}.`, 'error', 6000)
  } finally {
    void useFirstRunStore.getState().load()
  }
}

/** This window stops floating over other apps' windows. A client with no
 *  native window (the web client) has nothing to change. */
async function dropAlwaysOnTop(): Promise<void> {
  try {
    await getCurrentWindow().setAlwaysOnTop(false)
  } catch {
    // No native window here: nothing floats.
  }
}

/** `dev_tools`'s Check again couldn't ask the server; its reason follows. */
export const DEV_TOOLS_RECHECK_FAILED_TEXT = "Couldn't check for git"

/** Check again on `dev_tools` (`POST /cli/git-tools/recheck`): the server
 *  looks for git now, then the list is read again, so the row reads done
 *  once git runs. A failure is a toast. */
export async function checkDevToolsAgain(): Promise<void> {
  try {
    await recheckGitTools()
  } catch (e) {
    const why = (e instanceof Error ? e.message : String(e)).replace(/^Error:\s*/, '')
    useToastStore.getState().addToast(why ? `${DEV_TOOLS_RECHECK_FAILED_TEXT}: ${why}` : `${DEV_TOOLS_RECHECK_FAILED_TEXT}.`, 'error', 6000)
  } finally {
    void useFirstRunStore.getState().load()
  }
}

/** Said once Linux's install line is copied. */
export const DEV_TOOLS_COPIED_TEXT = 'Run it in a terminal. This step finishes by itself.'
/** The copy failed; the reason follows. */
export const DEV_TOOLS_COPY_FAILED_TEXT = "Couldn't copy the command"

/** `dev_tools` on Linux: copy the install line the row shows. There is no
 *  installer to open, so the person runs it in a terminal; the server
 *  notices git by itself. */
export async function copyDevToolsCommand(command: string): Promise<void> {
  try {
    await copyToClipboard(command)
  } catch (e) {
    const why = (e instanceof Error ? e.message : String(e)).replace(/^Error:\s*/, '')
    useToastStore.getState().addToast(why ? `${DEV_TOOLS_COPY_FAILED_TEXT}: ${why}` : `${DEV_TOOLS_COPY_FAILED_TEXT}.`, 'error', 6000)
    return
  }
  useToastStore.getState().addToast(DEV_TOOLS_COPIED_TEXT, 'success', 6000)
}

const OPENERS: Record<FirstRunOpens, () => void> = {
  dev_tools: () => void startDevToolsInstall(),
  llm_sign_in: () => requestLlmSignIn({ choose: true }),
  agent_reports: () => openAgentReportsCard('row'),
  add_workspace: () => void startAddWorkspace(),
  // Tunnel and phone: the page, then its short guide once the page draws
  // (lib/tours/guides).
  tunnel: () => {
    useSettingsStore.getState().openSettings('k2-connect')
    void startTunnelGuide()
  },
  phone: () => {
    usePhonePairingFocusStore.getState().requestPhonePairingFocus()
    useSettingsStore.getState().openSettings('companion')
    void startPhoneGuide()
  },
  owner_account_prompt: () => {
    // The prompt shows only in this computer's main window; anywhere else
    // the same choice is General → Your account.
    if (promptEligible()) useOwnerAccountPromptReopenStore.getState().reopen()
    else useSettingsStore.getState().openSettings('general')
  },
  kessel_sheet: () => openKesselSheet(),
  kessel_thread_cos: () => void startChiefOfStaffHire(),
}

function hasOpener(opens: string): opens is FirstRunOpens {
  return Object.prototype.hasOwnProperty.call(OPENERS, opens)
}

/** Run the opener for `opens`. False (and nothing happens) for a value
 *  this client doesn't know. */
export function openFirstRunTarget(opens: string | null | undefined): boolean {
  if (!opens || !hasOpener(opens)) return false
  OPENERS[opens]()
  return true
}
