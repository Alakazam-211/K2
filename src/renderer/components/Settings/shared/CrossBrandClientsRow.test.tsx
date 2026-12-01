// @vitest-environment jsdom
// 0.46.20: Settings → K2 Connect → Policies → "Let other K5-family apps
// connect" (beside the server connections): off by default, reads and writes the daemon's `crossBrandClients`,
// and asks first both ways. Turning it on sends the confirm the daemon
// requires; nothing is written before the person confirms.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))

const settingsGet = vi.fn()
const settingsUpdate = vi.fn()
vi.mock('@/lib/daemon-settings', () => ({
  settingsGet: (...a: unknown[]) => settingsGet(...a),
  settingsUpdate: (...a: unknown[]) => settingsUpdate(...a),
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
})

afterEach(() => cleanup())

async function mount(on: boolean): Promise<HTMLElement> {
  settingsGet.mockResolvedValue({ [CROSS_BRAND_KEY]: on })
  render(<CrossBrandClientsRow />)
  await act(async () => {})
  return screen.getByRole('switch', { name: CROSS_BRAND_LABEL })
}

describe('Let other K5-family apps connect', () => {
  it('reads off, asks before turning on, and sends the confirm with the write', async () => {
    const toggle = await mount(false)
    expect(toggle.getAttribute('aria-checked')).toBe('false')
    await act(async () => {
      fireEvent.click(toggle)
    })
    expect(settingsUpdate).not.toHaveBeenCalled()
    expect(screen.getByText(CROSS_BRAND_CONFIRM_ON)).toBeTruthy()
    settingsUpdate.mockResolvedValue({ [CROSS_BRAND_KEY]: true })
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Turn on' }))
    })
    expect(settingsUpdate).toHaveBeenCalledWith({ [CROSS_BRAND_KEY]: true, [CROSS_BRAND_CONFIRM_KEY]: true })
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
