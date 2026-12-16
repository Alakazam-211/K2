// @vitest-environment jsdom
// Settings → General, rebuilt as card groups like Workspaces / Agents: the
// update states, the reset confirm, the server row, and the Connected
// server card for a server too old to restart or update from here.

import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'

const tauri = vi.hoisted(() => ({
  calls: [] as string[],
  cli: { installed: true, installedVersion: '0.46.11', bundledVersion: '0.46.11', updateAvailable: false } as Record<string, unknown>,
  daemon: { state: 'running', version: '0.46.11', uptime_secs: 3600, pid: 42, port: 7777 } as Record<string, unknown>,
  /** cmd → [what it returns, the cli status after it]. */
  cliActions: {} as Record<string, [unknown, Record<string, unknown>]>,
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    tauri.calls.push(cmd)
    if (cmd === 'get_current_version') return '0.46.11'
    if (cmd === 'cli_install_status') return tauri.cli
    if (cmd in tauri.cliActions) {
      const [result, after] = tauri.cliActions[cmd]
      tauri.cli = after
      return result
    }
    if (cmd === 'daemon_status') return tauri.daemon
    if (cmd === 'daemon_restart') return null
    if (cmd === 'probe_install_update') return { kind: 'dmg', version: null, has_update: false, download_url: null, can_install: false }
    // Rust's answer when no update is published (K5 before its rollout:
    // its feed and the GitHub fallback both 404) is the same `null` as
    // nothing newer (src-tauri/src/commands/updater.rs FallbackFeed).
    if (cmd === 'app_update_check') return null
    return null
  }),
}))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('@/lib/daemon-cli', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/daemon-cli')>()
  return {
    ...actual,
    daemonCliGet: vi.fn(async () => ({ owner: true, role: 'owner' })),
    daemonCliPost: vi.fn(async () => ({})),
  }
})
vi.mock('@/lib/daemon-settings', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/daemon-settings')>()
  return { ...actual, settingsGet: vi.fn(async () => ({})), settingsUpdate: vi.fn(async () => ({})) }
})
vi.mock('@/lib/git-tools', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/git-tools')>()
  return { ...actual, fetchGitTools: vi.fn(async () => Promise.reject(new Error('older server'))) }
})
vi.mock('./useNotifyPrefs', () => ({ threadPushAvailable: () => false }))

import { cliInstalledLine, GeneralSection } from './GeneralSection'
import { K5_CLI_IS_DEFAULT } from './K5CliBetaRow'
import { PRODUCT_NAME } from '@/lib/brand'
import { useSettingsStore } from '@/stores/settings'
import { useUpdateStore } from '@/stores/update'
import { UPDATE_LABELS } from './update-host'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { useToastStore } from '@/stores/toast'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

/** The store's real check (one test below swaps in a stub). */
const realCheckForUpdate = useUpdateStore.getState().checkForUpdate

const confirm = vi.fn(async () => true)
const reset = vi.fn(async () => {})

beforeEach(() => {
  tauri.calls = []
  tauri.cli = { installed: true, installedVersion: '0.46.11', bundledVersion: '0.46.11', updateAvailable: false }
  tauri.cliActions = {}
  tauri.daemon = { state: 'running', version: '0.46.11', uptime_secs: 3600, pid: 42, port: 7777 }
  confirm.mockReset().mockResolvedValue(true)
  reset.mockReset().mockResolvedValue(undefined)
  useConfirmDialogStore.setState({ confirm })
  useSettingsStore.setState({ resetAllSettings: reset, generalSubTab: null, pendingUpdateCheck: false })
  useUpdateStore.setState({ status: 'idle', version: null, error: null, progress: 0, archDownloadUrl: null, linuxCanInstall: false, linuxManualCommand: null })
  useToastStore.setState({ toasts: [] })
  useConnectHostStore.setState({ activeHost: 'local' })
})

afterEach(() => cleanup())

/** Reset all and the settings file are in Advanced (0.47.6). */
function openAdvanced(): void {
  act(() => void fireEvent.click(screen.getByRole('tab', { name: 'Advanced' })))
}

function row(id: string): HTMLElement {
  const el = document.querySelector<HTMLElement>(`[data-settings-id="${id}"]`)
  if (!el) throw new Error(`no row ${id}`)
  return el
}

// The command card (version, install, PATH extras) is brand k2's; brand k5
// shows only an "Add to PATH" row when the command is missing (CliPathRow).
const cardIt = K5_CLI_IS_DEFAULT ? it.skip : it

describe('Settings → General', () => {
  it('is card groups under one title and tab strip, with no bare section heading', async () => {
    render(<GeneralSection />)
    expect(screen.getByRole('heading', { name: 'General' })).toBeTruthy()
    expect(screen.getAllByRole('tab').map((t) => t.textContent)).toEqual(['Server', 'Advanced'])
    const groups = screen.getAllByRole('heading', { level: 3 }).map((h) => h.textContent)
    // "You" always has Your timezone, so it is never a bare heading even
    // when Your account is hidden (a Member, or no owner-linked accounts).
    // Saved settings is in Advanced since 0.47.6; Troubleshooting is last.
    expect(groups).toEqual([PRODUCT_NAME, 'Text', 'This computer', 'You', 'Send feedback', 'Troubleshooting'])
    expect(within(row('general.owner-timezone')).getByLabelText('Your timezone')).toBeTruthy()
    await waitFor(() => expect(row('general.app-version').textContent).toContain('Version 0.46.11.'))
    if (K5_CLI_IS_DEFAULT) {
      // Brand k5: no command card, no version; the command is on PATH here.
      expect(document.querySelector('[data-settings-id="general.cli-version"]')).toBeNull()
      expect(document.querySelector('[data-settings-id="general.cli-path"]')).toBeNull()
    } else {
      expect(row('general.cli-version').textContent).toContain('Version 0.46.11 installed.')
    }
  })

  cardIt('an update on offer is the one accent button; the k2 command Install steps back', async () => {
    tauri.cli = { installed: false, installedVersion: null, bundledVersion: '0.46.11', updateAvailable: false }
    useUpdateStore.setState({ status: 'available', version: '0.47.0' })
    render(<GeneralSection />)
    const upgrade = within(row('general.app-version')).getByRole('button', { name: UPDATE_LABELS.app })
    expect(upgrade.className).toContain('accent-fill')
    const install = await within(row('general.cli-version')).findByRole('button', { name: 'Install' })
    expect(install.className).not.toContain('accent-fill')
    expect(within(row('general.app-version')).queryByRole('button', { name: 'Check for updates' })).toBeNull()
  })

  // A normal update says Update; Upgrade is only for moving
  // to K5 (its own offer, lib/k5-bridge/words.ts). Spelled out here, not
  // read from UPDATE_LABELS, so putting Upgrade back fails.
  it('a normal update says Update and Update server, never Upgrade', () => {
    expect(UPDATE_LABELS).toEqual({ app: 'Update', server: 'Update server' })
    for (const word of Object.values(UPDATE_LABELS)) expect(word).not.toMatch(/upgrade/i)
  })

  it('someone on an older version is offered Update, not Upgrade or Download; a Linux one-step install keeps Install and restart', () => {
    useUpdateStore.setState({ status: 'available', version: '0.46.21', archDownloadUrl: null, linuxCanInstall: false })
    const { unmount } = render(<GeneralSection />)
    const appRow = within(row('general.app-version'))
    expect(appRow.getByRole('button', { name: 'Update' }).textContent).toBe('Update')
    expect(appRow.queryByRole('button', { name: /upgrade/i })).toBeNull()
    expect(row('general.app-version').textContent).not.toMatch(/upgrade/i)
    expect(appRow.queryByRole('button', { name: 'Download' })).toBeNull()
    unmount()

    // Linux package that K2 can't install itself: the button opens GitHub; the hint names the same button.
    useUpdateStore.setState({ archDownloadUrl: 'https://example.invalid/k2.deb', linuxCanInstall: false })
    const second = render(<GeneralSection />)
    expect(within(row('general.app-version')).getByRole('button', { name: UPDATE_LABELS.app })).toBeTruthy()
    expect(row('general.app-version').textContent).toContain(`${UPDATE_LABELS.app} opens the new version on GitHub.`)
    second.unmount()

    // Linux package K2 installs and restarts in one step.
    useUpdateStore.setState({ linuxCanInstall: true })
    render(<GeneralSection />)
    expect(within(row('general.app-version')).getByRole('button', { name: 'Install and restart' })).toBeTruthy()
    expect(within(row('general.app-version')).queryByRole('button', { name: UPDATE_LABELS.app })).toBeNull()
  })

  // 0.46.11: k2 in a new Terminal window with no admin (k2_client::cli_install).
  const home = '/Users/pat'
  const pathStatus = (over: Record<string, unknown>) => ({
    userBin: `${home}/.local/bin`,
    shell: '/bin/zsh',
    startupFile: `${home}/.zprofile`,
    blockPresent: false,
    onLoginPath: false,
    newTerminalsRun: null,
    newTerminalsFindIt: false,
    optedOut: false,
    ...over,
  })
  const installedMac = (over: Record<string, unknown> = {}) => ({
    installed: true,
    installedVersion: '0.46.11',
    bundledVersion: '0.46.11',
    updateAvailable: false,
    symlinkPath: `${home}/.local/bin/k2`,
    systemLinkPath: '/usr/local/bin/k2',
    systemLink: { state: 'missing' },
    path: pathStatus({ blockPresent: true, newTerminalsRun: `${home}/.local/bin/k2`, newTerminalsFindIt: true }),
    ...over,
  })

  cardIt('Install puts k2 in ~/.local/bin with no admin and says new Terminal windows will find it', async () => {
    tauri.cli = { installed: false, installedVersion: null, bundledVersion: '0.46.11', updateAvailable: false, systemLink: { state: 'missing' }, path: pathStatus({}) }
    tauri.cliActions = { cli_install: [`${home}/.local/bin/k2`, installedMac()] }
    render(<GeneralSection />)
    const install = await within(row('general.cli-version')).findByRole('button', { name: 'Install' })
    await act(async () => {
      fireEvent.click(install)
    })
    expect(tauri.calls).toContain('cli_install')
    expect(tauri.calls).not.toContain('cli_install_system')
    await waitFor(() =>
      expect(row('general.cli-version').textContent).toContain(
        "It's at ~/.local/bin/k2. New Terminal windows will find it: K2 added a PATH line to ~/.zprofile. Windows that are already open won't.",
      ),
    )
    expect(useToastStore.getState().toasts.map((t) => t.message)).toContain(
      'Installed the k2 command (0.46.11) at ~/.local/bin/k2. Open a new Terminal window to use it.',
    )
  })

  cardIt('the admin install in /usr/local/bin is an optional extra, never the Install button', async () => {
    tauri.cli = installedMac()
    tauri.cliActions = { cli_install_system: ['/usr/local/bin/k2', installedMac({ systemLink: { state: 'current' } })] }
    render(<GeneralSection />)
    const extra = await within(row('general.cli-version')).findByRole('button', { name: 'Also install in /usr/local/bin' })
    expect(extra.className).not.toContain('accent-fill')
    expect(within(row('general.cli-version')).queryByRole('button', { name: 'Install' })).toBeNull()
    await act(async () => {
      fireEvent.click(extra)
    })
    expect(tauri.calls).toContain('cli_install_system')
    await waitFor(() =>
      expect(within(row('general.cli-version')).queryByRole('button', { name: 'Also install in /usr/local/bin' })).toBeNull(),
    )
  })

  // 0.47.5: after the switch, a root-owned /usr/local/bin/k2 left running
  // K2's command (no admin prompt) is shown, with what new windows run.
  cardIt("a system link still running another app's command is shown, with no button that changes it", async () => {
    const k2Cli = '/Applications/K2.app/Contents/Resources/_up_/cli/k2'
    tauri.cli = installedMac({ otherSystemLinks: [{ link: '/usr/local/bin/k2', runs: k2Cli }], systemLink: { state: 'current' } })
    render(<GeneralSection />)
    const line = await within(row('general.cli-version')).findByTestId('cli-other-system-links')
    expect(line.textContent).toBe(`/usr/local/bin/k2 still runs ${k2Cli}. New Terminal windows run ${home}/.local/bin/k2.`)
    expect(within(row('general.cli-version')).queryByRole('button', { name: 'Also install in /usr/local/bin' })).toBeNull()
  })

  cardIt("no line when no system link runs another app's command", async () => {
    tauri.cli = installedMac({ otherSystemLinks: [], systemLink: { state: 'current' } })
    render(<GeneralSection />)
    await waitFor(() => expect(row('general.cli-version').textContent).toContain("It's at ~/.local/bin/k2."))
    expect(within(row('general.cli-version')).queryByTestId('cli-other-system-links')).toBeNull()
  })

  cardIt('Remove the PATH line undoes only the block, then offers to add it back', async () => {
    tauri.cli = installedMac()
    tauri.cliActions = {
      cli_remove_path_block: [
        [`${home}/.zprofile`],
        installedMac({ path: pathStatus({ optedOut: true }) }),
      ],
    }
    render(<GeneralSection />)
    const remove = await within(row('general.cli-version')).findByRole('button', { name: 'Remove the PATH line' })
    await act(async () => {
      fireEvent.click(remove)
    })
    expect(tauri.calls).toContain('cli_remove_path_block')
    await waitFor(() => expect(row('general.cli-version').textContent).toContain("New Terminal windows won't find it: you removed K2's PATH line."))
    expect(useToastStore.getState().toasts.map((t) => t.message)).toContain(
      "Removed K2's PATH line from ~/.zprofile. Only the lines between its markers changed.",
    )
    expect(within(row('general.cli-version')).queryByRole('button', { name: 'Remove the PATH line' })).toBeNull()
    expect(within(row('general.cli-version')).getByRole('button', { name: 'Add the PATH line' })).toBeTruthy()
  })

  cardIt('a k2 that was already on PATH needs no PATH line', async () => {
    tauri.cli = installedMac({
      symlinkPath: '/usr/local/bin/k2',
      systemLink: { state: 'current' },
      path: pathStatus({ newTerminalsRun: '/usr/local/bin/k2', newTerminalsFindIt: true }),
    })
    render(<GeneralSection />)
    await waitFor(() => expect(row('general.cli-version').textContent).toContain("It's at /usr/local/bin/k2. New Terminal windows find it."))
    expect(within(row('general.cli-version')).queryByRole('button', { name: 'Remove the PATH line' })).toBeNull()
    expect(within(row('general.cli-version')).queryByRole('button', { name: 'Add the PATH line' })).toBeNull()
  })

  // K2's ruling (slice 10c(iii)): with "New k5 command (Beta)" on, k2 is a
  // link to the k5 program. The row shows the program and its version, and
  // the link reads current (the status judges it against what the links
  // run), so no "Also install" or update is offered.
  cardIt('a link to the k5 program shows as the program with its version, not stale', async () => {
    tauri.cli = installedMac({ installedRuns: 'binary', systemLink: { state: 'current' } })
    render(<GeneralSection />)
    await waitFor(() =>
      expect(row('general.cli-version').textContent).toContain(
        "Version 0.46.11 installed: the k5 program (New k5 command (Beta)). It's at ~/.local/bin/k2.",
      ),
    )
    expect(within(row('general.cli-version')).queryByRole('button', { name: 'Also install in /usr/local/bin' })).toBeNull()
    expect(within(row('general.cli-version')).queryByRole('button', { name: /Update to/ })).toBeNull()
  })

  cardIt('the installed line names the k5 program only when that is what runs', () => {
    expect(cliInstalledLine({ installedVersion: '0.46.15', installedRuns: 'binary' })).toBe(
      'Version 0.46.15 installed: the k5 program (New k5 command (Beta)).',
    )
    expect(cliInstalledLine({ installedVersion: '0.46.15', installedRuns: 'script' })).toBe('Version 0.46.15 installed.')
    expect(cliInstalledLine({ installedVersion: '0.46.15' })).toBe('Version 0.46.15 installed.')
    expect(cliInstalledLine({ installedVersion: null, installedRuns: 'binary' })).toBe(
      'Version unknown installed: the k5 program (New k5 command (Beta)).',
    )
  })

  it('a failed update names the failure and offers Try again and the release page', () => {
    useUpdateStore.setState({ status: 'error', error: 'signature did not verify' })
    render(<GeneralSection />)
    const alert = within(row('general.app-version')).getByRole('alert')
    expect(alert.textContent).toContain(`${PRODUCT_NAME} couldn't finish the update`)
    expect(alert.textContent).toContain('signature did not verify')
    expect(within(alert).getByRole('button', { name: 'Try again' })).toBeTruthy()
    expect(within(alert).getByRole('button', { name: 'Open release page' })).toBeTruthy()
  })

  it('a download shows its progress', () => {
    useUpdateStore.setState({ status: 'downloading', version: '0.47.0', progress: 40 })
    render(<GeneralSection />)
    const bar = within(row('general.app-version')).getByRole('progressbar')
    expect(bar.getAttribute('aria-valuenow')).toBe('40')
    expect(row('general.app-version').textContent).toContain(`Downloading ${PRODUCT_NAME} 0.47.0…`)
  })

  it('Reset is quiet at rest, asks first (destructive, owner only), then says so on the row and in a toast', async () => {
    render(<GeneralSection />)
    openAdvanced()
    const button = within(row('general.reset-all')).getByRole('button', { name: 'Reset…' })
    // Present but quiet: an outline with an error label, red only under the pointer.
    expect(button.className).toContain('text-[var(--color-status-error-text)]')
    expect(button.className).not.toMatch(/(^|\s)bg-\[var\(--color-danger/)
    await act(async () => {
      fireEvent.click(button)
    })
    expect(confirm).toHaveBeenCalledWith(expect.objectContaining({ title: 'Reset all settings?', destructive: true }))
    expect((confirm.mock.calls[0] as unknown as [{ message: string }])[0].message).toContain("Only this server's owner can reset it.")
    expect(reset).toHaveBeenCalledTimes(1)
    expect(within(row('general.reset-all')).getByRole('status').textContent).toBe('Settings reset to defaults.')
    expect(useToastStore.getState().toasts.map((t) => t.message)).toContain('Settings are back to their defaults.')
  })

  it('Check for updates that finds nothing says so on the K2 app row', async () => {
    useUpdateStore.setState({ checkForUpdate: async () => false } as never)
    render(<GeneralSection />)
    await act(async () => {
      fireEvent.click(within(row('general.app-version')).getByRole('button', { name: 'Check for updates' }))
    })
    await waitFor(() => expect(screen.getByTestId('app-version-label').textContent).toContain('Up to date. Checked just now.'))
  })

  // K5 0.47.4 showed "couldn't finish the update" when no update was
  // published yet. Rust answers that as no update (null), and the row
  // shows the up-to-date state with the version, never the red box.
  it('a check whose answer is no update shows up to date with the version, no error box', async () => {
    useUpdateStore.setState({ checkForUpdate: realCheckForUpdate })
    render(<GeneralSection />)
    await waitFor(() => expect(row('general.app-version').textContent).toContain('Version 0.46.11.'))
    await act(async () => {
      fireEvent.click(within(row('general.app-version')).getByRole('button', { name: 'Check for updates' }))
    })
    await waitFor(() => expect(screen.getByTestId('app-version-label').textContent).toContain('Up to date. Checked just now.'))
    expect(tauri.calls).toContain('app_update_check')
    expect(useUpdateStore.getState().status).toBe('idle')
    expect(useUpdateStore.getState().error).toBeNull()
    expect(within(row('general.app-version')).queryByRole('alert')).toBeNull()
    expect(row('general.app-version').textContent).not.toContain("couldn't finish the update")
    expect(useToastStore.getState().toasts.map((t) => t.message)).toContain(`${PRODUCT_NAME} is up to date`)
  })

  it('the tabs show keyboard focus in the theme\'s shape', () => {
    render(<GeneralSection />)
    for (const tab of screen.getAllByRole('tab')) {
      expect(tab.hasAttribute('data-k2-focus')).toBe(true)
      expect(tab.className).toContain('relative')
      expect(tab.className).not.toContain('focus-visible:outline-')
    }
  })

  it('a server switch says Saved when the write lands', async () => {
    render(<GeneralSection />)
    act(() => void fireEvent.click(screen.getByRole('tab', { name: 'Advanced' })))
    await act(async () => {
      fireEvent.click(screen.getByRole('switch', { name: 'Keep server running when the window is closed' }))
    })
    await waitFor(() => expect(row('general.keep-daemon-on-quit').querySelector('[data-save-note]')?.textContent).toBe('Saved'))
  })

  it('a refused font change puts the size back and says so, never Saved', async () => {
    const { settingsUpdate } = await import('@/lib/daemon-settings')
    vi.mocked(settingsUpdate).mockRejectedValueOnce(new Error('settings_update 403: forbidden'))
    useSettingsStore.setState((s) => ({ editor: { ...s.editor, fontSize: 13 } }))
    render(<GeneralSection />)
    const size = row('general.font-size')
    fireEvent.click(within(size).getByRole('button', { name: 'Font size' }))
    await act(async () => {
      fireEvent.click(within(screen.getByTestId('setting-dropdown-menu')).getByRole('button', { name: '16px' }))
    })
    // The real store setter posted the change, the server refused it.
    expect(settingsUpdate).toHaveBeenCalledWith({ editor: expect.objectContaining({ fontSize: 16 }) })
    expect(useSettingsStore.getState().editor.fontSize).toBe(13)
    expect(within(size).getByRole('button', { name: 'Font size' }).textContent).toContain('13px')
    await waitFor(() => expect(size.querySelector('[data-save-error]')?.textContent).toContain('Couldn’t save'))
    expect(size.querySelector('[data-save-note]')).toBeNull()
  })

  it('a server that isn\'t answering is said plainly, with no raw error in the sentence', async () => {
    tauri.daemon = { state: 'unreachable', reason: 'connection refused' }
    render(<GeneralSection />)
    act(() => void fireEvent.click(screen.getByRole('tab', { name: 'Advanced' })))
    await waitFor(() => expect(within(row('general.daemon')).getByRole('alert').textContent).toContain("isn't answering. Restart it"))
    expect(within(row('general.daemon')).getByRole('alert').textContent).not.toContain('connection refused')
  })

  it('Reset cancelled changes nothing; a refused reset says why on the row', async () => {
    confirm.mockResolvedValueOnce(false)
    render(<GeneralSection />)
    openAdvanced()
    const button = within(row('general.reset-all')).getByRole('button', { name: 'Reset…' })
    await act(async () => {
      fireEvent.click(button)
    })
    expect(reset).not.toHaveBeenCalled()
    reset.mockRejectedValueOnce(new Error('settings_reset 403: resetting settings requires the Owner role'))
    await act(async () => {
      fireEvent.click(button)
    })
    expect(within(row('general.reset-all')).getByRole('alert').textContent).toBe(
      "Only this server's owner can reset its settings. Nothing was changed.",
    )
  })

  it('Advanced tab: the server row shows its state and Restart asks first', async () => {
    render(<GeneralSection />)
    act(() => void fireEvent.click(screen.getByRole('tab', { name: 'Advanced' })))
    await waitFor(() => expect(row('general.daemon').textContent).toContain('Running · version 0.46.11 · up 1h 0m'))
    await act(async () => {
      fireEvent.click(within(row('general.daemon')).getByRole('button', { name: 'Restart' }))
    })
    expect(confirm).toHaveBeenCalledWith(expect.objectContaining({ title: `Restart the ${PRODUCT_NAME} server?` }))
    await waitFor(() => expect(tauri.calls).toContain('daemon_restart'), { timeout: 3000 })
    await waitFor(
      () => expect(useToastStore.getState().toasts.map((t) => t.message)).toContain(`The ${PRODUCT_NAME} server restarted.`),
      { timeout: 3000 },
    )
  })
})

describe('Settings → General, connected to another server', () => {
  const OLD: ConnectHost = {
    id: 'id-old',
    label: 'Lab Mac',
    hostname: 'lab.k2.dev',
    port: 443,
    secure: true,
    username: 'rosita',
    token: 'tok',
    remember: true,
    lastConnectedAt: null,
  }

  it('a server too old to restart or update says so in the Connected server card', () => {
    useConnectHostStore.setState({ activeHost: OLD, hosts: [OLD], serverVersion: '0.30.0', serverProtocol: 1 })
    render(<GeneralSection />)
    expect(screen.getByRole('heading', { name: 'Connected server' })).toBeTruthy()
    expect(screen.getByTestId('remote-host-unsupported').textContent).toContain(`Lab Mac runs a ${PRODUCT_NAME} too old to restart or update from here`)
    // The status is a tag, like other rows' states, not bare text.
    expect(within(screen.getByTestId('remote-host-unsupported')).getByText('Not available').className).toContain('k2-tag')
    // This computer's version is marked so it isn't taken for the server's.
    expect(within(row('general.app-version')).getByText('This computer')).toBeTruthy()
  })
})
