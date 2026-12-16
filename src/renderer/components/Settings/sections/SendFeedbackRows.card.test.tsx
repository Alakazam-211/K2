// @vitest-environment jsdom
// Settings → General → Send feedback, as a card (0.47.6): with no rows for
// this login, or while its settings load, the heading, its line and the
// "Send feedback…" button stay and no empty card is drawn under them. An
// older daemon's switches show "Allow sending" once.

import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ answer: null as null | (() => Promise<unknown>) }))

vi.mock('@/lib/daemon-cli', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/daemon-cli')>()
  return {
    ...actual,
    daemonCliGet: vi.fn(async () => (h.answer ? h.answer() : {})),
    daemonCliPost: vi.fn(async () => ({})),
  }
})

import { act, cleanup, render, screen, within } from '@testing-library/react'
import { primaryScope } from '@/kessel/server-scope'
import { SendFeedbackRows } from './SendFeedbackRows'

const group = (): HTMLElement => screen.getByTestId('general-send-feedback-group')
const settle = async (): Promise<void> => {
  for (let i = 0; i < 3; i++) {
    await act(async () => {
      await Promise.resolve()
    })
  }
}

beforeEach(() => {
  vi.spyOn(primaryScope(), 'serverSupports').mockReturnValue(true)
  h.answer = null
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

describe('Send feedback card', () => {
  it('draws no empty card while its settings load', async () => {
    h.answer = () => new Promise(() => {})
    render(<SendFeedbackRows />)
    await settle()
    expect(within(group()).getByRole('button', { name: 'Send feedback…' })).toBeTruthy()
    expect(group().querySelector('[data-settings-card]')).toBeNull()
  })

  it('draws no empty card for a Member with no rows (no remembered choice, no agent reports)', async () => {
    h.answer = async () => ({ enabled: true, canEdit: false, canSend: true, rememberDiagnostics: null, service: { state: 'ok' } })
    render(<SendFeedbackRows />)
    await settle()
    expect(within(group()).getByRole('heading', { name: 'Send feedback' })).toBeTruthy()
    expect(within(group()).getByRole('button', { name: 'Send feedback…' })).toBeTruthy()
    expect(group().querySelector('[data-settings-card]')).toBeNull()
  })

  it('draws the card once there is a row', async () => {
    h.answer = async () => ({ enabled: true, canEdit: false, canSend: true, rememberDiagnostics: false, service: { state: 'ok' } })
    render(<SendFeedbackRows />)
    await settle()
    expect(group().querySelector('[data-settings-card]')).not.toBeNull()
    expect(screen.getByTestId('send-feedback-setting-remember')).toBeTruthy()
  })

  it('an older daemon (no agent reports) shows "Allow sending" once, then its two agent switches', async () => {
    h.answer = async () => ({ enabled: true, agents: false, agentDiagnostics: false, canEdit: true, canSend: true, rememberDiagnostics: false, service: { state: 'ok' } })
    render(<SendFeedbackRows />)
    await settle()
    expect(screen.getAllByTestId('send-feedback-setting-enabled')).toHaveLength(1)
    expect(screen.getByTestId('send-feedback-setting-agents')).toBeTruthy()
    expect(screen.getByTestId('send-feedback-setting-agent-diagnostics')).toBeTruthy()
  })
})
