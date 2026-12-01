// @vitest-environment jsdom

// Settings → Compute: share a node by offering it
// (prd-compute-share-by-assign-v1 §5.4, §12 UI). The share dialog sends
// the presets as limits and greys out with the daemon's reasons; the
// Servers list shows offers with Withdraw; Shared with you shows the
// daemon's card words as they are and sends Accept / Decline / Leave; the
// header says "N servers" or "N of cap"; "This computer" decides from the
// daemon's localState. compute-api is mocked where it talks to a daemon.

import { describe, it, expect, afterEach, vi } from 'vitest'
import { render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react'

vi.mock('./compute-api', async (importOriginal) => {
  const orig = await importOriginal<typeof import('./compute-api')>()
  return {
    ...orig,
    shareNode: vi.fn(),
    withdrawShare: vi.fn(),
    fetchShared: vi.fn(),
    fetchShareSettings: vi.fn(),
    setShareSettings: vi.fn(),
    turnOnShareSwitch: vi.fn(),
    acceptShared: vi.fn(),
    declineShared: vi.fn(),
    leaveShared: vi.fn(),
  }
})

import * as api from './compute-api'
import { OffersList, ShareDialog, SharedWithYou, offerWords, shareLimits } from './ComputeShareParts'

const m = vi.mocked(api)

afterEach(() => {
  cleanup()
  vi.clearAllMocks()
})

describe('the share dialog', () => {
  it('sends the preset as limits, the network and the length', async () => {
    m.shareNode.mockResolvedValue({ held: true, offer: { id: 'o1', state: 'waiting_approval' }, request: {} as never, card: { title: 'Share mini-2 with p.k2.dev?', body: '' } })
    const done = vi.fn()
    render(<ShareDialog node="mini-2" blocked={null} onDone={done} />)
    fireEvent.change(screen.getByLabelText('Server to share with'), { target: { value: 'https://partner.example/' } })
    fireEvent.click(screen.getByLabelText('Medium'))
    fireEvent.click(screen.getByLabelText('30d'))
    fireEvent.click(screen.getByRole('button', { name: 'Share' }))
    await waitFor(() => expect(done).toHaveBeenCalled())
    expect(m.shareNode).toHaveBeenCalledWith({
      node: 'mini-2',
      with: 'partner.example',
      own: false,
      forSecs: 30 * 86400,
      set: { max_running: 2, max_cpus: 8, max_mem_gb: 16, disk_gb: 80, network: 'no-lan' },
    })
  })

  it('greys out with the reason, and warns about full network', () => {
    render(<ShareDialog node="mini-2" blocked="This machine already serves 8 servers." onDone={vi.fn()} />)
    expect(screen.getByTestId('compute-share-blocked').textContent).toContain('already serves 8 servers')
    expect((screen.getByRole('button', { name: 'Share' }) as HTMLButtonElement).disabled).toBe(true)
    fireEvent.click(screen.getByLabelText('Full network'))
    expect(screen.getByText(/reaches every device/)).toBeTruthy()
  })

  it('maps the custom fields and no end date', () => {
    expect(shareLimits('custom', { jobs: '3', cpus: '6', mem: '12', disk: '50' }, 'none')).toEqual({ max_running: 3, max_cpus: 6, max_mem_gb: 12, disk_gb: 50, network: 'none' })
    expect(shareLimits('small', { jobs: '', cpus: '', mem: '', disk: '' }, 'no-lan')).toEqual({ max_running: 1, max_cpus: 4, max_mem_gb: 8, disk_gb: 40, network: 'no-lan' })
  })
})

describe('greyed-out reasons and the header', () => {
  const node = (features: string[]) => ({ os: 'linux', offer: { features } }) as never
  it('names why sharing is off', () => {
    expect(api.shareBlocked(node(['servers-assign']), 'off', false)).toContain('remote admin')
    expect(api.shareBlocked(node(['admin']), 'policy', false)).toContain('node first')
    expect(api.shareBlocked(node(['servers-assign']), 'policy', true)).toContain('8 servers')
    expect(api.shareBlocked(node(['servers-assign']), 'policy', false)).toBeNull()
  })
  it('says N servers, or N of the cap', () => {
    expect(api.serversCountWords(3, null)).toBe('3 servers')
    expect(api.serversCountWords(1, undefined)).toBe('1 server')
    expect(api.serversCountWords(3, 5)).toBe('3 of 5 servers')
  })
})

describe('offers beside the servers', () => {
  it('shows the state and Withdraw before the accept', () => {
    const onWithdraw = vi.fn()
    render(
      <OffersList
        offers={[
          { id: 'o1', host: 'p.example', state: 'sent', trust: 'team', createdAt: 1_796_083_200 },
          { id: 'o2', host: 'q.example', state: 'connecting', trust: 'team', createdAt: 1 },
        ]}
        onWithdraw={onWithdraw}
      />,
    )
    expect(screen.getByTestId('compute-share-offer-o1').textContent).toContain('waiting to accept')
    fireEvent.click(screen.getByRole('button', { name: 'Withdraw' }))
    expect(onWithdraw).toHaveBeenCalledWith('o1')
    expect(screen.getAllByRole('button', { name: 'Withdraw' })).toHaveLength(1)
    expect(offerWords({ id: 'x', host: 'h', state: 'failed', trust: 'team', createdAt: 1, error: 'remote_admin_off' })).toBe('failed: remote_admin_off')
  })
})

describe('Shared with you', () => {
  const offer = {
    id: 'a'.repeat(32),
    ownerHost: 'owner.example',
    node: { name: 'z13flow', os: 'linux', arch: 'x86_64', cpus: 16, memGb: 64 },
    state: 'offered',
    card: { title: 'owner.example offers you a computer', body: 'owner.example shares z13flow with this server.\nYour share: 1 job at a time.' },
  }
  it('shows the daemon’s card words and accepts with the choice', async () => {
    m.fetchShared.mockResolvedValue({ offers: [offer], shared: [], offersIn: true, byAssign: true })
    m.fetchShareSettings.mockResolvedValue({ byAssign: true, offersIn: true, seatRequestsIn: false })
    m.acceptShared.mockResolvedValue({ note: 'z13flow is connecting.' })
    render(<SharedWithYou />)
    await screen.findByText('owner.example offers you a computer')
    expect(screen.getByText('Your share: 1 job at a time.')).toBeTruthy()
    fireEvent.click(screen.getByLabelText('Every workspace that uses compute'))
    fireEvent.click(screen.getByRole('button', { name: 'Accept' }))
    await waitFor(() => expect(m.acceptShared).toHaveBeenCalledWith(offer.id, 'all', undefined))
    expect((await screen.findByTestId('compute-shared-notice')).textContent).toContain('connecting')
  })

  it('an offer an agent asked for says so and gives that workspace the machine', async () => {
    const asked = { ...offer, workspaces: 'asked', workspaceId: 'ws-agent' }
    m.fetchShared.mockResolvedValue({ offers: [asked], shared: [], offersIn: true, byAssign: true })
    m.fetchShareSettings.mockResolvedValue({ byAssign: true, offersIn: true, seatRequestsIn: false })
    m.acceptShared.mockResolvedValue({ note: 'z13flow is connecting.' })
    render(<SharedWithYou />)
    expect((await screen.findByTestId(`compute-shared-asked-${offer.id}`)).textContent).toContain('ws-agent')
    fireEvent.click(screen.getByRole('button', { name: 'Accept' }))
    await waitFor(() => expect(m.acceptShared).toHaveBeenCalledWith(offer.id, 'this', 'ws-agent'))
  })

  it('declines, leaves, and turns offers off', async () => {
    m.fetchShared.mockResolvedValue({ offers: [offer], shared: [{ ...offer, id: 'b'.repeat(32), state: 'joined' }], offersIn: true, byAssign: true })
    m.fetchShareSettings.mockResolvedValue({ byAssign: true, offersIn: true, seatRequestsIn: false })
    m.declineShared.mockResolvedValue({ ok: true })
    m.leaveShared.mockResolvedValue({ ok: true, ownerTold: true })
    m.setShareSettings.mockResolvedValue({ byAssign: true, offersIn: false, seatRequestsIn: false })
    render(<SharedWithYou />)
    await screen.findByText('owner.example offers you a computer')
    fireEvent.click(screen.getByRole('button', { name: 'Decline' }))
    await waitFor(() => expect(m.declineShared).toHaveBeenCalledWith(offer.id))
    fireEvent.click(screen.getByRole('button', { name: 'Leave' }))
    await waitFor(() => expect(m.leaveShared).toHaveBeenCalledWith('z13flow'))
    fireEvent.click(screen.getByLabelText('Let other servers offer you machines'))
    await waitFor(() => expect(m.setShareSettings).toHaveBeenCalledWith({ offersIn: false }))
    expect(m.turnOnShareSwitch).not.toHaveBeenCalled()
  })

  it('turns offers on only through the owner’s confirm', async () => {
    m.fetchShared.mockResolvedValue({ offers: [], shared: [], offersIn: false, byAssign: true })
    m.fetchShareSettings.mockResolvedValue({ byAssign: true, offersIn: false, seatRequestsIn: false })
    m.turnOnShareSwitch.mockResolvedValue({ byAssign: true, offersIn: true, seatRequestsIn: false })
    render(<SharedWithYou />)
    fireEvent.click(await screen.findByLabelText('Let other servers offer you machines'))
    await waitFor(() => expect(m.turnOnShareSwitch).toHaveBeenCalledWith('offersIn'))
    expect(m.setShareSettings).not.toHaveBeenCalled()
  })
})

describe('This computer (F6)', () => {
  const base = { installed: true, home: '/h', configDir: '/c', node: null, control: null, policy: null }
  it('is a node when the daemon says so, never “not a node” while installed', () => {
    expect(api.localIsOn({ ...base, localState: 'not_installed', installed: false })).toBe(false)
    expect(api.localIsOn({ ...base, localState: 'unreadable' })).toBe(true)
    expect(api.localIsOn({ ...base, localState: 'installed_not_enrolled' })).toBe(true)
    expect(api.localIsOn({ ...base, localState: 'installed_not_enrolled', node: { state: 'unenrolled' } as never })).toBe(false)
    expect(api.localIsOn({ ...base, localState: 'enrolled_elsewhere', node: { state: 'online' } as never })).toBe(true)
    expect(api.localIsOn(null)).toBe(false)
  })
})
