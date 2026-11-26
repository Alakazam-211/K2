// @vitest-environment jsdom
// The Settings home chip: only with at least one gap in the viewer's card,
// never for unknowns alone, never while collection is off; opens the card
// filtered to gaps.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))

import { CHIP_HOVER, ComplianceHomeChip } from './ComplianceHomeChip'
import { fixtureComplianceClient, loadComplianceFixture, type ComplianceFixtureName } from './compliance-fixtures'
import { useComplianceLocation, useComplianceSource } from './compliance-location'
import { useConnectHostStore } from '@/stores/connect-host'
import { useSettingsStore } from '@/stores/settings'

async function settle(name: ComplianceFixtureName): Promise<void> {
  useComplianceSource.setState({ fixture: name })
  render(<ComplianceHomeChip />)
  // The fixture loads, then the card is read.
  await loadComplianceFixture(name)
  await new Promise((r) => setTimeout(r, 0))
}

beforeEach(() => {
  cleanup()
  useComplianceLocation.setState({ href: 'compliance' })
  useConnectHostStore.setState({ activeHost: 'local' })
  useSettingsStore.setState({ activeSection: 'general' })
})

afterEach(() => {
  cleanup()
  useComplianceSource.setState({ fixture: null })
})

describe('Settings home chip', () => {
  it('shows "SOC 2 readiness: 7 gaps" as a warn Tag with the gap glyph first, and opens the card filtered to gaps', async () => {
    await settle('expected-current-build')
    const chip = await screen.findByTestId('compliance-home-chip')
    expect(chip.tagName).toBe('BUTTON')
    const tag = chip.querySelector('.k2-tag')!
    expect(tag.getAttribute('data-tone')).toBe('warn')
    // A count in a sentence keeps its case; the chip takes the shared focus ring.
    expect(tag.getAttribute('data-case')).toBe('as-written')
    expect(chip.hasAttribute('data-k2-focus')).toBe(true)
    // Hover and press fill the tag with the shared row band, not a new value.
    expect(chip.classList.contains('group')).toBe(true)
    for (const c of CHIP_HOVER.split(' ')) expect(tag.classList.contains(c)).toBe(true)
    expect(CHIP_HOVER).toContain('group-hover:[--k2-tag-fill:var(--color-row-hover)]')
    expect(CHIP_HOVER).toContain('group-active:[--k2-tag-fill:var(--color-row-hover)]')
    expect(tag.textContent).toBe('SOC 2 readiness: 7 gaps')
    expect(tag.firstElementChild!.getAttribute('data-compliance-glyph')).toBe('gap')
    fireEvent.click(chip)
    expect(useComplianceLocation.getState().href).toBe('compliance?filter=gap')
    expect(useSettingsStore.getState().activeSection).toBe('compliance')
  })

  it('counts the Member’s own lines ("1 gap" reads singular)', async () => {
    const fx = await loadComplianceFixture('member')
    // One gap left in her lines.
    let kept = false
    for (const a of fx.card.areas)
      for (const c of a.checks)
        if (c.status === 'gap') {
          if (kept) c.status = 'unknown'
          kept = true
        }
    render(<ComplianceHomeChip client={fixtureComplianceClient(fx)} />)
    await waitFor(() => expect(screen.getByTestId('compliance-home-chip').textContent).toBe('SOC 2 readiness: 1 gap'))
  })

  it.each(['never-run', 'member-no-agents'] as const)('%s: no chip without a gap', async (name) => {
    await settle(name)
    await new Promise((r) => setTimeout(r, 10))
    expect(screen.queryByTestId('compliance-home-chip')).toBeNull()
  })

  it('stale: lines past their window read unknown; the gaps the run did find still count', async () => {
    await settle('stale')
    expect((await screen.findByTestId('compliance-home-chip')).textContent).toBe('SOC 2 readiness: 6 gaps')
  })

  it('no chip for unknowns alone', async () => {
    const fx = await loadComplianceFixture('expected-current-build')
    for (const a of fx.card.areas) for (const c of a.checks) if (c.status === 'gap') c.status = 'unknown'
    const client = fixtureComplianceClient(fx)
    const read = vi.spyOn(client, 'getCard')
    render(<ComplianceHomeChip client={client} />)
    await waitFor(() => expect(read).toHaveBeenCalled())
    await new Promise((r) => setTimeout(r, 10))
    expect(screen.queryByTestId('compliance-home-chip')).toBeNull()
  })

  it('no chip while collection is off, even with gaps in an on-demand result', async () => {
    await settle('off-with-on-demand-result')
    await new Promise((r) => setTimeout(r, 10))
    expect(screen.queryByTestId('compliance-home-chip')).toBeNull()
  })
})
