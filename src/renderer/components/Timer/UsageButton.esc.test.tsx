// @vitest-environment jsdom
//
// Zen's inline Usage menu claims the Esc it closes on, like the anchored
// menu does outside Zen: only the menu closes, not what it sits on.

import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { act } from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { resetSubscriptionUsageForTests } from '@/stores/subscription-usage'

vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => ({ harnesses: [] })),
  daemonCliPost: vi.fn(async () => ({ harnesses: [] })),
}))
vi.mock('@/lib/open-settings-page', () => ({ openSettingsPage: async () => {} }))

import UsageButton from './UsageButton'

function pressEsc(target: Element): { event: KeyboardEvent; reachedPage: boolean } {
  let reachedPage = false
  const page = (): void => {
    reachedPage = true
  }
  window.addEventListener('keydown', page)
  const event = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true })
  act(() => {
    target.dispatchEvent(event)
  })
  window.removeEventListener('keydown', page)
  return { event, reachedPage }
}

function renderInZen(): HTMLElement {
  render(
    <div data-zen-root="">
      <div data-zen-usage="">
        <UsageButton />
      </div>
    </div>,
  )
  return screen.getByTestId('subscription-usage')
}

beforeEach(() => {
  resetSubscriptionUsageForTests()
})
afterEach(cleanup)

describe('the Usage menu in Zen and Esc', () => {
  it('guard: open, Esc closes it and is claimed (defaultPrevented, not on to the page)', async () => {
    const chip = renderInZen()
    fireEvent.click(chip)
    const menu = await screen.findByTestId('subscription-usage-menu')
    expect(menu.closest('[data-zen-usage]')).not.toBeNull()
    const { event, reachedPage } = pressEsc(chip)
    expect(screen.queryByTestId('subscription-usage-menu')).toBeNull()
    expect(event.defaultPrevented).toBe(true)
    expect(reachedPage).toBe(false)
  })

  it('guard: closed, Esc passes through untouched', () => {
    const chip = renderInZen()
    const { event, reachedPage } = pressEsc(chip)
    expect(event.defaultPrevented).toBe(false)
    expect(reachedPage).toBe(true)
  })
})
