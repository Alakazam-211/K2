// @vitest-environment jsdom
// 0.46.20: Settings → K2 Connect → Policies → "Let other brands' apps sign
// in here" (beside the server connections): off by default, reads and
// writes the daemon's `crossBrandClients`, and asks first both ways.
// 0.47.0 (Rosson 12-05): turning it on is the one-line ask and Turn on, with
// no password and no confirm token; the role decides.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))

const settingsGet = vi.fn()
const settingsUpdate = vi.fn()
vi.mock('@/lib/daemon-settings', () => ({
  settingsGet: (...a: unknown[]) => settingsGet(...a),
  settingsUpdate: (...a: unknown[]) => settingsUpdate(...a),
}))

const startConfirm = vi.fn()
const finishConfirm = vi.fn()
vi.mock('@/components/Settings/sections/sew-api', async (orig) => ({
  ...(await orig<typeof import('@/components/Settings/sections/sew-api')>()),
  startSewConfirm: (...a: unknown[]) => startConfirm(...a),
  finishSewConfirm: (...a: unknown[]) => finishConfirm(...a),
}))

import {
  CROSS_BRAND_CONFIRM_KEY,
  CROSS_BRAND_CONFIRM_OFF,
  CROSS_BRAND_CONFIRM_ON,
  CROSS_BRAND_KEY,
  CROSS_BRAND_LABEL,
  CrossBrandClientsRow,
} from './CrossBrandClientsRow'

beforeEach(() => {
  settingsGet.mockReset()
  settingsUpdate.mockReset()
  startConfirm.mockReset()
  finishConfirm.mockReset()
  // This computer's own check (Touch ID), as on a Mac.
  startConfirm.mockResolvedValue({ methods: ['local-auth'], who: { server: null, login: null } })
  finishConfirm.mockResolvedValue({ token: 'k2vc_fresh' })
})

afterEach(() => cleanup())

async function mount(on: boolean): Promise<HTMLElement> {
  settingsGet.mockResolvedValue({ [CROSS_BRAND_KEY]: on })
  render(<CrossBrandClientsRow />)
  await act(async () => {})
  return screen.getByRole('switch', { name: CROSS_BRAND_LABEL })
}

describe("Let other brands' apps sign in here", () => {
  it('reads off, asks before turning on, then writes it with no confirm and no token (0.47.0)', async () => {
    const toggle = await mount(false)
    expect(toggle.getAttribute('aria-checked')).toBe('false')
    await act(async () => {
      fireEvent.click(toggle)
    })
    expect(settingsUpdate).not.toHaveBeenCalled()
    expect(screen.getByText(CROSS_BRAND_CONFIRM_ON)).toBeTruthy()
    expect(CROSS_BRAND_CONFIRM_ON).not.toMatch(/confirm it|password/i)
    settingsUpdate.mockResolvedValue({ [CROSS_BRAND_KEY]: true })
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Turn on' }))
    })
    expect(startConfirm).not.toHaveBeenCalled()
    expect(finishConfirm).not.toHaveBeenCalled()
    expect(settingsUpdate).toHaveBeenCalledTimes(1)
    expect(settingsUpdate).toHaveBeenCalledWith({ [CROSS_BRAND_KEY]: true })
    expect(settingsUpdate.mock.calls[0]?.[0]).not.toHaveProperty(CROSS_BRAND_CONFIRM_KEY)
    expect(screen.getByRole('switch', { name: CROSS_BRAND_LABEL }).getAttribute('aria-checked')).toBe('true')
  })

  it('Cancel writes nothing', async () => {
    const toggle = await mount(false)
    await act(async () => {
      fireEvent.click(toggle)
    })
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
    })
    expect(settingsUpdate).not.toHaveBeenCalled()
    expect(toggle.getAttribute('aria-checked')).toBe('false')
  })

  it('asks before turning off (it signs those apps out), and sends no confirm key', async () => {
    const toggle = await mount(true)
    expect(toggle.getAttribute('aria-checked')).toBe('true')
    await act(async () => {
      fireEvent.click(toggle)
    })
    expect(screen.getByText(CROSS_BRAND_CONFIRM_OFF)).toBeTruthy()
    settingsUpdate.mockResolvedValue({ [CROSS_BRAND_KEY]: false })
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Turn off' }))
    })
    expect(settingsUpdate).toHaveBeenCalledWith({ [CROSS_BRAND_KEY]: false })
    expect(startConfirm).not.toHaveBeenCalled()
    expect(toggle.getAttribute('aria-checked')).toBe('false')
  })

  it('a refused write (not the Owner) shows why and leaves it as it was', async () => {
    const toggle = await mount(false)
    await act(async () => {
      fireEvent.click(toggle)
    })
    settingsUpdate.mockRejectedValue(new Error('settings_update 403: requires the Owner role'))
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Turn on' }))
    })
    expect(screen.getByRole('alert').textContent).toContain('requires the Owner role')
    expect(toggle.getAttribute('aria-checked')).toBe('false')
  })
})
