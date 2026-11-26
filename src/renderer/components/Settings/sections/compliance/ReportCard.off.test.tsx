// @vitest-environment jsdom
// Compliance is off by default. The page still shows: an off
// Callout, Turn on for the Owner, and Run checks as an on-demand check whose
// results aren't saved.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { render, screen, fireEvent, cleanup, waitFor, within } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))

import { ReportCard } from './ReportCard'
import { fixtureComplianceClient, loadComplianceFixture, type ComplianceFixture, type ComplianceFixtureName } from './compliance-fixtures'
import type { ComplianceClient } from './compliance-api'
import { useComplianceLocation } from './compliance-location'
import { COMPLIANCE_OFF_COPY, COMPLIANCE_OFF_WHO, NOT_SAVED_NOTE } from './compliance-copy'
import { useConnectHostStore } from '@/stores/connect-host'

async function show(source: ComplianceFixtureName | ComplianceFixture, client?: ComplianceClient): Promise<void> {
  render(<ReportCard client={client ?? fixtureComplianceClient(source)} />)
  await screen.findByTestId('compliance-heading')
}

beforeEach(() => {
  cleanup()
  useComplianceLocation.setState({ href: 'compliance' })
  useConnectHostStore.setState({ activeHost: 'local' })
})

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

describe('off state', () => {
  it('shows the off Callout (info), and no never-run promise', async () => {
    await show('off')
    const off = screen.getByTestId('compliance-off')
    expect(off.textContent).toContain(COMPLIANCE_OFF_COPY)
    // The approved wording, pinned so it can't drift.
    expect(COMPLIANCE_OFF_COPY).toBe('Working toward SOC 2? Turn this on to collect evidence and see what’s missing.')
    expect(off.className).toContain('text-[var(--color-accent-hover)]')
    expect(screen.getByTestId('compliance-banner')).toBeTruthy()
    expect(screen.queryByTestId('compliance-never-run')).toBeNull()
  })

  it('no off Callout while collection is on', async () => {
    await show('expected-current-build')
    expect(screen.queryByTestId('compliance-off')).toBeNull()
  })

  it('the Owner sees Turn on; it turns collection on', async () => {
    const client = fixtureComplianceClient('off')
    const setEnabled = vi.spyOn(client, 'setEnabled')
    await show('off', client)
    expect(screen.queryByTestId('compliance-off-who')).toBeNull()
    fireEvent.click(screen.getByTestId('compliance-turn-on'))
    await waitFor(() => expect(setEnabled).toHaveBeenCalledWith(true))
    await waitFor(() => expect(screen.queryByTestId('compliance-off')).toBeNull())
    expect(screen.getByTestId('compliance-never-run')).toBeTruthy()
  })

  it('an Admin doesn’t see Turn on; it reads what the Owner role is for', async () => {
    const fx = await loadComplianceFixture('off')
    fx.card.viewer = { role: 'admin', scope: 'server' }
    await show(fx)
    expect(screen.queryByTestId('compliance-turn-on')).toBeNull()
    expect(screen.getByTestId('compliance-off-who').textContent).toBe(COMPLIANCE_OFF_WHO)
    // An Admin can still run an on-demand check, from the off note itself.
    expect(within(screen.getByTestId('compliance-off')).getByTestId('compliance-run')).toBeTruthy()
  })

  it('with nothing run yet, Run checks sits with the off note beside Turn on; no empty last-run row, no "as of"', async () => {
    await show('off')
    const off = screen.getByTestId('compliance-off')
    expect(within(off).getByTestId('compliance-run').textContent).toBe('Run checks')
    expect(within(off).getByTestId('compliance-turn-on')).toBeTruthy()
    expect(screen.getAllByTestId('compliance-run').length).toBe(1)
    expect(screen.queryByTestId('compliance-last-run')).toBeNull()
    expect(screen.getByTestId('compliance-heading').textContent).not.toContain('as of')
  })

  it('a Member sees neither Turn on nor Run checks', async () => {
    const fx = await loadComplianceFixture('off')
    fx.card.viewer = { role: 'member', scope: 'own' }
    await show(fx)
    expect(screen.queryByTestId('compliance-turn-on')).toBeNull()
    expect(screen.queryByTestId('compliance-run')).toBeNull()
    expect(screen.getByTestId('compliance-off-who').textContent).toBe(COMPLIANCE_OFF_WHO)
  })

  it('Run checks while off asks for an on-demand run (persist: false); the results are marked not saved', async () => {
    const client = fixtureComplianceClient('off')
    const run = vi.spyOn(client, 'run')
    await show('off', client)
    expect(screen.queryByTestId('compliance-not-saved')).toBeNull()
    expect(screen.queryByTestId('compliance-tree')).toBeNull()
    fireEvent.click(screen.getByTestId('compliance-run'))
    await waitFor(() => expect(run).toHaveBeenCalledWith({ persist: false }))
    const note = await screen.findByTestId('compliance-not-saved')
    expect(note.textContent).toBe(NOT_SAVED_NOTE)
    expect(screen.getByTestId('compliance-tree')).toBeTruthy()
    // Still off: the results were never saved.
    expect(screen.getByTestId('compliance-off')).toBeTruthy()
  })

  it('off-with-on-demand-result: marked not saved', async () => {
    await show('off-with-on-demand-result')
    expect(screen.getByTestId('compliance-not-saved').textContent).toBe(NOT_SAVED_NOTE)
  })

  it('saved results carry no not-saved note', async () => {
    await show('expected-current-build')
    expect(screen.queryByTestId('compliance-not-saved')).toBeNull()
  })
})
