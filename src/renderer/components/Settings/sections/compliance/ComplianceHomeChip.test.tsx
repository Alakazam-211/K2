// @vitest-environment jsdom
// The Settings home chip: only with at least one gap in the viewer's card,
// never for unknowns alone, never while collection is off; opens the card
// filtered to gaps.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { ComplianceHomeChip } from './ComplianceHomeChip'
import { fixtureComplianceClient, loadComplianceFixture, type ComplianceFixtureName } from './compliance-fixtures'
import { useComplianceLocation, useComplianceSource } from './compliance-location'
import { useConnectHostStore } from '@/stores/connect-host'
import { useSettingsStore } from '@/stores/settings'
import { primaryScope } from '@/kessel/server-scope'

async function settle(name: ComplianceFixtureName): Promise<void> {
  useComplianceSource.setState({ fixture: name })
  render(<ComplianceHomeChip scope={primaryScope()} />)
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
    // Hover and press: the tag is the button's only child, and the button
    // carries the hook the tag-button rule matches.
    expect(chip.hasAttribute('data-k2-tag-button')).toBe(true)
    expect(tag.parentElement).toBe(chip)
    expect(chip.children.length).toBe(1)
    expect(tag.textContent).toBe('SOC 2 readiness: 7 gaps')
    expect(tag.firstElementChild!.getAttribute('data-compliance-glyph')).toBe('gap')
    fireEvent.click(chip)
    expect(useComplianceLocation.getState().href).toBe('compliance?filter=gap')
    expect(useSettingsStore.getState().activeSection).toBe('compliance')
  })

  it('hover and press take effect: an unlayered rule over the tone rules puts the row band on the tag and firms its edge', async () => {
    const css = readFileSync(join(__dirname, '..', '..', '..', '..', 'globals.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, ' ')
    // The tone rules are unlayered, so a Tailwind utility (layer tw) on the
    // tag can never change its fill: the hover lives beside them instead.
    const rule = /(\[data-k2-tag-button\]:is\(:hover, :active\) > \.k2-tag[^{]*)\{([^}]*)\}/.exec(css)
    expect(rule).not.toBeNull()
    const [, selector, body] = rule!
    expect(body).toMatch(/background-image:\s*linear-gradient\(var\(--color-row-hover\), var\(--color-row-hover\)\)/)
    expect(body).toMatch(/--k2-tag-edge:\s*color-mix\(in srgb, var\(--k2-tag-ink\) 60%, transparent\)/)
    // Not inside any block (an @layer): no brace is open before the rule.
    const before = css.slice(0, rule!.index)
    expect((before.match(/\{/g)?.length ?? 0) - (before.match(/\}/g)?.length ?? 0)).toBe(0)
    // It comes after the tone rules, so it wins their edge on ties too.
    expect(rule!.index).toBeGreaterThan(css.indexOf('.k2-tag[data-tone="warn"]'))

    await settle('expected-current-build')
    const chip = await screen.findByTestId('compliance-home-chip')
    const tag = chip.querySelector<HTMLElement>('.k2-tag')!
    // The selector, without the pointer state jsdom can't hold, matches this tag.
    expect(tag.matches(selector.replace(':is(:hover, :active)', '').trim())).toBe(true)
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
    render(<ComplianceHomeChip scope={primaryScope()} client={fixtureComplianceClient(fx)} />)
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
    render(<ComplianceHomeChip scope={primaryScope()} client={client} />)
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
