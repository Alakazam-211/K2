// @vitest-environment jsdom
// Settings → General in a partner brand (neither k2 nor k5: no face of the
// k5 switch). Advanced has no shell-script row and no Early features card;
// Versions holds only "Get beta updates" and hides without a beta channel;
// Saved settings stays last.

import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

const env = vi.hoisted(() => ({ answers: {} as Record<string, unknown> }))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === 'get_current_version') return '0.47.6'
    if (cmd === 'cli_install_status') return { installed: true, installedVersion: '0.47.6', bundledVersion: '0.47.6', updateAvailable: false }
    if (cmd === 'daemon_status') return { state: 'running', version: '0.47.6', uptime_secs: 3600, pid: 42, port: 7777 }
    return null
  }),
}))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('@/lib/daemon-cli', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/daemon-cli')>()
  return {
    ...actual,
    daemonCliGet: vi.fn(async (_scope: unknown, route: string) => (route in env.answers ? env.answers[route] : { owner: true, role: 'owner' })),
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
// A partner brand: no face of the k5 switch.
vi.mock('./K5CliBetaRow', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./K5CliBetaRow')>()
  return { ...actual, K5_CLI_FACE: null, K5_CLI_IS_DEFAULT: false }
})
vi.mock('./useNotifyPrefs', () => ({ threadPushAvailable: () => false }))

import { GeneralSection, GENERAL_MANIFEST } from './GeneralSection'
import { CogRoleContext } from '../settings-cog-part'
import { useSettingsStore } from '@/stores/settings'
import { useConnectHostStore } from '@/stores/connect-host'

const CHANNEL = { channel: 'stable', beta: false, set: false, default: false, available: true, appliesHere: true }

async function mountAdvanced(): Promise<void> {
  render(
    <CogRoleContext.Provider value={{ on: true, role: 'owner', settled: true }}>
      <GeneralSection />
    </CogRoleContext.Provider>,
  )
  for (let i = 0; i < 3; i++) await act(async () => void (await Promise.resolve()))
  act(() => void fireEvent.click(screen.getByRole('tab', { name: 'Advanced' })))
  for (let i = 0; i < 3; i++) await act(async () => void (await Promise.resolve()))
}
const headings = (): string[] => screen.getAllByRole('heading', { level: 3 }).map((h) => h.textContent ?? '')
const has = (id: string): boolean => document.querySelector(`[data-settings-id="${id}"]`) !== null

beforeEach(() => {
  // The owner's switch answers, as on any server with it.
  env.answers = { 'k5-cli': { on: true, runs: 'binary', note: null } }
  useSettingsStore.setState({ generalSubTab: null })
  useConnectHostStore.setState({ activeHost: 'local' })
})
afterEach(() => cleanup())

describe('Settings → General, a partner brand', () => {
  it('Advanced has no k5 switch of either face; Versions hides without a beta channel; Saved settings is last', async () => {
    env.answers['daemon/update/channel'] = { ...CHANNEL, available: false }
    await mountAdvanced()
    await waitFor(() => expect(screen.getByTestId('general-versions').hidden).toBe(true))
    const h = headings()
    expect(h).not.toContain('Versions')
    expect(h).not.toContain('Early features')
    expect(h[h.length - 1]).toBe('Saved settings')
    expect(has('general.shell-script')).toBe(false)
    expect(has('general.k5-cli-beta')).toBe(false)
    expect(GENERAL_MANIFEST.map((e) => e.id)).not.toContain('general.shell-script')
    expect(GENERAL_MANIFEST.map((e) => e.id)).not.toContain('general.k5-cli-beta')
  })

  it('Versions shows "Get beta updates" alone where there is a beta channel', async () => {
    env.answers['daemon/update/channel'] = CHANNEL
    await mountAdvanced()
    await waitFor(() => expect(screen.getByTestId('general-versions').hidden).toBe(false))
    expect(headings()).toContain('Versions')
    expect(screen.getByRole('switch', { name: 'Get beta updates' })).toBeTruthy()
  })
})
