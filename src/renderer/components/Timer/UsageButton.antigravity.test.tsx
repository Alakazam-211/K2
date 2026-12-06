// @vitest-environment jsdom

// Antigravity in the top bar (Rosson 2026-12-05): one chip per limit group
// (Gemini, Claude/GPT), from the daemon's `chipGroups`, beside Claude's and
// Codex's; nothing when the daemon serves no `agy` row (the limits setting
// off, or agy not installed).

import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { resetSubscriptionUsageForTests } from '@/stores/subscription-usage'
import { buttonChips, buttonLabel, harnessName, menuRows, parseSubscriptionDoc, type HarnessUsage } from '@/lib/subscription-usage'

const h = vi.hoisted(() => ({
  daemonCliGet: vi.fn(),
  daemonCliPost: vi.fn(),
}))

vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliGet: primaryOnly((...a: unknown[]) => h.daemonCliGet(...a)),
    daemonCliPost: primaryOnly((...a: unknown[]) => h.daemonCliPost(...a)),
  }
})

vi.mock('@/lib/open-settings-page', () => ({ openSettingsPage: async () => {} }))

vi.mock('@/stores/connect-host', () => ({
  useConnectHostStore: (sel: (s: { activeHost: 'local' }) => unknown) => sel({ activeHost: 'local' }),
  onActiveHostChange: () => () => {},
}))

import UsageButton from './UsageButton'

const NOW = new Date().toISOString()

const claude = {
  harness: 'claude',
  plan: 'Max 20x',
  windows: [{ label: 'Weekly', used: 0.31, usedPercent: 31, resetsAt: '2099-10-03T00:00:00Z', chip: true }],
  checkedAt: NOW,
  status: '',
  maxPercent: 31,
}

/** The row the daemon serves for agy (`subscription_usage::agy::served_json`). */
function agyRow(extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    harness: 'agy',
    plan: '',
    checkedAt: NOW,
    status: '',
    state: 'ok',
    windows: [
      { id: 'gemini-5h', label: 'Gemini · 5-hour', kind: 'session', used: 0.25, usedPercent: 25, resetsAt: '2099-01-01T05:00:00Z' },
      { id: 'gemini-weekly', label: 'Gemini · Weekly', kind: 'weekly', used: 0.6, usedPercent: 60, resetsAt: '2099-01-07T00:00:00Z' },
      { id: '3p-5h', label: 'Claude/GPT · 5-hour', kind: 'session', used: 0, usedPercent: 0, resetsAt: '' },
      { id: '3p-weekly', label: 'Claude/GPT · Weekly', kind: 'weekly', used: 0.9, usedPercent: 90, resetsAt: '2099-01-07T00:00:00Z' },
    ],
    maxPercent: 90,
    chipGroups: [
      { group: 'gemini', label: 'Gemini', percent: 60 },
      { group: '3p', label: 'Claude/GPT', percent: 90 },
    ],
    ...extra,
  }
}

function serve(harnesses: unknown[]): void {
  h.daemonCliGet.mockResolvedValue({ harnesses })
  h.daemonCliPost.mockResolvedValue({ harnesses })
}

beforeEach(() => {
  cleanup()
  h.daemonCliGet.mockReset()
  h.daemonCliPost.mockReset()
  resetSubscriptionUsageForTests()
})

describe('Antigravity limits in the top bar', () => {
  it('shows a Gemini line and a Claude/GPT line after Claude, in the same chip style', async () => {
    serve([claude, agyRow()])
    render(<UsageButton />)
    await waitFor(() => expect(screen.getByTestId('usage-chip-agy-gemini').textContent).toBe('AntigravityGemini60%'))
    expect(screen.getByTestId('usage-chip-agy-claude-gpt').textContent).toBe('AntigravityClaude/GPT90%')
    expect(screen.getByTestId('usage-chip-claude').textContent).toBe('Claude31%')
    const order = [...screen.getByTestId('subscription-usage').querySelectorAll('[data-testid^="usage-chip-"]')].map((e) =>
      e.getAttribute('data-testid'),
    )
    expect(order).toEqual(['usage-chip-claude', 'usage-chip-agy-gemini', 'usage-chip-agy-claude-gpt'])
    expect(screen.getByTestId('usage-chip-agy-gemini').getAttribute('aria-label')).toBe('Antigravity Gemini 60%')
    // Each chip carries the Antigravity mark, as Claude's carries its own.
    expect(screen.getByTestId('usage-chip-agy-gemini').querySelector('svg')).toBeTruthy()
    // The menu lists the four windows under "Antigravity".
    fireEvent.click(screen.getByTestId('subscription-usage'))
    await waitFor(() => expect(screen.getByText('Antigravity', { selector: 'header' })).toBeTruthy())
    for (const label of ['Gemini · 5-hour', 'Gemini · Weekly', 'Claude/GPT · 5-hour', 'Claude/GPT · Weekly']) {
      expect(screen.getAllByText(label, { exact: false }).length).toBeGreaterThan(0)
    }
  })

  it('shows one line when only one group exists', async () => {
    serve([agyRow({ chipGroups: [{ group: 'gemini', label: 'Gemini', percent: 12 }] })])
    render(<UsageButton />)
    await waitFor(() => expect(screen.getByTestId('usage-chip-agy-gemini').textContent).toBe('AntigravityGemini12%'))
    expect(screen.queryByTestId('usage-chip-agy-claude-gpt')).toBeNull()
  })

  it('shows nothing for Antigravity when the daemon serves no agy row (limits off, or agy not installed)', async () => {
    serve([claude])
    render(<UsageButton />)
    await waitFor(() => expect(screen.getByTestId('usage-chip-claude').textContent).toBe('Claude31%'))
    expect(screen.queryByTestId('usage-chip-agy-gemini')).toBeNull()
    expect(screen.queryByTestId('usage-chip-agy-claude-gpt')).toBeNull()
  })

  it('a signed-out agy or one too old for limits has no chip; the old one says why in the menu', async () => {
    serve([claude, agyRow({ status: 'Not signed in', state: 'not_signed_in', windows: [], chipGroups: [], maxPercent: null })])
    render(<UsageButton />)
    await waitFor(() => expect(screen.getByTestId('usage-chip-claude')).toBeTruthy())
    expect(screen.queryByTestId('usage-chip-agy-gemini')).toBeNull()
    cleanup()
    resetSubscriptionUsageForTests()
    serve([claude, agyRow({ status: 'Needs agy 1.5.22 or newer', state: 'no_window', windows: [], chipGroups: [], maxPercent: null })])
    render(<UsageButton />)
    await waitFor(() => expect(screen.getByTestId('usage-chip-claude')).toBeTruthy())
    expect(screen.queryByTestId('usage-chip-agy-gemini')).toBeNull()
    fireEvent.click(screen.getByTestId('subscription-usage'))
    await waitFor(() => expect(screen.getByText('Needs agy 1.5.22 or newer')).toBeTruthy())
  })
})

describe('the chip helpers', () => {
  it('parse chipGroups, order agy after the others, and name the groups', () => {
    const doc = parseSubscriptionDoc({ harnesses: [agyRow(), claude] })
    expect(buttonChips(doc)).toEqual([
      { harness: 'claude', used: 31 },
      { harness: 'agy', used: 60, label: 'Gemini' },
      { harness: 'agy', used: 90, label: 'Claude/GPT' },
    ])
    expect(buttonLabel(doc)).toBe('Claude 31% Antigravity Gemini 60% Antigravity Claude/GPT 90%')
    expect(harnessName('agy')).toBe('Antigravity')
    expect(menuRows(doc).map((r: HarnessUsage) => r.harness)).toEqual(['agy', 'claude'])
  })

  it('drops a malformed group and clamps the percent', () => {
    const doc = parseSubscriptionDoc({
      harnesses: [agyRow({ chipGroups: [{ group: 'gemini', label: 'Gemini', percent: 140 }, { group: '', label: 'x', percent: 1 }, 'junk'] })],
    })
    expect(buttonChips(doc)).toEqual([{ harness: 'agy', used: 100, label: 'Gemini' }])
  })
})
