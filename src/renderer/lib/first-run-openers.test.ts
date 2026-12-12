// @vitest-environment jsdom
//
// Setup checklist openers: each `opens` value opens its own target, and a
// value this client doesn't know does nothing.

import { beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  openSettings: vi.fn(),
  startAddWorkspace: vi.fn(async () => {}),
  eligible: true,
  calls: [] as string[],
  openWorkspaceChat: vi.fn(async (_id: string) => true),
  startChiefOfStaff: vi.fn(async () => 'ws-kessel'),
  addToast: vi.fn(),
  daemonCliPost: vi.fn(),
  load: vi.fn(async () => {}),
  copy: vi.fn(async (_text: string) => {}),
  setAlwaysOnTop: vi.fn(async (_on: boolean) => {}),
  tunnelGuide: vi.fn(async () => true),
  phoneGuide: vi.fn(async () => true),
}))

vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({
    setAlwaysOnTop: (on: boolean) => {
      h.calls.push(`onTop:${on}`)
      return h.setAlwaysOnTop(on)
    },
  }),
}))

vi.mock('@/stores/settings', () => ({
  useSettingsStore: { getState: () => ({ openSettings: h.openSettings }) },
}))
vi.mock('@/lib/start-add-workspace', () => ({ startAddWorkspace: h.startAddWorkspace }))
vi.mock('@/components/OwnerAccountPrompt/OwnerAccountPrompt', () => ({ promptEligible: () => h.eligible }))
vi.mock('@/lib/open-workspace-thread', () => ({ openWorkspaceChat: (id: string) => h.openWorkspaceChat(id) }))
vi.mock('@/stores/toast', () => ({ useToastStore: { getState: () => ({ addToast: h.addToast }) } }))
vi.mock('@/stores/first-run', () => ({
  useFirstRunStore: { getState: () => ({ startChiefOfStaff: h.startChiefOfStaff, load: h.load }) },
}))
vi.mock('@/lib/tours/guide-tunnel', () => ({ startTunnelGuide: () => h.tunnelGuide() }))
vi.mock('@/lib/tours/guide-phone', () => ({ startPhoneGuide: () => h.phoneGuide() }))
vi.mock('@/components/common/chat-copy', () => ({ copyToClipboard: (t: string) => h.copy(t) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(),
  daemonCliPost: (...a: unknown[]) => h.daemonCliPost(...a),
}))

import {
  COS_START_FAILED_TEXT,
  DEV_TOOLS_COPIED_TEXT,
  DEV_TOOLS_COPY_FAILED_TEXT,
  DEV_TOOLS_INSTALL_FAILED_TEXT,
  DEV_TOOLS_RECHECK_FAILED_TEXT,
  checkDevToolsAgain,
  copyDevToolsCommand,
  openFirstRunTarget,
  startChiefOfStaffHire,
  startDevToolsInstall,
} from './first-run-openers'
import { useKesselSheetStore } from '@/stores/kessel-sheet'
import { useLlmSignInRequestStore } from '@/stores/llm-sign-in-request'
import { usePhonePairingFocusStore } from '@/stores/phone-pairing-focus'
import { useOwnerAccountPromptReopenStore } from '@/stores/owner-account-prompt-reopen'

beforeEach(() => {
  h.openSettings.mockReset()
  h.tunnelGuide.mockClear()
  h.phoneGuide.mockClear()
  h.startAddWorkspace.mockClear()
  h.eligible = true
  useLlmSignInRequestStore.setState({ pending: null })
  usePhonePairingFocusStore.setState({ requestSeq: 0, handledSeq: 0 })
  useOwnerAccountPromptReopenStore.setState({ forced: false })
  useKesselSheetStore.setState({ isOpen: false })
  h.calls = []
  h.openWorkspaceChat.mockReset()
  h.openWorkspaceChat.mockImplementation(async (id: string) => {
    h.calls.push(`open:${id}`)
    return true
  })
  h.startChiefOfStaff.mockReset()
  h.startChiefOfStaff.mockImplementation(async () => {
    h.calls.push('start')
    return 'ws-kessel'
  })
  h.addToast.mockReset()
  h.daemonCliPost.mockReset()
  h.daemonCliPost.mockResolvedValue({ state: 'installing', started: 'started', howTo: [], waiting: [] })
  h.load.mockClear()
  h.copy.mockReset()
  h.copy.mockResolvedValue(undefined)
  h.setAlwaysOnTop.mockReset()
  h.setAlwaysOnTop.mockResolvedValue(undefined)
})

describe('openFirstRunTarget', () => {
  it("dev_tools POSTs the git-tools install (Apple's installer), then reads the list again", async () => {
    expect(openFirstRunTarget('dev_tools')).toBe(true)
    await vi.waitFor(() => expect(h.load).toHaveBeenCalledTimes(1))
    expect(h.daemonCliPost).toHaveBeenCalledTimes(1)
    expect(h.daemonCliPost.mock.calls[0][1]).toBe('git-tools/install')
    expect(h.addToast).not.toHaveBeenCalled()
    expect(h.openSettings).not.toHaveBeenCalled()
  })

  it("dev_tools drops this window's always-on-top before Apple's installer opens, so the installer isn't behind it", async () => {
    h.daemonCliPost.mockImplementation(async () => {
      h.calls.push('install')
      return { state: 'installing', started: 'started', howTo: [], waiting: [] }
    })
    await startDevToolsInstall()
    expect(h.setAlwaysOnTop).toHaveBeenCalledWith(false)
    expect(h.calls).toEqual(['onTop:false', 'install'])
  })

  it('dev_tools: a client with no native window still opens the installer', async () => {
    h.setAlwaysOnTop.mockRejectedValue(new Error('not a Tauri window'))
    await startDevToolsInstall()
    expect(h.daemonCliPost).toHaveBeenCalledTimes(1)
    expect(h.daemonCliPost.mock.calls[0][1]).toBe('git-tools/install')
    expect(h.addToast).not.toHaveBeenCalled()
  })

  it('dev_tools: a refusal is a toast, and the list is read again', async () => {
    h.daemonCliPost.mockRejectedValue(new Error('Apple’s command line tools are already installed'))
    await startDevToolsInstall()
    expect(h.addToast).toHaveBeenCalledWith(
      `${DEV_TOOLS_INSTALL_FAILED_TEXT}: Apple’s command line tools are already installed`,
      'error',
      6000,
    )
    expect(h.load).toHaveBeenCalledTimes(1)
  })

  it('dev_tools Check again POSTs the git-tools recheck, then reads the list again; a failure is a toast', async () => {
    await checkDevToolsAgain()
    expect(h.daemonCliPost).toHaveBeenCalledTimes(1)
    expect(h.daemonCliPost.mock.calls[0][1]).toBe('git-tools/recheck')
    expect(h.load).toHaveBeenCalledTimes(1)
    expect(h.addToast).not.toHaveBeenCalled()
    h.daemonCliPost.mockRejectedValue(new Error('daemon unreachable'))
    await checkDevToolsAgain()
    expect(h.addToast).toHaveBeenCalledWith(`${DEV_TOOLS_RECHECK_FAILED_TEXT}: daemon unreachable`, 'error', 6000)
    expect(h.load).toHaveBeenCalledTimes(2)
  })

  it('dev_tools on Linux: the click copies the install line and says to run it', async () => {
    await copyDevToolsCommand('sudo apt install git')
    expect(h.copy).toHaveBeenCalledWith('sudo apt install git')
    expect(DEV_TOOLS_COPIED_TEXT).toBe('Run it in a terminal. This step finishes by itself.')
    expect(h.addToast).toHaveBeenCalledWith(DEV_TOOLS_COPIED_TEXT, 'success', 6000)
    expect(h.daemonCliPost).not.toHaveBeenCalled()
    h.addToast.mockReset()
    h.copy.mockRejectedValue(new Error('clipboard refused'))
    await copyDevToolsCommand('sudo apt install git')
    expect(h.addToast).toHaveBeenCalledWith(`${DEV_TOOLS_COPY_FAILED_TEXT}: clipboard refused`, 'error', 6000)
  })

  it('llm_sign_in opens LLM tokens on the choice of tools, with none named', () => {
    expect(openFirstRunTarget('llm_sign_in')).toBe(true)
    expect(h.openSettings).toHaveBeenCalledWith('llm-tokens')
    expect(useLlmSignInRequestStore.getState().pending).toEqual({ choose: true })
  })

  it('add_workspace starts the folder pick and the Add Workspace dialog', () => {
    expect(openFirstRunTarget('add_workspace')).toBe(true)
    expect(h.startAddWorkspace).toHaveBeenCalledTimes(1)
    expect(h.openSettings).not.toHaveBeenCalled()
  })

  it('tunnel opens Settings on the tunnel, then its guide', () => {
    expect(openFirstRunTarget('tunnel')).toBe(true)
    expect(h.openSettings).toHaveBeenCalledWith('k2-connect')
    expect(h.tunnelGuide).toHaveBeenCalledTimes(1)
    expect(h.openSettings.mock.invocationCallOrder[0]).toBeLessThan(h.tunnelGuide.mock.invocationCallOrder[0])
    expect(h.phoneGuide).not.toHaveBeenCalled()
  })

  it('phone opens K2 Companion and asks for pairing, once per click', () => {
    expect(openFirstRunTarget('phone')).toBe(true)
    expect(h.openSettings).toHaveBeenCalledWith('companion')
    expect(h.phoneGuide).toHaveBeenCalledTimes(1)
    expect(h.openSettings.mock.invocationCallOrder[0]).toBeLessThan(h.phoneGuide.mock.invocationCallOrder[0])
    expect(h.tunnelGuide).not.toHaveBeenCalled()
    expect(usePhonePairingFocusStore.getState().takeRequest()).toBe(true)
    expect(usePhonePairingFocusStore.getState().takeRequest()).toBe(false)
    openFirstRunTarget('phone')
    expect(usePhonePairingFocusStore.getState().takeRequest()).toBe(true)
  })

  it('owner_account_prompt reopens the prompt where it can show', () => {
    expect(openFirstRunTarget('owner_account_prompt')).toBe(true)
    expect(useOwnerAccountPromptReopenStore.getState().forced).toBe(true)
    expect(h.openSettings).not.toHaveBeenCalled()
  })

  it('owner_account_prompt opens General where the prompt cannot show', () => {
    h.eligible = false
    expect(openFirstRunTarget('owner_account_prompt')).toBe(true)
    expect(useOwnerAccountPromptReopenStore.getState().forced).toBe(false)
    expect(h.openSettings).toHaveBeenCalledWith('general')
  })

  it('kessel_sheet opens the Kessel sheet', () => {
    expect(openFirstRunTarget('kessel_sheet')).toBe(true)
    expect(useKesselSheetStore.getState().isOpen).toBe(true)
    expect(h.openSettings).not.toHaveBeenCalled()
  })

  it("kessel_thread_cos starts the hire, then opens Kessel's chat in the view the person had (no view asked for)", async () => {
    expect(openFirstRunTarget('kessel_thread_cos')).toBe(true)
    await vi.waitFor(() => expect(h.openWorkspaceChat).toHaveBeenCalledWith('ws-kessel'))
    expect(h.calls).toEqual(['start', 'open:ws-kessel'])
    expect(h.addToast).not.toHaveBeenCalled()
  })

  it('kessel_thread_cos: a refusal is a toast and opens nothing', async () => {
    h.startChiefOfStaff.mockRejectedValue(new Error('only an Owner or Admin can start this'))
    await startChiefOfStaffHire()
    expect(h.openWorkspaceChat).not.toHaveBeenCalled()
    expect(h.addToast).toHaveBeenCalledWith(`${COS_START_FAILED_TEXT}: only an Owner or Admin can start this`, 'error', 6000)
  })

  it.each(['kessel_chat', 'cli_settings', '', 'constructor', '__proto__', null, undefined])('ignores %s', (v) => {
    expect(openFirstRunTarget(v as string | null | undefined)).toBe(false)
    expect(h.openSettings).not.toHaveBeenCalled()
    expect(h.startAddWorkspace).not.toHaveBeenCalled()
  })
})
