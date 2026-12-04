// @vitest-environment jsdom

// Settings → Compute: the page renders daemon truth (mocked compute-api) and
// sends the owner's gestures. Controller part on the focused server; "This
// computer" part on the local daemon (desktop only).

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { render, screen, waitFor, fireEvent, cleanup, within } from '@testing-library/react'

const features = vi.hoisted(() => ({ computeLocal: true }) as Record<string, unknown>)
vi.mock('@/web/features', async (importOriginal) => {
  const orig = await importOriginal<typeof import('@/web/features')>()
  Object.assign(features, orig.webFeatures, { computeLocal: features.computeLocal })
  return { ...orig, webFeatures: features }
})

vi.mock('./compute-api', async (importOriginal) => {
  const orig = await importOriginal<typeof import('./compute-api')>()
  return {
    ...orig,
    fetchComputeNodes: vi.fn(),
    fetchComputeGrants: vi.fn(),
    fetchComputeJobs: vi.fn(),
    fetchComputeEvents: vi.fn(),
    confirmComputeNode: vi.fn(),
    pauseComputeNode: vi.fn(),
    renameComputeNode: vi.fn(),
    removeComputeNode: vi.fn(),
    mintEnrollCode: vi.fn(),
    setComputeGrant: vi.fn(),
    revokeComputeGrant: vi.fn(),
    setWorkspaceComputeSwitch: vi.fn(),
    fetchLocalStatus: vi.fn(),
    pauseLocalNode: vi.fn(),
    drainLocalNode: vi.fn(),
    resumeLocalNode: vi.fn(),
    setLocalPolicy: vi.fn(),
    enableLocalNode: vi.fn(),
    disableLocalNode: vi.fn(),
    setLocalRemoteAdmin: vi.fn(),
    retireComputeNode: vi.fn(),
    // Join links (0.47.1): none unless a test says so.
    fetchJoinLinks: vi.fn(),
    createJoinLink: vi.fn(),
    revokeJoinLink: vi.fn(),
    approveComputeNodes: vi.fn(),
    rejectComputeNodes: vi.fn(),
    // Shared with you (0.46.20): nothing offered here.
    fetchShared: vi.fn(async () => ({ offers: [], shared: [], offersIn: true, byAssign: false })),
    fetchShareSettings: vi.fn(async () => ({ byAssign: false, offersIn: true, seatRequestsIn: true })),
  }
})

vi.mock('./K2ConnectSection', () => ({ getAccountAccessToken: vi.fn(async () => null) }))
// The CI on K2 Compute row reads its own setting (CiPreviewRow.test.tsx
// covers it); here it is off and the viewer is the owner.
vi.mock('./ci-preview-api', async (importOriginal) => {
  const orig = await importOriginal<typeof import('./ci-preview-api')>()
  return { ...orig, fetchCiPreview: vi.fn(async () => false), fetchCiPreviewRole: vi.fn(async () => 'owner'), saveCiPreview: vi.fn() }
})
// Node admin parts read their own routes; this page's tests don't cover them
// (ComputeAdminParts.test.tsx does).
vi.mock('./compute-admin-api', async (importOriginal) => {
  const orig = await importOriginal<typeof import('./compute-admin-api')>()
  return { ...orig, fetchAdminRequests: vi.fn(async () => ({ requests: [], canApprove: true })), fetchNodeHealth: vi.fn() }
})
// Package requests read their own routes (ComputePackagesParts.test.tsx
// covers them); here they are empty and the sync signal is a no-op.
vi.mock('./compute-packages-api', async (importOriginal) => {
  const orig = await importOriginal<typeof import('./compute-packages-api')>()
  return {
    ...orig,
    fetchPkgRequests: vi.fn(async () => ({ requests: [], canDecide: true })),
    fetchNodePackages: vi.fn(),
    decidePkgRequest: vi.fn(),
    onComputeSync: vi.fn(() => () => {}),
  }
})
vi.mock('../lib/compute-account', async (importOriginal) => {
  const orig = await importOriginal<typeof import('../lib/compute-account')>()
  return {
    ...orig,
    listAccountServers: vi.fn(async () => []),
    requestEnrollTicket: vi.fn(),
    listComputeMachines: vi.fn(async () => ({ ok: true, machines: [] })),
    requestEnrollOffer: vi.fn(),
  }
})

import * as api from './compute-api'
import type { ComputeGrant, ComputeNode, JoinLinksList, LocalStatus } from './compute-api'
import { COMPUTE_MANIFEST, ComputeSection } from './ComputeSection'
import { useSettingsStore } from '@/stores/settings'
import { useProjectsStore } from '@/stores/projects'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { getAccountAccessToken } from './K2ConnectSection'
import { listAccountServers, requestEnrollTicket } from '../lib/compute-account'
import * as pkgApi from './compute-packages-api'

const m = vi.mocked(api)

const DISABLED = new Error(JSON.stringify({ error: { code: 'compute_disabled', hint: 'compute nodes are a preview' } }))

const PENDING: ComputeNode = {
  id: 'n-pend',
  name: 'mini-1',
  fingerprint: 'fp1',
  os: 'linux',
  arch: 'x86_64',
  labels: {},
  state: 'pending',
  enrolledVia: 'code',
  enrolledAt: 1,
  confirmedBy: null,
  controllerPause: null,
  lastSeen: null,
  lastRoute: null,
  protocol: 1,
  nodeVersion: '0.1.0',
  routes: [],
  online: true,
  liveRoute: 'relay',
  queued: 0,
  running: 0,
  sas: '123 456',
}

const ONLINE: ComputeNode = {
  ...PENDING,
  id: 'n-on',
  name: 'mini-2',
  state: 'active',
  sas: undefined,
  confirmedBy: 'owner',
  running: 1,
  queued: 2,
  lastSeen: Math.floor(Date.now() / 1000),
  offer: {
    control: 'active',
    available: true,
    unavailable: [],
    caps: { cpu_millis: 8000, mem_bytes: 16 * 2 ** 30, disk_budget_bytes: 100 * 2 ** 30, hard: true },
    free: { cpu_millis: 4000, mem_bytes: 8 * 2 ** 30, disk_free_bytes: 50 * 2 ** 30 },
    parallelMax: 2,
    tools: { cargo: '1.95.0', node: '22.1.0' },
  },
}

const GRANT: ComputeGrant = {
  nodeId: 'n-on',
  workspaceId: 'p-sales',
  scopes: 'run',
  maxJobSecs: 3600,
  maxDiskGb: 20,
  maxParallel: 1,
  maxQueued: 10,
  warmAt: null,
  expiresAt: null,
  grantedBy: 'owner',
  grantedAt: 1,
  node: 'mini-2',
  workspace: 'sales',
}

const LOCAL_OFF: LocalStatus = {
  installed: false,
  home: '/var/k2node',
  configDir: '/etc/k2-node',
  node: null,
  control: null,
  policy: null,
  platform: 'macos',
  homeCheck: { home: '/Users/r', mode: '755', private: false, readable: ['/Users/r/Documents', '/Users/r/.ssh'] },
}

const NO_JOIN_LINKS: JoinLinksList = {
  links: [],
  pending: [],
  unconfirmed: [],
  throttledUntil: null,
  viewer: 'owner',
  canCreate: true,
  canApprove: true,
  limits: { liveLinks: 20, pendingByLink: 50, maxUses: 100, maxExpiresSecs: 30 * 86400 },
}

let setComputePreview: ReturnType<typeof vi.fn>

function project(id: string, name: string, extra: Record<string, unknown> = {}): unknown {
  return { id, name, path: `/ws/${name}`, workspaces: [], ...extra }
}

beforeEach(() => {
  cleanup()
  vi.clearAllMocks()
  features.computeLocal = true
  setComputePreview = vi.fn(async () => {})
  useSettingsStore.setState({ computePreview: true, setComputePreview } as never)
  useProjectsStore.setState({
    projects: [project('p-sales', 'sales', { agentsCanUseCompute: 0 }), project('p-ops', 'ops')],
  } as never)
  useConfirmDialogStore.setState({ confirm: vi.fn(async () => true) } as never)
  m.fetchComputeNodes.mockResolvedValue({ nodes: [PENDING, ONLINE], waitingCodes: [], controller: 'rosita.k2.dev' })
  m.fetchComputeGrants.mockResolvedValue([GRANT])
  m.fetchComputeJobs.mockResolvedValue([])
  m.fetchComputeEvents.mockResolvedValue([])
  m.fetchLocalStatus.mockResolvedValue(LOCAL_OFF)
  m.fetchJoinLinks.mockResolvedValue(NO_JOIN_LINKS)
  for (const fn of [
    m.confirmComputeNode,
    m.pauseComputeNode,
    m.removeComputeNode,
    m.revokeComputeGrant,
    m.setComputeGrant,
    m.pauseLocalNode,
    m.setLocalPolicy,
  ]) {
    fn.mockResolvedValue({ ok: true } as never)
  }
  m.setWorkspaceComputeSwitch.mockResolvedValue({ ok: true, agentsCanUseCompute: true })
  vi.mocked(getAccountAccessToken).mockResolvedValue(null)
  vi.mocked(listAccountServers).mockResolvedValue([])
  vi.mocked(requestEnrollTicket).mockReset()
})

afterEach(() => {
  cleanup()
})

/** The page is tabs (Machines, Machine settings, Jobs, This computer). */
async function openTab(name: string): Promise<void> {
  fireEvent.click(await screen.findByRole('tab', { name: new RegExp(`^${name}`) }))
}

describe('agents are not on this page', () => {
  it('no "Agents that can use compute" section, no per-agent switches; a note points at the Agent tab', async () => {
    render(<ComputeSection />)
    await screen.findByTestId('compute-machines')
    expect(screen.queryByText('Agents that can use compute')).toBeNull()
    expect(screen.queryByTestId('compute-agents')).toBeNull()
    expect(screen.queryByRole('switch', { name: /^Use compute:/ })).toBeNull()
    expect(screen.getByTestId('compute-agents-note').textContent).toContain('Which agents may use them is set on each agent’s page')
    expect(m.setWorkspaceComputeSwitch).not.toHaveBeenCalled()
    expect(COMPUTE_MANIFEST.map((e) => e.id)).not.toContain('compute.agents')
  })
})

describe('preview off', () => {
  it('shows the switch and one paragraph, nothing else for the controller', async () => {
    useSettingsStore.setState({ computePreview: false } as never)
    m.fetchComputeNodes.mockRejectedValue(DISABLED)
    render(<ComputeSection />)
    const sw = await screen.findByRole('switch', { name: 'Let agents use your machines' })
    await waitFor(() => expect(m.fetchComputeNodes).toHaveBeenCalled())
    await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('false'))
    expect(screen.queryByText('Add a machine')).toBeNull()
    expect(screen.queryByRole('tab', { name: /^Machine settings/ })).toBeNull()
    expect(await screen.findByTestId('compute-off')).toBeTruthy()
    expect(screen.queryByTestId('compute-node-mini-2')).toBeNull()
    expect(m.fetchComputeGrants).not.toHaveBeenCalled()
    fireEvent.click(sw)
    await waitFor(() => expect(setComputePreview).toHaveBeenCalledWith(true))
  })

  it('shows CI on K2 Compute under the compute switch, saying it needs compute on', async () => {
    useSettingsStore.setState({ computePreview: false } as never)
    m.fetchComputeNodes.mockRejectedValue(DISABLED)
    render(<ComputeSection />)
    const row = await screen.findByTestId('ci-preview-row')
    expect(within(row).getByRole('switch', { name: 'CI on K2 Compute (preview)' })).toBeTruthy()
    await waitFor(() => expect(within(row).getByTestId('ci-preview-needs-compute').textContent).toContain('Let agents use your machines is on'))
    expect(COMPUTE_MANIFEST.map((e) => e.id)).toContain('compute.ci-preview')
  })
})

describe('nodes of this server', () => {
  it('a pending node: the page shows its code and the owner says yes when the machine shows the same', async () => {
    render(<ComputeSection />)
    await openTab('Machine settings')
    const card = await screen.findByTestId('compute-node-mini-1')
    expect(within(card).getByTestId('node-dot').textContent).toBe('Waiting for your OK')
    expect(card.textContent).toContain('Does mini-1 show 123 456?')
    fireEvent.click(within(card).getByRole('button', { name: 'Yes, that’s it' }))
    await waitFor(() => expect(m.confirmComputeNode).toHaveBeenCalledWith('mini-1', '123456'))
    // Remove lives in the machine's menu.
    fireEvent.click(within(card).getByRole('button', { name: 'More actions for mini-1' }))
    expect(await screen.findByRole('menuitem', { name: /Remove from this server/ })).toBeTruthy()
  })

  it('an online node: details, pause, finish jobs then stop, and remove from its menu', async () => {
    render(<ComputeSection />)
    await openTab('Machine settings')
    const card = await screen.findByTestId('compute-node-mini-2')
    expect(within(card).getByTestId('node-dot').textContent).toBe('Online')
    expect(card.textContent).toContain('8 cores')
    expect(card.textContent).toContain('16 GB RAM')
    expect(card.textContent).toContain('50 GB free')
    expect(card.textContent).toContain('1 running · 2 queued')
    // Tools sit behind Show, as quiet text.
    expect(card.textContent).not.toContain('cargo 1.95.0')
    fireEvent.click(within(card).getByRole('button', { name: 'Show' }))
    expect(card.textContent).toContain('cargo 1.95.0')

    // Not paused: Pause, and no Resume.
    expect(within(card).queryByRole('button', { name: 'Resume' })).toBeNull()
    fireEvent.click(within(card).getByRole('button', { name: 'Pause' }))
    await waitFor(() => expect(m.pauseComputeNode).toHaveBeenCalledWith('mini-2', 'pause'))

    fireEvent.click(within(card).getByRole('button', { name: 'More actions for mini-2' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: /Finish jobs, then stop/ }))
    await waitFor(() => expect(m.pauseComputeNode).toHaveBeenCalledWith('mini-2', 'drain'))

    fireEvent.click(within(card).getByRole('button', { name: 'More actions for mini-2' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: /Remove from this server/ }))
    await waitFor(() => expect(m.removeComputeNode).toHaveBeenCalledWith('mini-2'))
    expect(useConfirmDialogStore.getState().confirm).toHaveBeenCalledTimes(1)
    expect((await screen.findByTestId('compute-removed-note')).textContent).toBe('mini-2 is removed. To use it again, pair it again.')
  })

  it('a paused node can be resumed', async () => {
    m.fetchComputeNodes.mockResolvedValue({
      nodes: [{ ...ONLINE, controllerPause: 'paused' }],
      waitingCodes: [],
      controller: 'rosita.k2.dev',
    })
    render(<ComputeSection />)
    await openTab('Machine settings')
    const card = await screen.findByTestId('compute-node-mini-2')
    expect(within(card).getByTestId('node-dot').textContent).toBe('Paused')
    fireEvent.click(within(card).getByRole('button', { name: 'Resume' }))
    await waitFor(() => expect(m.pauseComputeNode).toHaveBeenCalledWith('mini-2', 'resume'))
  })

  it('a grant: revoke; the workspace switch is read-only here (Agent tab owns it)', async () => {
    render(<ComputeSection />)
    await openTab('Machine settings')
    const row = await screen.findByTestId('compute-grant-sales')
    expect(row.textContent).toContain('sales')
    expect(within(row).queryByRole('switch')).toBeNull()
    expect(within(row).getByTestId('compute-grant-switch').textContent).toBe(
      'Its Agent tab doesn’t allow compute yet',
    )

    fireEvent.click(within(row).getByRole('button', { name: 'Revoke' }))
    await waitFor(() => expect(m.revokeComputeGrant).toHaveBeenCalledWith('mini-2', 'p-sales'))
  })

  it('shows the offer features and a job\'s needs', async () => {
    m.fetchComputeNodes.mockResolvedValue({
      nodes: [{ ...ONLINE, offer: { ...ONLINE.offer!, features: ['needs', 'system-packages'] } }],
      waitingCodes: [],
      controller: 'rosita.k2.dev',
    })
    m.fetchComputeJobs.mockResolvedValue([
      {
        id: 'job-1',
        short: 'j1',
        node: 'mini-2',
        workspace: 'sales',
        argv: ['cargo', 'test'],
        state: 'running',
        reason: null,
        exitCode: null,
        createdAt: Math.floor(Date.now() / 1000),
        needs: { toolchains: ['rust 1.95'], packages: ['libssl-dev'] },
      },
      { id: 'job-2', short: 'j2', node: 'mini-2', workspace: 'sales', argv: ['ls'], state: 'done', reason: null, exitCode: 0, createdAt: 1 },
    ])
    render(<ComputeSection />)
    await openTab('Machine settings')
    fireEvent.click(within(await screen.findByTestId('compute-node-mini-2')).getByRole('button', { name: 'Show' }))
    const features = await screen.findByTestId('compute-node-features')
    expect(features.textContent).toBe('[needs, system-packages]')
    await openTab('Jobs')
    const needs = await screen.findAllByTestId('compute-job-needs')
    expect(needs).toHaveLength(1)
    expect(needs[0].textContent).toBe('needs toolchains: rust 1.95; packages: libssl-dev')
  })

  it('a refusal shows code and hint', async () => {
    m.pauseComputeNode.mockRejectedValue(
      new Error(JSON.stringify({ error: { code: 'owner_only', hint: 'only the owner' } })),
    )
    render(<ComputeSection />)
    await openTab('Machine settings')
    const card = await screen.findByTestId('compute-node-mini-2')
    fireEvent.click(within(card).getByRole('button', { name: 'Pause' }))
    await waitFor(() => expect(card.textContent).toContain('Only the server’s owner can pause a machine.'))
  })

  it('add a node shows the enroll code and install commands', async () => {
    m.mintEnrollCode.mockResolvedValue({
      name: 'mini-3',
      code: 'ABCDE-FGHJK',
      controllerFp: 'ff',
      enroll: 'ABCDE-FGHJK.0123456789abcdef',
      expiresAt: Math.floor(Date.now() / 1000) + 600,
      controllerUrl: 'https://rosita.k2.dev',
      install: { linux: 'sudo linux-install', macos: 'sudo mac-install', enrollOnly: 'k2-node enroll x' },
      confirm: 'k2 compute node confirm mini-3 <code>',
    })
    render(<ComputeSection />)
    // The old one-machine route sits behind "Pair one machine with a code"
    // at the foot of Add machines (K2 Design's join-link spec §7).
    fireEvent.click(await screen.findByRole('button', { name: 'Pair one machine with a code' }))
    const name = await screen.findByLabelText('Machine name')
    fireEvent.change(name, { target: { value: 'mini-3' } })
    fireEvent.click(screen.getByRole('button', { name: 'Make pairing code' }))
    const box = await screen.findByTestId('compute-enroll-code')
    expect(m.mintEnrollCode).toHaveBeenCalledWith('mini-3')
    expect(box.textContent).toContain('ABCDE-FGHJK.0123456789abcdef')
    expect(box.textContent).toContain('sudo linux-install')
    expect(box.textContent).toContain('sudo mac-install')
    expect(box.textContent).toContain('k2-node enroll x')
  })
})

describe('join links on the Machines tab (0.47.1)', () => {
  const LINK = {
    id: 'jl-1',
    label: 'ci pool',
    os: null,
    uses: 20,
    used: 1,
    preApprove: false,
    home: 'private' as const,
    createdBy: 'owner',
    createdAt: 1,
    expiresAt: Math.floor(Date.now() / 1000) + 86400 * 6,
    revokedBy: null,
    revokedAt: null,
    state: 'live' as const,
    usesLeft: 19,
  }
  const JOINED = {
    id: 'n-link',
    name: 'build-01',
    askedName: null,
    fingerprint: 'aabbccddeeff00112233',
    joinedAt: Math.floor(Date.now() / 1000) - 60,
    linkId: 'jl-1',
    linkLabel: 'ci pool',
    link: LINK,
    route: 'lan' as const,
    nodeVersion: '0.47.1',
    says: { os: 'linux', arch: 'x86_64' },
    verified: [],
    unverified: [],
    sas: '482 913',
  }
  const LINK_NODE: ComputeNode = { ...PENDING, id: 'n-link', name: 'build-01', enrolledVia: 'link', join: JOINED }

  it('the manifest: Add machines finds join links and pairing codes; Join links points at the same group', () => {
    const add = COMPUTE_MANIFEST.find((e) => e.id === 'compute.add-node')
    expect(add?.label).toBe('Add machines')
    expect(add?.description).toBe('Make a join link to add machines')
    for (const k of ['join link', 'join', 'link', 'approve', 'pending', 'many machines', 'pairing', 'code']) expect(add?.keywords).toContain(k)
    expect(COMPUTE_MANIFEST.find((e) => e.id === 'compute.join-links')?.label).toBe('Join links')
  })

  it('order: Compute on this server, Waiting for you, Machines, Add machines; a link machine waits on its card, not in Machines', async () => {
    m.fetchComputeNodes.mockResolvedValue({ nodes: [PENDING, ONLINE, LINK_NODE], waitingCodes: [], controller: 'alex.k2.dev' })
    m.fetchJoinLinks.mockResolvedValue({ ...NO_JOIN_LINKS, links: [{ ...LINK, endedAt: null, refused: [] }], pending: [JOINED] })
    render(<ComputeSection />)
    const waiting = await screen.findByTestId('compute-join-waiting')
    const machines = screen.getByTestId('compute-machines')
    const add = screen.getByTestId('compute-add-machines')
    expect(waiting.compareDocumentPosition(machines) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(machines.compareDocumentPosition(add) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(within(waiting).getByTestId('compute-join-row-build-01')).toBeTruthy()
    await waitFor(() => expect(within(machines).queryByTestId('compute-machine-mini-1')).toBeTruthy())
    expect(within(machines).queryByTestId('compute-machine-build-01')).toBeNull()
    expect(within(add).getByTestId('compute-link-jl-1')).toBeTruthy()
    expect(screen.queryByText('Add a machine')).toBeNull()
  })

  it('approving from the card: Machines says they are added, with a New tag', async () => {
    m.fetchComputeNodes.mockResolvedValue({ nodes: [ONLINE, LINK_NODE], waitingCodes: [], controller: 'alex.k2.dev' })
    m.fetchJoinLinks.mockResolvedValue({ ...NO_JOIN_LINKS, pending: [JOINED] })
    m.approveComputeNodes.mockImplementation(async () => {
      m.fetchComputeNodes.mockResolvedValue({
        nodes: [ONLINE, { ...LINK_NODE, state: 'active', join: undefined, sas: undefined }],
        waitingCodes: [],
        controller: 'alex.k2.dev',
      })
      m.fetchJoinLinks.mockResolvedValue(NO_JOIN_LINKS)
      return { ok: true, approved: ['build-01'], approvedIds: ['n-link'], skipped: [], autoGranted: [] }
    })
    render(<ComputeSection />)
    fireEvent.click(await screen.findByRole('button', { name: 'Approve all (1)' }))
    await waitFor(() => expect(m.approveComputeNodes).toHaveBeenCalledWith(['n-link']))
    const note = await screen.findByTestId('compute-join-approved')
    expect(note.textContent).toContain('build-01 is added')
    await waitFor(() => expect(screen.queryByTestId('compute-join-waiting')).toBeNull())
    const row = await screen.findByTestId('compute-machine-build-01')
    expect(within(row).getByText('New')).toBeTruthy()
  })

  it('the join links read failing leaves the rest of the page and the one-machine row', async () => {
    m.fetchJoinLinks.mockRejectedValue(new Error('connection refused'))
    render(<ComputeSection />)
    expect((await screen.findByTestId('compute-links-error')).textContent).toContain('Couldn’t load your join links')
    expect(screen.getByRole('button', { name: 'Pair one machine with a code' })).toBeTruthy()
    expect(screen.getByTestId('compute-machines')).toBeTruthy()
  })
})

describe('this computer', () => {
  async function openSheet(): Promise<HTMLElement> {
    const sw = await screen.findByRole('switch', { name: 'Let a server run jobs on this computer' })
    fireEvent.click(sw)
    return screen.findByTestId('compute-enable-sheet')
  }

  function fillCodeForm(sheet: HTMLElement): void {
    fireEvent.change(within(sheet).getByLabelText('Name for this computer'), { target: { value: 'mac-1' } })
    fireEvent.change(within(sheet).getByLabelText('Server address'), { target: { value: 'https://rosita.k2.dev' } })
    fireEvent.change(within(sheet).getByLabelText('Pairing code'), { target: { value: 'ABCDE-FGHJK.0123456789abcdef' } })
  }

  it('off state: the home check and the private-home choice is sent explicitly', async () => {
    m.enableLocalNode.mockResolvedValue({ ok: true, step: 'enrolling', message: 'Enrolling…' })
    render(<ComputeSection />)
    await openTab('This computer')
    const part = await screen.findByTestId('compute-this-computer')
    expect(part.textContent).toContain('separate, limited user')
    const sheet = await openSheet()
    const readable = within(sheet).getByTestId('compute-home-readable')
    expect(readable.textContent).toContain('/Users/r/Documents')
    expect(readable.textContent).toContain('/Users/r/.ssh')
    const box = within(sheet).getByLabelText('Make my home folder private (chmod 700)') as HTMLInputElement
    expect(box.checked).toBe(true)
    fillCodeForm(sheet)
    fireEvent.click(within(sheet).getByRole('button', { name: 'Pair this computer' }))
    await waitFor(() =>
      expect(m.enableLocalNode).toHaveBeenCalledWith({
        controller: 'https://rosita.k2.dev',
        enroll: 'ABCDE-FGHJK.0123456789abcdef',
        name: 'mac-1',
        privateHome: true,
        remoteAdmin: 'policy',
      }),
    )
  })

  it('an already private home starts unchecked and sends privateHome: false', async () => {
    m.fetchLocalStatus.mockResolvedValue({
      ...LOCAL_OFF,
      homeCheck: { home: '/Users/r', mode: '700', private: true, readable: [] },
    })
    m.enableLocalNode.mockResolvedValue({ ok: true, step: 'waiting' })
    render(<ComputeSection />)
    await openTab('This computer')
    const sheet = await openSheet()
    const box = within(sheet).getByLabelText('Make my home folder private (chmod 700)') as HTMLInputElement
    expect(box.checked).toBe(false)
    fillCodeForm(sheet)
    fireEvent.click(within(sheet).getByRole('button', { name: 'Pair this computer' }))
    await waitFor(() => expect(m.enableLocalNode).toHaveBeenCalledTimes(1))
    expect(m.enableLocalNode.mock.calls[0][0]).toMatchObject({ privateHome: false })
    expect(Object.prototype.hasOwnProperty.call(m.enableLocalNode.mock.calls[0][0], 'privateHome')).toBe(true)
  })

  it('needs_root shows the admin command to run once', async () => {
    m.enableLocalNode.mockResolvedValue({
      ok: true,
      step: 'needs_root',
      mode: 'command',
      command: 'sudo /Applications/K2.app/k2-node-install --enroll X',
      message: 'This needs an admin once.',
    })
    render(<ComputeSection />)
    await openTab('This computer')
    const sheet = await openSheet()
    fillCodeForm(sheet)
    fireEvent.click(within(sheet).getByRole('button', { name: 'Pair this computer' }))
    const result = await screen.findByTestId('compute-enable-result')
    expect(result.textContent).toContain('sudo /Applications/K2.app/k2-node-install --enroll X')
    expect(result.textContent).toContain('run this once as an admin')
  })

  it('a pending node on this window\'s server offers Confirm with the node code', async () => {
    m.fetchLocalStatus.mockResolvedValue({
      ...LOCAL_OFF,
      installed: true,
      node: { state: 'pending', name: 'mac-1', controller: 'https://rosita.k2.dev', sas: '654321', node_fp: 'ab', control: 'active', running: [] },
    })
    m.confirmComputeNode.mockResolvedValue({ ok: true })
    render(<ComputeSection />)
    await openTab('This computer')
    const sas = await screen.findByTestId('compute-local-sas')
    expect(sas.textContent).toContain('654 321')
    fireEvent.click(within(sas).getByRole('button', { name: 'Confirm' }))
    await waitFor(() => expect(m.confirmComputeNode).toHaveBeenCalledWith('mac-1', '654321'))
  })

  it('on state: pause after current jobs vs pause now', async () => {
    m.fetchLocalStatus.mockResolvedValue({
      ...LOCAL_OFF,
      installed: true,
      node: { state: 'online', name: 'mac-1', controller: 'https://other.k2.dev', control: 'active', running: ['job-a'] },
      policy: { cpu_cap_percent: 60, availability: 'always' },
    })
    render(<ComputeSection />)
    await openTab('This computer')
    const panel = await screen.findByTestId('compute-local-node')
    expect(panel.textContent).toContain('job-a')
    fireEvent.click(within(panel).getByRole('button', { name: 'Pause after current jobs' }))
    await waitFor(() => expect(m.pauseLocalNode).toHaveBeenCalledWith(false))
    await waitFor(() => expect((within(panel).getByRole('button', { name: 'Pause now' }) as HTMLButtonElement).disabled).toBe(false))
    fireEvent.click(within(panel).getByRole('button', { name: 'Pause now' }))
    await waitFor(() => expect(m.pauseLocalNode).toHaveBeenCalledWith(true))
  })

  it('one-click: picks an account server and enrolls with a Connect ticket', async () => {
    const acct = await import('../lib/compute-account')
    const conn = await import('./K2ConnectSection')
    vi.mocked(conn.getAccountAccessToken).mockResolvedValue('acc-tok')
    vi.mocked(acct.listAccountServers).mockResolvedValue([{ label: 'rosita', status: 'active', tunnel_token: 'x' }])
    vi.mocked(acct.requestEnrollTicket).mockResolvedValue({ ok: true, ticket: 'tkt-1' })
    m.fetchLocalStatus.mockResolvedValue({
      ...LOCAL_OFF,
      installed: true,
      node: { state: 'unenrolled', node_fp: 'fp-local', name: null, control: 'active', running: [] },
    })
    m.enableLocalNode.mockResolvedValue({ ok: true, step: 'enrolling' })
    render(<ComputeSection />)
    await openTab('This computer')
    const sheet = await openSheet()
    fireEvent.change(within(sheet).getByLabelText('Name for this computer'), { target: { value: 'mac-1' } })
    fireEvent.click(within(sheet).getByRole('button', { name: 'Pick one of your servers' }))
    fireEvent.click(await within(sheet).findByRole('button', { name: 'rosita.k2.dev' }))
    await waitFor(() =>
      expect(acct.requestEnrollTicket).toHaveBeenCalledWith('acc-tok', { controllerSub: 'rosita', nodeFp: 'fp-local', nodeName: 'mac-1' }),
    )
    await waitFor(() =>
      expect(m.enableLocalNode).toHaveBeenCalledWith({
        controller: 'https://rosita.k2.dev',
        ticket: 'tkt-1',
        name: 'mac-1',
        privateHome: true,
        remoteAdmin: 'policy',
      }),
    )
  })

  it('one-click with no node key yet: installs first, then pairs with the key the install returned', async () => {
    vi.mocked(getAccountAccessToken).mockResolvedValue('acc-tok')
    vi.mocked(listAccountServers).mockResolvedValue([{ label: 'rosita', status: 'active', tunnel_token: 'x' }])
    vi.mocked(requestEnrollTicket).mockResolvedValue({ ok: true, ticket: 'tkt-2' })
    m.enableLocalNode
      .mockResolvedValueOnce({ ok: true, step: 'installed', nodeFp: 'fp-new', message: 'installed' })
      .mockResolvedValueOnce({ ok: true, step: 'waiting', requestId: 'r1' })
    render(<ComputeSection />)
    await openTab('This computer')
    const sheet = await openSheet()
    fireEvent.change(within(sheet).getByLabelText('Name for this computer'), { target: { value: 'mac-1' } })
    fireEvent.click(within(sheet).getByRole('button', { name: 'Pick one of your servers' }))
    fireEvent.click(await within(sheet).findByRole('button', { name: 'rosita.k2.dev' }))
    await waitFor(() => expect(m.enableLocalNode).toHaveBeenCalledTimes(2))
    expect(m.enableLocalNode.mock.calls[0][0]).toEqual({ name: 'mac-1', privateHome: true, remoteAdmin: 'policy' })
    expect(requestEnrollTicket).toHaveBeenCalledTimes(1)
    expect(requestEnrollTicket).toHaveBeenCalledWith('acc-tok', { controllerSub: 'rosita', nodeFp: 'fp-new', nodeName: 'mac-1' })
    expect(m.enableLocalNode.mock.calls[1][0]).toEqual({
      controller: 'https://rosita.k2.dev',
      ticket: 'tkt-2',
      name: 'mac-1',
      privateHome: true,
      remoteAdmin: 'policy',
    })
  })

  // Two toggles right below the main
  // one; policy on by default and sent with the enable (one root step);
  // full only when asked, and only while policy is on.
  it('remote admin: policy is on by default and rides the enable; full is hidden until policy is on', async () => {
    m.enableLocalNode.mockResolvedValue({ ok: true, step: 'waiting' })
    render(<ComputeSection />)
    await openTab('This computer')
    const part = await screen.findByTestId('compute-this-computer')
    const policy = await within(part).findByRole('switch', { name: 'Let K2 keep this computer updated and healthy' })
    expect(policy.getAttribute('aria-checked')).toBe('true')
    const full = within(part).getByRole('switch', { name: 'Also let K2 run admin scripts as root' })
    expect(full.getAttribute('aria-checked')).toBe('false')
    // Below the main switch, in that order.
    const switches = within(part).getAllByRole('switch').map((s) => s.getAttribute('aria-label'))
    expect(switches.slice(0, 3)).toEqual([
      'Let a server run jobs on this computer',
      'Let K2 keep this computer updated and healthy',
      'Also let K2 run admin scripts as root',
    ])
    const sheet = await openSheet()
    fillCodeForm(sheet)
    fireEvent.click(within(sheet).getByRole('button', { name: 'Pair this computer' }))
    await waitFor(() => expect(m.enableLocalNode).toHaveBeenCalledTimes(1))
    expect(m.enableLocalNode.mock.calls[0][0].remoteAdmin).toBe('policy')
  })

  it('remote admin: full is an opt-in; policy off sends off and clears full', async () => {
    m.enableLocalNode.mockResolvedValue({ ok: true, step: 'waiting' })
    render(<ComputeSection />)
    await openTab('This computer')
    const part = await screen.findByTestId('compute-this-computer')
    const sheet = await openSheet()
    fillCodeForm(sheet)
    fireEvent.click(within(part).getByRole('switch', { name: 'Also let K2 run admin scripts as root' }))
    fireEvent.click(within(sheet).getByRole('button', { name: 'Pair this computer' }))
    await waitFor(() => expect(m.enableLocalNode).toHaveBeenCalledTimes(1))
    expect(m.enableLocalNode.mock.calls[0][0].remoteAdmin).toBe('full')

    const policy = within(part).getByRole('switch', { name: 'Let K2 keep this computer updated and healthy' })
    fireEvent.click(policy)
    expect(within(part).queryByRole('switch', { name: 'Also let K2 run admin scripts as root' })).toBeNull()
    await waitFor(() => expect((within(sheet).getByRole('button', { name: 'Pair this computer' }) as HTMLButtonElement).disabled).toBe(false))
    fireEvent.click(within(sheet).getByRole('button', { name: 'Pair this computer' }))
    await waitFor(() => expect(m.enableLocalNode).toHaveBeenCalledTimes(2))
    expect(m.enableLocalNode.mock.calls[1][0].remoteAdmin).toBe('off')

    // Policy back on never brings full back by itself.
    fireEvent.click(policy)
    const full = within(part).getByRole('switch', { name: 'Also let K2 run admin scripts as root' })
    expect(full.getAttribute('aria-checked')).toBe('false')
  })

  it('a reinstall over an earlier off starts from off and sends off (never a silent raise)', async () => {
    m.fetchLocalStatus.mockResolvedValue({ ...LOCAL_OFF, remoteAdmin: 'off' })
    m.enableLocalNode.mockResolvedValue({ ok: true, step: 'waiting' })
    render(<ComputeSection />)
    await openTab('This computer')
    const part = await screen.findByTestId('compute-this-computer')
    const policy = await within(part).findByRole('switch', { name: 'Let K2 keep this computer updated and healthy' })
    await waitFor(() => expect(policy.getAttribute('aria-checked')).toBe('false'))
    const sheet = await openSheet()
    fillCodeForm(sheet)
    fireEvent.click(within(sheet).getByRole('button', { name: 'Pair this computer' }))
    await waitFor(() => expect(m.enableLocalNode).toHaveBeenCalledTimes(1))
    expect(m.enableLocalNode.mock.calls[0][0].remoteAdmin).toBe('off')
  })

  it('stopping lists the jobs running here before it asks (Q2)', async () => {
    m.fetchLocalStatus.mockResolvedValue({
      ...LOCAL_OFF,
      installed: true,
      node: { state: 'online', name: 'mac-1', controller: 'https://other.k2.dev', control: 'active', running: ['job-a', 'job-b'] },
      remoteAdmin: 'policy',
    })
    const confirm = vi.fn(async () => false)
    useConfirmDialogStore.setState({ confirm } as never)
    render(<ComputeSection />)
    await openTab('This computer')
    const panel = await screen.findByTestId('compute-local-node')
    fireEvent.click(within(panel).getByRole('button', { name: 'Stop running jobs…' }))
    await waitFor(() => expect(confirm).toHaveBeenCalledTimes(1))
    const arg = (confirm.mock.calls[0] as unknown as [{ message: string }])[0]
    expect(arg.message).toContain('job-a, job-b')
    expect(m.disableLocalNode).not.toHaveBeenCalled()
  })

  it("on state, remote admin off: \"K2 can't update this node\" with the command; the switch asks the daemon", async () => {
    m.fetchLocalStatus.mockResolvedValue({
      ...LOCAL_OFF,
      installed: true,
      node: { state: 'online', name: 'mac-1', controller: 'https://other.k2.dev', control: 'active', running: [] },
      remoteAdmin: 'off',
      remoteAdminCommand: "sudo '/Library/Application Support/K2/node/k2-node' admin level policy",
    })
    m.setLocalRemoteAdmin.mockResolvedValue({ ok: true, done: true, remoteAdmin: 'policy', message: 'K2 keeps this node updated and healthy (remote admin: policy).' })
    render(<ComputeSection />)
    await openTab('This computer')
    const ra = await screen.findByTestId('compute-local-remote-admin')
    const warn = within(ra).getByTestId('compute-cant-update')
    expect(warn.textContent).toContain("K2 can’t update this computer")
    expect(warn.textContent).toContain('admin level policy')
    expect(within(ra).queryByRole('switch', { name: 'Also let K2 run admin scripts as root' })).toBeNull()
    fireEvent.click(within(ra).getByRole('switch', { name: 'Let K2 keep this computer updated and healthy' }))
    await waitFor(() => expect(m.setLocalRemoteAdmin).toHaveBeenCalledWith('policy'))
    expect(await within(ra).findByText('K2 keeps this node updated and healthy (remote admin: policy).')).toBeTruthy()
  })

  it('on state, remote admin policy: full asks the daemon; a command to copy when root needs the owner', async () => {
    m.fetchLocalStatus.mockResolvedValue({
      ...LOCAL_OFF,
      installed: true,
      node: { state: 'online', name: 'mac-1', controller: 'https://other.k2.dev', control: 'active', running: [] },
      remoteAdmin: 'policy',
    })
    m.setLocalRemoteAdmin.mockResolvedValue({ ok: true, done: false, rootNeeded: true, command: 'sudo /usr/local/libexec/k2-node admin level full' })
    render(<ComputeSection />)
    await openTab('This computer')
    const ra = await screen.findByTestId('compute-local-remote-admin')
    expect(within(ra).queryByTestId('compute-cant-update')).toBeNull()
    expect(within(ra).getByRole('switch', { name: 'Let K2 keep this computer updated and healthy' }).getAttribute('aria-checked')).toBe('true')
    fireEvent.click(within(ra).getByRole('switch', { name: 'Also let K2 run admin scripts as root' }))
    await waitFor(() => expect(m.setLocalRemoteAdmin).toHaveBeenCalledWith('full'))
    expect((await within(ra).findByText('sudo /usr/local/libexec/k2-node admin level full')).textContent).toContain('admin level full')
  })

  it('shows a pending enroll request and a failed enroll', async () => {
    m.fetchLocalStatus.mockResolvedValueOnce({ ...LOCAL_OFF, enrollRequestPending: true })
    m.fetchLocalStatus.mockResolvedValue({
      ...LOCAL_OFF,
      enrollRequestPending: false,
      enrollResult: { id: 'r1', ok: false, message: 'enroll code expired', sas: null, name: 'mac-1', at: Math.floor(Date.now() / 1000) },
    })
    const { unmount } = render(<ComputeSection />)
    await openTab('This computer')
    expect((await screen.findByTestId('compute-enroll-pending')).textContent).toContain('Waiting for the server to answer')
    unmount()
    render(<ComputeSection />)
    await openTab('This computer')
    expect((await screen.findByTestId('compute-enroll-failed')).textContent).toContain('enroll code expired')
  })

  it('limits: repo toolchains is sent as a boolean', async () => {
    m.fetchLocalStatus.mockResolvedValue({
      ...LOCAL_OFF,
      installed: true,
      node: { state: 'online', name: 'mac-1', controller: 'https://other.k2.dev', control: 'active', running: [] },
      policy: { cpu_cap_percent: 60, availability: 'always' },
    })
    render(<ComputeSection />)
    await openTab('This computer')
    const panel = await screen.findByTestId('compute-local-node')
    const sw = within(panel).getByRole('switch', { name: "Install the toolchains a job's repo declares" })
    expect(sw.getAttribute('aria-checked')).toBe('true')
    fireEvent.click(sw)
    fireEvent.click(within(panel).getByRole('button', { name: 'Save limits' }))
    await waitFor(() => expect(m.setLocalPolicy).toHaveBeenCalledWith({ repo_toolchains: false }))
  })

  it('stop being a node: done, or the admin command', async () => {
    m.fetchLocalStatus.mockResolvedValue({
      ...LOCAL_OFF,
      installed: true,
      node: { state: 'online', name: 'mac-1', controller: 'https://other.k2.dev', control: 'active', running: [] },
    })
    m.disableLocalNode.mockResolvedValueOnce({ done: false, command: 'sudo k2-node uninstall', message: 'Run this once as an admin' })
    render(<ComputeSection />)
    await openTab('This computer')
    const panel = await screen.findByTestId('compute-local-node')
    fireEvent.click(within(panel).getByRole('button', { name: 'Stop running jobs…' }))
    await waitFor(() => expect(m.disableLocalNode).toHaveBeenCalledTimes(1))
    await waitFor(() => expect(panel.textContent).toContain('sudo k2-node uninstall'))
  })

  it('one-click falls back to an enroll code when Connect has no ticket route', async () => {
    const acct = await import('../lib/compute-account')
    const conn = await import('./K2ConnectSection')
    vi.mocked(conn.getAccountAccessToken).mockResolvedValue('acc-tok')
    vi.mocked(acct.listAccountServers).mockResolvedValue([{ label: 'rosita', status: 'active', tunnel_token: 'x' }])
    vi.mocked(acct.requestEnrollTicket).mockResolvedValue({
      ok: false,
      unavailable: true,
      message: "One-click isn't available on this account yet; use an enroll code",
    })
    m.fetchLocalStatus.mockResolvedValue({
      ...LOCAL_OFF,
      installed: true,
      node: { state: 'unenrolled', node_fp: 'fp-local', name: null, control: 'active', running: [] },
    })
    render(<ComputeSection />)
    await openTab('This computer')
    const sheet = await openSheet()
    fireEvent.change(within(sheet).getByLabelText('Name for this computer'), { target: { value: 'mac-1' } })
    fireEvent.click(within(sheet).getByRole('button', { name: 'Pick one of your servers' }))
    fireEvent.click(await within(sheet).findByRole('button', { name: 'rosita.k2.dev' }))
    await waitFor(() => expect(sheet.textContent).toContain("One-click isn't available on this account yet; use an enroll code"))
    expect((within(sheet).getByLabelText('Server address') as HTMLInputElement).value).toBe('https://rosita.k2.dev')
    expect(m.enableLocalNode).not.toHaveBeenCalled()
  })

  it('the web build hides This computer and never reads the local daemon', async () => {
    features.computeLocal = false
    render(<ComputeSection />)
    await openTab('Machine settings')
    await screen.findByTestId('compute-node-mini-2')
    expect(screen.queryByTestId('compute-this-computer')).toBeNull()
    expect(screen.queryByRole('switch', { name: 'Let a server run jobs on this computer' })).toBeNull()
    expect(m.fetchLocalStatus).not.toHaveBeenCalled()
  })
})

describe('job tiers (prd-compute-job-tiers-v1, 0.46.5)', () => {
  const NOW = Math.floor(Date.now() / 1000)

  it('recent jobs show the tier the daemon reports: CI, P, nothing for Normal; a lowered tier says what was asked', async () => {
    m.fetchComputeJobs.mockResolvedValue([
      { id: 'job-c', short: 'jc', node: 'mini-2', workspace: 'sales', argv: ['ci'], state: 'running', reason: null, exitCode: null, createdAt: NOW, tier: 'ci' },
      { id: 'job-p', short: 'jp', node: 'mini-2', workspace: 'sales', argv: ['p'], state: 'queued', reason: null, exitCode: null, createdAt: NOW, tier: 'priority' },
      { id: 'job-n', short: 'jn', node: 'mini-2', workspace: 'sales', argv: ['n'], state: 'queued', reason: null, exitCode: null, createdAt: NOW, tier: 'normal' },
      {
        id: 'job-d',
        short: 'jd',
        node: 'mini-2',
        workspace: 'sales',
        argv: ['d'],
        state: 'queued',
        reason: null,
        exitCode: null,
        createdAt: NOW,
        tier: 'normal',
        tierAsked: 'priority',
      },
    ])
    render(<ComputeSection />)
    await openTab('Jobs')
    const tags = await screen.findAllByTestId('compute-job-tier')
    expect(tags.map((t) => t.textContent)).toEqual(['CI', 'Priority', 'asked priority'])
    expect(tags[2].getAttribute('title')).toBe('Asked for priority')
    expect(tags[0].getAttribute('title')).toBeNull()
  })

  it('the critical-path line shows only when the daemon names a Priority holder', async () => {
    m.fetchComputeNodes.mockResolvedValue({
      nodes: [ONLINE],
      waitingCodes: [],
      controller: 'rosita.k2.dev',
      criticalPath: [{ submitter: 'k2/7f3a/builder-ptyd', workspace: 'k2', jobs: 2 }],
    })
    render(<ComputeSection />)
    await openTab('Jobs')
    const line = await screen.findByTestId('compute-critical-path')
    expect(line.textContent).toContain('k2/7f3a/builder-ptyd has Priority: 2 jobs')
    cleanup()
    m.fetchComputeNodes.mockResolvedValue({ nodes: [ONLINE], waitingCodes: [], controller: 'rosita.k2.dev', criticalPath: [] })
    render(<ComputeSection />)
    await openTab('Jobs')
    await screen.findByTestId('compute-jobs-empty')
    expect(screen.queryByTestId('compute-critical-path')).toBeNull()
  })

  it('a node card shows its queued jobs by tier, and nothing when none are queued', async () => {
    m.fetchComputeNodes.mockResolvedValue({
      nodes: [{ ...ONLINE, queueTiers: { ci: 1, priority: 0, normal: 3 } }],
      waitingCodes: [],
      controller: 'rosita.k2.dev',
    })
    render(<ComputeSection />)
    await openTab('Machine settings')
    const tiers = await screen.findByTestId('compute-node-tiers')
    expect(tiers.textContent).toBe('1 CI, 3 normal')
    cleanup()
    m.fetchComputeNodes.mockResolvedValue({
      nodes: [{ ...ONLINE, queueTiers: { ci: 0, priority: 0, normal: 0 } }],
      waitingCodes: [],
      controller: 'rosita.k2.dev',
    })
    render(<ComputeSection />)
    await openTab('Machine settings')
    await screen.findByTestId('compute-node-mini-2')
    expect(screen.queryByTestId('compute-node-tiers')).toBeNull()
  })

  it('Allow CI jobs: shows the grant’s allowCi and sends one grants/set with the current limits', async () => {
    m.fetchComputeGrants.mockResolvedValue([{ ...GRANT, allowCi: false }])
    render(<ComputeSection />)
    await openTab('Machine settings')
    const row = await screen.findByTestId('compute-grant-sales')
    const sw = within(row).getByRole('switch', { name: 'Allow CI jobs: sales' })
    expect(sw.getAttribute('aria-checked')).toBe('false')
    expect(screen.getByTestId('compute-grant-ci-help').textContent).toBe(
      'CI jobs go ahead of every queue. Give them to CI and release workspaces, not to agents doing normal work.',
    )
    fireEvent.click(sw)
    await waitFor(() => expect(m.setComputeGrant).toHaveBeenCalledTimes(1))
    expect(m.setComputeGrant).toHaveBeenCalledWith('mini-2', 'p-sales', {
      maxJobSecs: 3600,
      maxDiskGb: 20,
      maxParallel: 1,
      maxQueued: 10,
      allowCi: true,
    })
  })

  it('Allow CI jobs on shows on; turning it off sends allowCi false', async () => {
    m.fetchComputeGrants.mockResolvedValue([{ ...GRANT, allowCi: true }])
    render(<ComputeSection />)
    await openTab('Machine settings')
    const row = await screen.findByTestId('compute-grant-sales')
    const sw = within(row).getByRole('switch', { name: 'Allow CI jobs: sales' })
    expect(sw.getAttribute('aria-checked')).toBe('true')
    fireEvent.click(sw)
    await waitFor(() => expect(m.setComputeGrant).toHaveBeenCalledTimes(1))
    expect(m.setComputeGrant).toHaveBeenCalledWith('mini-2', 'p-sales', expect.objectContaining({ allowCi: false }))
  })

  it('a refused Allow CI (not the owner or an Admin) shows the daemon’s words', async () => {
    m.fetchComputeGrants.mockResolvedValue([{ ...GRANT, allowCi: false }])
    m.setComputeGrant.mockRejectedValue(
      new Error(JSON.stringify({ error: { code: 'owner_only', hint: 'only the owner or an Admin allows CI jobs' } })),
    )
    render(<ComputeSection />)
    await openTab('Machine settings')
    const row = await screen.findByTestId('compute-grant-sales')
    fireEvent.click(within(row).getByRole('switch', { name: 'Allow CI jobs: sales' }))
    const card = screen.getByTestId('compute-node-mini-2')
    await waitFor(() => expect(card.textContent).toContain('Only the server’s owner can allow CI jobs.'))
  })

  it('an older daemon (no allowCi on the grant): no CI switch and no help line', async () => {
    render(<ComputeSection />)
    await openTab('Machine settings')
    const row = await screen.findByTestId('compute-grant-sales')
    expect(within(row).queryByRole('switch')).toBeNull()
    expect(screen.queryByTestId('compute-grant-ci-help')).toBeNull()
  })
})

describe('package requests and host facts (prd-compute-self-serve-environments-v1 §12.3)', () => {
  const HOSTED: ComputeNode = {
    ...ONLINE,
    host: { line: 'Ubuntu 24.04.1 LTS · apt · x86_64', rebootRequired: true },
    rebootPending: true,
    packages: { manager: 'apt', policy: 'official, ≤ 2048 MB per request', openRequests: 1 },
  }

  it('each node shows its host line, manager, policy, open requests and the reboot badge behind Show; an empty requests card stays hidden', async () => {
    m.fetchComputeNodes.mockResolvedValue({ nodes: [HOSTED], waitingCodes: [], controller: 'rosita.k2.dev' })
    render(<ComputeSection />)
    await openTab('Machine settings')
    const card = await screen.findByTestId('compute-node-mini-2')
    fireEvent.click(within(card).getByRole('button', { name: 'Show' }))
    const pkg = within(card).getByTestId('compute-node-packages-mini-2')
    expect(pkg.textContent).toContain('Ubuntu 24.04.1 LTS · apt · x86_64')
    expect(pkg.textContent).toContain('policy official, ≤ 2048 MB per request')
    expect(within(card).getByTestId('compute-node-reboot').textContent).toBe('reboot pending')
    expect(within(card).getByTestId('compute-node-open-requests').textContent).toBe('1 open request')
    // Nothing waits: the Waiting for you card stays hidden, never an empty
    // "Nothing is waiting" line.
    expect((screen.getByTestId('compute-requests') as HTMLElement).hidden).toBe(true)
    expect(screen.queryByTestId('compute-pkg-requests')).toBeNull()
  })

  it('this machine, when it is one of the listed nodes, shows its policy and open requests beside the approved list', async () => {
    m.fetchComputeNodes.mockResolvedValue({ nodes: [HOSTED], waitingCodes: [], controller: 'rosita.k2.dev' })
    m.fetchLocalStatus.mockResolvedValue({
      ...LOCAL_OFF,
      installed: true,
      platform: 'linux',
      node: { state: 'online', name: 'mini-2', node_fp: 'fp1', controller: 'https://rosita.k2.dev', control: 'active', running: [] },
      packages: { manager: 'apt', approved: ['cmake'], installer: true },
    })
    vi.mocked(pkgApi.fetchNodePackages).mockResolvedValue({
      node: 'mini-2',
      host: null,
      hostLine: null,
      packages: {
        manager: 'apt',
        level: 'official',
        profiles: [],
        maxInstallMb: 2048,
        policy: 'official, ≤ 2048 MB per request',
        approved: ['cmake'],
        installed: [],
        indexAgeSecs: null,
        openRequests: 1,
      },
      takesRequests: true,
      owner: 'this server',
      requests: [],
      note: null,
    })
    render(<ComputeSection />)
    await openTab('This computer')
    const panel = await screen.findByTestId('compute-local-node')
    expect(panel.textContent).toContain('cmake')
    const local = await within(panel).findByTestId('compute-local-packages')
    await waitFor(() => expect(local.textContent).toContain('Package policy for mini-2: official, ≤ 2048 MB per request'))
    expect(local.textContent).toContain('1 open package request')
    expect(pkgApi.fetchNodePackages).toHaveBeenCalledWith('mini-2')
  })

  it('this machine under another server: no package summary for it', async () => {
    m.fetchComputeNodes.mockResolvedValue({ nodes: [HOSTED], waitingCodes: [], controller: 'rosita.k2.dev' })
    m.fetchLocalStatus.mockResolvedValue({
      ...LOCAL_OFF,
      installed: true,
      node: { state: 'online', name: 'mac-1', node_fp: 'fp-other', controller: 'https://other.k2.dev', control: 'active', running: [] },
      packages: { manager: 'brew', approved: [] },
    })
    render(<ComputeSection />)
    await openTab('This computer')
    const panel = await screen.findByTestId('compute-local-node')
    expect(within(panel).queryByTestId('compute-local-packages')).toBeNull()
  })
})
