// @vitest-environment jsdom
// The after-switch card for /usr/local/bin/k2 (12-09): asked once, the
// admin step on yes, the manual command shown once on a no or a failure.
// Tauri calls are mocked; an unexpected one throws.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

import { invoke } from '@tauri-apps/api/core'
import { SystemCliLinkOffer } from './SystemCliLinkOffer'
import type { CliLinkAnswer, CliLinkOffer } from './system-cli-link-api'

const OFFER: CliLinkOffer = {
  links: ['/usr/local/bin/k2'],
  from: '/Applications/K2.app/Contents/Resources/_up_/cli/k2',
  to: '/Applications/K5.app/Contents/Resources/_up_/cli/k2',
  manualCommand: "sudo ln -sfh '/Applications/K5.app/Contents/Resources/_up_/cli/k2' '/usr/local/bin/k2'",
}

let offer: CliLinkOffer | null
let reply: CliLinkAnswer

function calls(cmd: string): unknown[] {
  return vi.mocked(invoke).mock.calls.filter((c) => c[0] === cmd).map((c) => c[1])
}

beforeEach(() => {
  offer = OFFER
  reply = { outcome: 'repointed', manualCommand: null, detail: '' }
  vi.mocked(invoke).mockReset()
  vi.mocked(invoke).mockImplementation(async (cmd: string) => {
    if (cmd === 'k5_system_cli_link_offer') return offer
    if (cmd === 'k5_system_cli_link_answer') return reply
    throw new Error(`unexpected invoke ${cmd}`)
  })
})
afterEach(() => cleanup())

describe('SystemCliLinkOffer', () => {
  it('another brand never asks', async () => {
    const { container } = render(<SystemCliLinkOffer brandId="k2" />)
    await Promise.resolve()
    expect(container.innerHTML).toBe('')
    expect(screen.queryByTestId('cli-link-offer')).toBeNull()
    expect(vi.mocked(invoke)).not.toHaveBeenCalled()
  })

  it('no offer: no card', async () => {
    offer = null
    render(<SystemCliLinkOffer brandId="k5" />)
    await waitFor(() => expect(calls('k5_system_cli_link_offer')).toHaveLength(1))
    expect(screen.queryByTestId('cli-link-offer')).toBeNull()
  })

  it('yes: the admin step, then the card is gone', async () => {
    render(<SystemCliLinkOffer brandId="k5" />)
    const line = await screen.findByTestId('cli-link-line')
    expect(line.textContent).toContain('/usr/local/bin/k2 still runs K2’s command')
    fireEvent.click(screen.getByTestId('cli-link-repoint'))
    await waitFor(() => expect(screen.queryByTestId('cli-link-offer')).toBeNull())
    expect(calls('k5_system_cli_link_answer')).toEqual([{ repoint: true }])
    expect(screen.queryByTestId('cli-link-manual')).toBeNull()
  })

  it('no thanks: the manual command, once, then nothing', async () => {
    reply = { outcome: 'declined', manualCommand: OFFER.manualCommand, detail: '' }
    render(<SystemCliLinkOffer brandId="k5" />)
    fireEvent.click(await screen.findByText('No thanks'))
    const cmd = await screen.findByTestId('cli-link-command')
    expect(cmd.textContent).toBe(OFFER.manualCommand)
    expect(calls('k5_system_cli_link_answer')).toEqual([{ repoint: false }])
    fireEvent.click(screen.getByText('Done'))
    expect(screen.queryByTestId('cli-link-manual')).toBeNull()
    expect(screen.queryByTestId('cli-link-offer')).toBeNull()
  })

  it('a failed admin step says why and shows the manual command', async () => {
    reply = { outcome: 'failed', manualCommand: OFFER.manualCommand, detail: 'the admin step failed: no' }
    render(<SystemCliLinkOffer brandId="k5" />)
    fireEvent.click(await screen.findByTestId('cli-link-repoint'))
    expect((await screen.findByTestId('cli-link-failed')).textContent).toBe('the admin step failed: no')
    expect(screen.getByTestId('cli-link-command').textContent).toBe(OFFER.manualCommand)
  })

  it('an error from the call keeps the card and says it', async () => {
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === 'k5_system_cli_link_offer') return offer
      if (cmd === 'k5_system_cli_link_answer') throw new Error('record failed')
      throw new Error(`unexpected invoke ${cmd}`)
    })
    render(<SystemCliLinkOffer brandId="k5" />)
    fireEvent.click(await screen.findByTestId('cli-link-repoint'))
    expect((await screen.findByTestId('cli-link-error')).textContent).toBe('record failed')
    expect(screen.getByTestId('cli-link-offer')).toBeTruthy()
  })
})
