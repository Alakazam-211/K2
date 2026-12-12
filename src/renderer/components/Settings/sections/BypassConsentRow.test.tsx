// @vitest-environment jsdom
//
// Workspace settings → Agent: Claude's bypass-permissions question for this
// agent (plan 4b v6). Accepted: "Accepted on {date} by {who}" with Ask again.
// Not accepted: "Claude asks in its terminal" with Accept, which first shows
// the sheet's words and two equal answers (neither focused). The daemon owns
// the record; a person below the floor sees the line without buttons; an
// agent that doesn't run Claude, or an older daemon, shows no row.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn() }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: (...a: unknown[]) => h.get(...a),
  daemonCliPost: (...a: unknown[]) => h.post(...a),
}))

import { act } from 'react'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { BypassConsentRow } from './BypassConsentRow'
import { fakeScope } from '@/test-utils/fake-scope'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const scope = fakeScope('bypass-row')
const AT = Date.UTC(2026, 10, 25, 12) / 1000

function state(over: Record<string, unknown> = {}): Record<string, unknown> {
  return { workspace: 'ws-1', handle: 'kessel', tool: 'claude', agentTool: 'claude', applies: true, accepted: false, by: null, at: null, canDecide: true, ...over }
}

const BODY =
  'Kessel runs Claude in a mode where it can run commands and change or delete files without asking you first. ' +
  'Claude asks you to accept this once. You can accept it here instead of in the terminal. ' +
  'This applies to Kessel only, and you can turn it off in Workspace settings → Agent.'

beforeEach(() => {
  h.get.mockReset()
  h.post.mockReset()
})

afterEach(() => cleanup())

async function renderRow(): Promise<void> {
  render(<BypassConsentRow scope={scope} workspace="ws-1" agentName="Kessel" />)
  await act(async () => {})
}

describe('BypassConsentRow', () => {
  it('not accepted: Claude asks in its terminal; Accept shows the words first, then records it', async () => {
    h.get.mockResolvedValue(state())
    h.post.mockResolvedValue(state({ accepted: true, by: 'rosita', at: AT }))
    await renderRow()
    expect(h.get).toHaveBeenCalledWith(scope, 'agent-access/bypass-consent', { workspace: 'ws-1' })
    expect(screen.getByText('Claude asks before running in bypass-permissions mode')).toBeTruthy()
    expect(screen.getByTestId('bypass-consent-line').textContent).toBe('Claude asks in its terminal')
    fireEvent.click(screen.getByTestId('bypass-consent-accept'))
    expect(h.post).not.toHaveBeenCalled()
    expect(screen.getByText('Let Kessel work without asking first')).toBeTruthy()
    expect(screen.getByTestId('bypass-consent-body').textContent).toBe(BODY)
    const yes = screen.getByTestId('bypass-consent-confirm') as HTMLButtonElement
    const no = screen.getByTestId('bypass-consent-not-now') as HTMLButtonElement
    expect(yes.textContent).toBe('Accept for Kessel')
    expect(no.textContent).toBe('Not now')
    expect(yes.className).toBe(no.className)
    expect(document.activeElement).not.toBe(yes)
    expect(document.activeElement).not.toBe(no)
    await act(async () => {
      fireEvent.click(yes)
    })
    expect(h.post).toHaveBeenCalledWith(scope, 'agent-access/bypass-consent/accept', { workspace: 'ws-1' })
    const line = screen.getByTestId('bypass-consent-line').textContent ?? ''
    expect(line.startsWith('Accepted on ')).toBe(true)
    expect(line.endsWith(' by rosita')).toBe(true)
    expect(screen.queryByTestId('bypass-consent-ask')).toBeNull()
    expect(screen.getByTestId('bypass-consent-ask-again')).toBeTruthy()
  })

  it('Not now closes the words and records nothing', async () => {
    h.get.mockResolvedValue(state())
    await renderRow()
    fireEvent.click(screen.getByTestId('bypass-consent-accept'))
    fireEvent.click(screen.getByTestId('bypass-consent-not-now'))
    expect(screen.queryByTestId('bypass-consent-ask')).toBeNull()
    expect(h.post).not.toHaveBeenCalled()
  })

  it('accepted: says when and who; Ask again removes it', async () => {
    h.get.mockResolvedValue(state({ accepted: true, by: 'rosita', at: AT }))
    h.post.mockResolvedValue(state())
    await renderRow()
    const line = screen.getByTestId('bypass-consent-line').textContent ?? ''
    expect(line).toBe(`Accepted on ${new Date(AT * 1000).toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' })} by rosita`)
    await act(async () => {
      fireEvent.click(screen.getByTestId('bypass-consent-ask-again'))
    })
    expect(h.post).toHaveBeenCalledWith(scope, 'agent-access/bypass-consent/ask-again', { workspace: 'ws-1' })
    await waitFor(() => expect(screen.getByTestId('bypass-consent-line').textContent).toBe('Claude asks in its terminal'))
  })

  it('below the floor: the line, no buttons', async () => {
    h.get.mockResolvedValue(state({ accepted: true, by: 'rosita', at: AT, canDecide: false }))
    await renderRow()
    expect(screen.getByTestId('bypass-consent-line')).toBeTruthy()
    expect(screen.queryByTestId('bypass-consent-ask-again')).toBeNull()
    expect(screen.queryByTestId('bypass-consent-accept')).toBeNull()
  })

  it('another tool with no accept, or an older daemon: no row', async () => {
    h.get.mockResolvedValue(state({ agentTool: 'codex', applies: false }))
    await renderRow()
    expect(screen.queryByTestId('bypass-consent-line')).toBeNull()
    cleanup()
    h.get.mockRejectedValue(new Error('404'))
    await renderRow()
    expect(screen.queryByTestId('bypass-consent-line')).toBeNull()
  })

  it('a refusal is shown in the daemon’s words', async () => {
    h.get.mockResolvedValue(state())
    h.post.mockRejectedValue(new Error('accepting or removing this needs the owner or an Admin login; you are signed in as member'))
    await renderRow()
    fireEvent.click(screen.getByTestId('bypass-consent-accept'))
    await act(async () => {
      fireEvent.click(screen.getByTestId('bypass-consent-confirm'))
    })
    expect(screen.getByRole('alert').textContent).toContain('needs the owner or an Admin login')
  })
})
