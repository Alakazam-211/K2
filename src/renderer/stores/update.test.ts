import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }))
const boardFileAsk = vi.hoisted(() => vi.fn(async () => true))
vi.mock('@/lib/board-file/board-file-tabs', () => ({ askBeforeBoardFileLoss: boardFileAsk }))

import { invoke } from '@tauri-apps/api/core'
import { checkForUpdate } from '@/hooks/useUpdateChecker'
import { setConnectedAirgap } from '@/lib/airgap'
import { useToastStore } from '@/stores/toast'
import { setUpdateInstallGuard, useUpdateStore } from '@/stores/update'

const ZST =
  'https://github.com/Alakazam-211/K2/releases/download/v9.9.9/k2-9.9.9-x86_64.pkg.tar.zst'
const MISSING_PLATFORM =
  'None of the fallback platforms \'["linux-x86_64"]\' were found in the response \'platforms\' object'

interface Probe {
  kind: string
  version: string | null
  has_update: boolean
  download_url: string | null
  can_install?: boolean
}

/** Stands in for the Rust `app_update_check` (SS4: the webview no longer
 *  calls the Tauri updater plugin's `check()`). */
const check = vi.fn()

function resetStores(): void {
  setConnectedAirgap(false)
  useUpdateStore.setState({
    status: 'idle',
    version: null,
    notes: null,
    progress: 0,
    error: null,
    archDownloadUrl: null,
    linuxCanInstall: false,
    linuxInstalling: false,
    linuxManualCommand: null,
  })
  useToastStore.setState({ toasts: [] })
  vi.mocked(invoke).mockReset()
  vi.mocked(check).mockReset()
}

function mockProbe(result: Probe | string): void {
  vi.mocked(invoke).mockImplementation(async (cmd: string) => {
    if (cmd === 'probe_install_update') {
      if (typeof result === 'string') throw result
      return result
    }
    if (cmd === 'app_update_check') return check()
    if (cmd === 'app_successor_check') return null
    if (cmd === 'plugin:opener|open_url') return null
    throw new Error(`unexpected invoke ${cmd}`)
  })
}

describe('checkForUpdate install kind', () => {
  beforeEach(() => {
    resetStores()
    vi.spyOn(console, 'error').mockImplementation(() => {})
  })

  it('arch newer skips check() and Download opens the zst', async () => {
    mockProbe({
      kind: 'arch',
      version: '9.9.9',
      has_update: true,
      download_url: ZST,
    })
    const hasUpdate = await useUpdateStore.getState().checkForUpdate()
    expect(hasUpdate).toBe(true)
    expect(check).not.toHaveBeenCalled()
    expect(invoke).toHaveBeenCalledWith('probe_install_update')
    const state = useUpdateStore.getState()
    expect(state.status).toBe('available')
    expect(state.version).toBe('9.9.9')
    expect(state.error).toBeNull()
    expect(state.archDownloadUrl).toBe(ZST)

    await useUpdateStore.getState().openAvailableDownload()
    expect(invoke).toHaveBeenCalledWith('plugin:opener|open_url', { url: ZST })
    expect(useUpdateStore.getState().status).toBe('available')

    await useUpdateStore.getState().startDownload()
    await useUpdateStore.getState().installAndRelaunch()
    expect(useUpdateStore.getState().status).toBe('available')
    const cmds = vi.mocked(invoke).mock.calls.map((call) => call[0])
    expect(cmds).not.toContain('relaunch_via_open')
    expect(cmds).not.toContain('stop_bundled_daemon_for_update')
    expect(check).not.toHaveBeenCalled()
  })

  it('arch equal version is idle with no error', async () => {
    mockProbe({
      kind: 'arch',
      version: '0.41.1',
      has_update: false,
      download_url: null,
    })
    const hasUpdate = await useUpdateStore.getState().checkForUpdate()
    expect(hasUpdate).toBe(false)
    expect(check).not.toHaveBeenCalled()
    expect(useUpdateStore.getState().status).toBe('idle')
    expect(useUpdateStore.getState().error).toBeNull()
    expect(useUpdateStore.getState().archDownloadUrl).toBeNull()
  })

  it('deb/rpm newer skips check() and Download opens the release page', async () => {
    const page = 'https://github.com/Alakazam-211/K2/releases/tag/v9.9.9'
    mockProbe({
      kind: 'linux-package',
      version: '9.9.9',
      has_update: true,
      download_url: page,
    })
    const hasUpdate = await useUpdateStore.getState().checkForUpdate()
    expect(hasUpdate).toBe(true)
    expect(check).not.toHaveBeenCalled()
    const state = useUpdateStore.getState()
    expect(state.status).toBe('available')
    expect(state.version).toBe('9.9.9')
    expect(state.error).toBeNull()
    expect(state.archDownloadUrl).toBe(page)

    await useUpdateStore.getState().openAvailableDownload()
    expect(invoke).toHaveBeenCalledWith('plugin:opener|open_url', { url: page })
    await useUpdateStore.getState().installAndRelaunch()
    const cmds = vi.mocked(invoke).mock.calls.map((call) => call[0])
    expect(cmds).not.toContain('relaunch_via_open')
  })

  it('deb/rpm current is idle with no red platform error', async () => {
    mockProbe({
      kind: 'linux-package',
      version: null,
      has_update: false,
      download_url: null,
    })
    await checkForUpdate(true)
    expect(check).not.toHaveBeenCalled()
    expect(useUpdateStore.getState().status).toBe('idle')
    expect(useUpdateStore.getState().error).toBeNull()
    expect(useToastStore.getState().toasts.map((t) => t.message)).toContain(
      'K2 is up to date',
    )
  })

  it.each(['macos', 'appimage', 'other'])(
    'kind %s still asks Rust app_update_check',
    async (kind) => {
      mockProbe({
        kind,
        version: null,
        has_update: false,
        download_url: null,
      })
      vi.mocked(check).mockResolvedValue(null)
      const hasUpdate = await useUpdateStore.getState().checkForUpdate()
      expect(hasUpdate).toBe(false)
      expect(check).toHaveBeenCalledTimes(1)
      expect(useUpdateStore.getState().status).toBe('idle')
      expect(useUpdateStore.getState().archDownloadUrl).toBeNull()
    },
  )

  it('arch fetch failure keeps the fetch text and does not call check()', async () => {
    const failure = 'error sending request for url (https://github.com/Alakazam-211/K2/releases/latest/download/latest.json)'
    mockProbe(failure)
    const hasUpdate = await useUpdateStore.getState().checkForUpdate()
    expect(hasUpdate).toBe(false)
    expect(check).not.toHaveBeenCalled()
    const state = useUpdateStore.getState()
    expect(state.status).toBe('error')
    expect(state.error).toBe(failure)
    expect(state.error).not.toBe(MISSING_PLATFORM)
    expect(state.error).not.toContain('fallback platforms')
    expect(invoke).not.toHaveBeenCalledWith('check_for_update')
  })

  it('air-gap returns before the Arch probe', async () => {
    setConnectedAirgap(true)
    vi.mocked(invoke).mockImplementation(async () => {
      throw new Error('probe should not run')
    })
    const hasUpdate = await useUpdateStore.getState().checkForUpdate()
    expect(hasUpdate).toBe(false)
    expect(invoke).not.toHaveBeenCalled()
    expect(check).not.toHaveBeenCalled()
    expect(useUpdateStore.getState().status).toBe('idle')
    expect(useUpdateStore.getState().error).toBeNull()
  })

  it('does not toast up to date when the Arch fetch already failed', async () => {
    mockProbe('connection timed out')
    await checkForUpdate(true)
    expect(useUpdateStore.getState().status).toBe('error')
    expect(useUpdateStore.getState().error).toBe('connection timed out')
    expect(useToastStore.getState().toasts.map((t) => t.message)).not.toContain(
      'K2 is up to date',
    )
    expect(invoke).not.toHaveBeenCalledWith('check_for_update')
    expect(check).not.toHaveBeenCalled()
  })

  it('can_install false keeps the open-the-download path', async () => {
    mockProbe({ kind: 'arch', version: '9.9.9', has_update: true, download_url: ZST, can_install: false })
    await useUpdateStore.getState().checkForUpdate()
    expect(useUpdateStore.getState().linuxCanInstall).toBe(false)
    await useUpdateStore.getState().openAvailableDownload()
    const cmds = vi.mocked(invoke).mock.calls.map((call) => call[0])
    expect(cmds).toContain('plugin:opener|open_url')
    expect(cmds).not.toContain('install_linux_package_update')
  })

  it('toasts up to date when Arch is current', async () => {
    mockProbe({
      kind: 'arch',
      version: null,
      has_update: false,
      download_url: null,
    })
    await checkForUpdate(true)
    expect(useUpdateStore.getState().status).toBe('idle')
    expect(useUpdateStore.getState().error).toBeNull()
    expect(useToastStore.getState().toasts.map((t) => t.message)).toContain(
      'K2 is up to date',
    )
  })
})

describe('Linux package in-app install (pkexec)', () => {
  const MANUAL =
    "sudo pacman -U --noconfirm '/tmp/k2-update-AbC123/k2-9.9.9-x86_64.pkg.tar.zst' && systemctl --user restart k2-daemon"

  beforeEach(() => {
    resetStores()
    vi.spyOn(console, 'error').mockImplementation(() => {})
  })

  function mockInstall(install: unknown | Error, relaunch: unknown | Error = null): void {
    vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => {
      if (cmd === 'probe_install_update') {
        return { kind: 'arch', version: '9.9.9', has_update: true, download_url: ZST, can_install: true }
      }
      if (cmd === 'install_linux_package_update') {
        expect(args).toEqual({ version: '9.9.9' })
        if (install instanceof Error) throw install.message
        return install
      }
      if (cmd === 'relaunch_after_linux_package_update') {
        if (relaunch instanceof Error) throw relaunch.message
        return relaunch
      }
      throw new Error(`unexpected invoke ${cmd}`)
    })
  }

  it('installed: relaunches through the Linux helper, never the Tauri updater', async () => {
    mockInstall({ status: 'installed', message: 'K2 v9.9.9 is installed.', manual_command: null, daemon: { outcome: 'restarted', message: null } })
    await useUpdateStore.getState().checkForUpdate()
    expect(useUpdateStore.getState().linuxCanInstall).toBe(true)
    await useUpdateStore.getState().openAvailableDownload()
    const cmds = vi.mocked(invoke).mock.calls.map((call) => call[0])
    expect(cmds).toEqual(['probe_install_update', 'install_linux_package_update', 'relaunch_after_linux_package_update'])
    expect(cmds).not.toContain('plugin:opener|open_url')
    expect(cmds).not.toContain('relaunch_via_open')
    expect(check).not.toHaveBeenCalled()
    expect(useUpdateStore.getState().status).toBe('ready')
  })

  it('manual (pkexec missing or cancelled): shows the message and the exact command', async () => {
    mockInstall({
      status: 'manual',
      message: '/usr/bin/pkexec was not found. The package is downloaded and verified. Run this in a terminal, then reopen K2:',
      manual_command: MANUAL,
      daemon: null,
    })
    await useUpdateStore.getState().checkForUpdate()
    await useUpdateStore.getState().openAvailableDownload()
    const state = useUpdateStore.getState()
    expect(state.status).toBe('error')
    expect(state.error).toContain('/usr/bin/pkexec was not found')
    expect(state.linuxManualCommand).toBe(MANUAL)
    expect(state.linuxInstalling).toBe(false)
    const cmds = vi.mocked(invoke).mock.calls.map((call) => call[0])
    expect(cmds).not.toContain('relaunch_after_linux_package_update')
  })

  it('refused (hash mismatch / no SUMS line): error, no relaunch', async () => {
    const refusal =
      'Refusing to install v9.9.9: SHA256SUMS-linux-x86_64.txt has no line for k2-9.9.9-x86_64.pkg.tar.zst'
    mockInstall(new Error(refusal))
    await useUpdateStore.getState().checkForUpdate()
    await useUpdateStore.getState().openAvailableDownload()
    const state = useUpdateStore.getState()
    expect(state.status).toBe('error')
    expect(state.error).toBe(refusal)
    expect(state.linuxManualCommand).toBeNull()
    const cmds = vi.mocked(invoke).mock.calls.map((call) => call[0])
    expect(cmds).not.toContain('relaunch_after_linux_package_update')
  })

  it('relaunch failure after install tells the user to reopen K2', async () => {
    mockInstall(
      { status: 'installed', message: 'K2 v9.9.9 is installed.', manual_command: null, daemon: null },
      new Error('/usr/bin/k2-gui is missing after the install'),
    )
    await useUpdateStore.getState().checkForUpdate()
    await useUpdateStore.getState().openAvailableDownload()
    const state = useUpdateStore.getState()
    expect(state.status).toBe('error')
    expect(state.error).toContain('K2 v9.9.9 is installed. Please reopen K2')
    expect(state.error).toContain('/usr/bin/k2-gui is missing after the install')
  })
})

describe('desktop app update through Rust (SS4: K2 update keys, not the plugin key)', () => {
  beforeEach(() => {
    resetStores()
    vi.spyOn(console, 'error').mockImplementation(() => {})
  })

  function mockApp(download: string | Error, install: unknown | Error = null): void {
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === 'probe_install_update') return { kind: 'macos', version: null, has_update: false, download_url: null }
      if (cmd === 'app_update_check') return { version: '9.9.9', notes: 'shiny' }
      if (cmd === 'app_update_download') {
        if (download instanceof Error) throw download.message
        return download
      }
      if (cmd === 'app_update_install') {
        if (install instanceof Error) throw install.message
        return install
      }
      if (cmd === 'stop_bundled_daemon_for_update' || cmd === 'relaunch_via_open') return null
      throw new Error(`unexpected invoke ${cmd}`)
    })
  }

  it('a board file’s unsaved edit: the update asks, and No installs nothing and says why', async () => {
    mockApp('ABCDEF0123456789')
    await useUpdateStore.getState().checkForUpdate()
    await useUpdateStore.getState().startDownload()
    boardFileAsk.mockResolvedValueOnce(false)
    await useUpdateStore.getState().installAndRelaunch()
    const cmds = vi.mocked(invoke).mock.calls.map((call) => call[0])
    expect(boardFileAsk).toHaveBeenCalledWith('update')
    expect(cmds).not.toContain('stop_bundled_daemon_for_update')
    expect(cmds).not.toContain('app_update_install')
    expect(cmds).not.toContain('relaunch_via_open')
    expect(useUpdateStore.getState().error).toMatch(/board file has edits/)
    await useUpdateStore.getState().installAndRelaunch()
    expect(vi.mocked(invoke).mock.calls.map((call) => call[0])).toContain('relaunch_via_open')
  })

  it('check, download (verified in Rust), then install and relaunch', async () => {
    mockApp('ABCDEF0123456789')
    expect(await useUpdateStore.getState().checkForUpdate()).toBe(true)
    expect(useUpdateStore.getState().version).toBe('9.9.9')
    expect(useUpdateStore.getState().notes).toBe('shiny')
    await useUpdateStore.getState().startDownload()
    expect(useUpdateStore.getState().status).toBe('ready')
    await useUpdateStore.getState().installAndRelaunch()
    const cmds = vi.mocked(invoke).mock.calls.map((call) => call[0])
    expect(cmds).toEqual([
      'probe_install_update',
      'app_update_check',
      'app_update_download',
      'stop_bundled_daemon_for_update',
      'app_update_install',
      'relaunch_via_open',
    ])
  })

  it('a refused signature (e.g. a release signed with the retired key only) is an error, never installed', async () => {
    mockApp(new Error('K2 refused this update: this update has no K2 signature (k2_signatures)'))
    await useUpdateStore.getState().checkForUpdate()
    await useUpdateStore.getState().startDownload()
    const state = useUpdateStore.getState()
    expect(state.status).toBe('error')
    expect(state.error).toContain('K2 refused this update')
    const cmds = vi.mocked(invoke).mock.calls.map((call) => call[0])
    expect(cmds).not.toContain('app_update_install')
  })

  it('an install refusal shows its own reason, not "Update installed"', async () => {
    mockApp('ABCDEF0123456789', new Error("the update isn't downloaded and verified yet"))
    await useUpdateStore.getState().checkForUpdate()
    await useUpdateStore.getState().installAndRelaunch()
    const state = useUpdateStore.getState()
    expect(state.status).toBe('error')
    expect(state.error).toBe("the update isn't downloaded and verified yet")
    const cmds = vi.mocked(invoke).mock.calls.map((call) => call[0])
    expect(cmds).not.toContain('relaunch_via_open')
  })
})

// A call in progress asks first (voice rooms, vs-live V36). `restoreOffer` puts an
// earlier check's offer on show, and the guard must hold for that one too.
describe('the install guard', () => {
  afterEach(() => setUpdateInstallGuard(null))

  it('a restored Linux offer asks before installing, and no means nothing runs', async () => {
    useUpdateStore.setState({ status: 'idle', version: null, linuxCanInstall: false, linuxInstalling: false, archDownloadUrl: null })
    expect(useUpdateStore.getState().restoreOffer({ version: '9.9.9', notes: null, downloadUrl: ZST, canInstall: true })).toBe(true)
    vi.mocked(invoke).mockClear()
    const guard = vi.fn(async () => false)
    setUpdateInstallGuard(guard)
    await useUpdateStore.getState().openAvailableDownload()
    expect(guard).toHaveBeenCalledTimes(1)
    expect(vi.mocked(invoke)).not.toHaveBeenCalled()
    expect(useUpdateStore.getState().linuxInstalling).toBe(false)
  })
})
