// @vitest-environment jsdom

// Settings → Compute → Machines: join links (K2 Design's compute-pairing
// spec). The parts render daemon truth (mocked compute-api) and send the
// owner's gestures: Add machines (links, revoke, full, throttled, Admin),
// the link sheet, the line shown once, and the Waiting for you join card.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { render, screen, waitFor, fireEvent, cleanup, within, act } from '@testing-library/react'

vi.mock('./compute-api', async (importOriginal) => {
  const orig = await importOriginal<typeof import('./compute-api')>()
  return {
    ...orig,
    createJoinLink: vi.fn(),
    revokeJoinLink: vi.fn(),
    approveComputeNodes: vi.fn(),
    rejectComputeNodes: vi.fn(),
    renameComputeNode: vi.fn(),
  }
})

import * as api from './compute-api'
import type { JoinLinkListed, JoinLinkMade, JoinLinksList, PendingMachine } from './compute-api'
import { AddMachinesGroup, UnconfirmedMachines, WaitingForJoins, JOIN_CARD_ROWS, CLIPBOARD_FORGET_MS } from './ComputeJoinLinks'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { useToastStore } from '@/stores/toast'

const m = vi.mocked(api)
const NOW = Math.floor(Date.now() / 1000)

function link(over: Partial<JoinLinkListed> = {}): JoinLinkListed {
  return {
    id: 'jl-3f9a2c41d0b7',
    label: 'ci pool',
    os: null,
    uses: 20,
    used: 16,
    preApprove: false,
    home: 'private',
    createdBy: 'owner',
    createdAt: NOW - 3600,
    expiresAt: NOW + 6 * 86400 + 60,
    revokedBy: null,
    revokedAt: null,
    state: 'live',
    usesLeft: 4,
    endedAt: null,
    refused: [],
    ...over,
  }
}

function list(over: Partial<JoinLinksList> = {}): JoinLinksList {
  return {
    links: [],
    pending: [],
    unconfirmed: [],
    throttledUntil: null,
    viewer: 'owner',
    canCreate: true,
    canApprove: true,
    limits: { liveLinks: 20, pendingByLink: 50, maxUses: 100, maxExpiresSecs: 30 * 86400 },
    ...over,
  }
}

function machine(id: string, name: string, over: Partial<PendingMachine> = {}): PendingMachine {
  const { endedAt: _e, refused: _r, ...l } = link()
  return {
    id,
    name,
    askedName: null,
    fingerprint: '3f9a0011223344556677c21e',
    joinedAt: NOW - 120,
    linkId: l.id,
    linkLabel: l.label,
    link: l,
    route: 'lan',
    nodeVersion: '0.47.1',
    says: { hostname: name, os: 'linux', os_version: 'Ubuntu 24.04', arch: 'x86_64', cpus: '16', mem_mb: '32768', disk_free_gb: '220', tools_ok: '10', tools_missing: '' },
    verified: ['name', 'fingerprint', 'joinedAt', 'linkId', 'route'],
    unverified: ['says', 'nodeVersion'],
    sas: '482913',
    ...over,
  }
}

const MADE: JoinLinkMade = {
  link: link({ used: 0, usesLeft: 10, uses: 10 }),
  code: 'ABCDE-FGHJK.0123456789abcdef',
  line: "curl -fsSL --proto '=https' 'https://alex.k2.dev/cli/compute/join.sh' | sudo sh",
  server: 'alex.k2.dev',
  shownOnce: true,
  codeNote: 'The line holds no code: each machine asks for it (hidden as you paste).',
}

let confirm: ReturnType<typeof vi.fn>
let choose: ReturnType<typeof vi.fn>
let readText: ReturnType<typeof vi.fn>
let addToast: ReturnType<typeof vi.fn>
let writeText: ReturnType<typeof vi.fn>
const onChanged = vi.fn(async () => {})

beforeEach(() => {
  cleanup()
  vi.clearAllMocks()
  confirm = vi.fn(async () => true)
  choose = vi.fn(async () => 'reject')
  useConfirmDialogStore.setState({ confirm, choose } as never)
  addToast = vi.fn()
  useToastStore.setState({ addToast } as never)
  writeText = vi.fn(async () => {})
  readText = vi.fn(async () => '')
  Object.defineProperty(navigator, 'clipboard', { value: { writeText, readText }, configurable: true })
  m.revokeJoinLink.mockResolvedValue({ ok: true, link: link({ state: 'revoked' }) })
  m.createJoinLink.mockResolvedValue(MADE)
  m.approveComputeNodes.mockResolvedValue({ ok: true, approved: [], approvedIds: [], skipped: [], autoGranted: [] })
  m.rejectComputeNodes.mockResolvedValue({ ok: true, rejected: [], rejectedIds: [], skipped: [], revokedLinks: [] })
  m.renameComputeNode.mockResolvedValue({ ok: true, node: 'renamed' })
})

afterEach(() => cleanup())

function renderAdd(data: JoinLinksList | null, loadError: string | null = null): void {
  render(<AddMachinesGroup data={data} loadError={loadError} onRetry={() => {}} onChanged={onChanged} pairOne={<div data-testid="pair-one-slot" />} />)
}

// ── Add machines ─────────────────────────────────────────────────────

describe('Add machines', () => {
  it('no links yet: the empty row, Make join link, and the one-machine row last', () => {
    renderAdd(list())
    const g = screen.getByTestId('compute-add-machines')
    expect(within(g).getByRole('heading', { name: 'Add machines' })).toBeTruthy()
    expect(g.textContent).toContain('Make a join link, then paste its one line on each machine.')
    expect(screen.getByTestId('compute-links-empty').textContent).toContain('No join links yet')
    expect((screen.getByRole('button', { name: 'Make join link' }) as HTMLButtonElement).disabled).toBe(false)
    const rows = g.querySelectorAll('[data-testid]')
    expect(rows[rows.length - 1].getAttribute('data-testid')).toBe('pair-one-slot')
  })

  it('live links show uses, ends, kind and home; auto-approve is tagged and warned; ended ones say why, greyed', () => {
    renderAdd(
      list({
        links: [
          link(),
          link({ id: 'jl-burst', label: 'burst', preApprove: true, os: 'linux', uses: 5, used: 2, usesLeft: 3, expiresAt: NOW + 23 * 3600 + 60 }),
          link({ id: 'jl-mac', label: null, os: 'macos', home: 'leave' }),
          link({ id: 'jl-used', label: 'spring pool', uses: 10, used: 10, usesLeft: 0, state: 'used_up', endedAt: NOW - 600 }),
          link({ id: 'jl-rev', label: 'test rack', state: 'revoked', revokedBy: 'owner', revokedAt: NOW - 60, endedAt: NOW - 60 }),
        ],
      }),
    )
    const ci = screen.getByTestId('compute-link-jl-3f9a2c41d0b7')
    expect(ci.textContent).toContain('ci pool')
    expect(ci.textContent).toContain('4 of 20 left · ends in 6 days · home folders private')
    expect(within(ci).getByText('ends in 6 days').getAttribute('title')).toMatch(/^Ends [A-Z][a-z]{2} \d{1,2}, \d{2}:\d{2}$/)
    const burst = screen.getByTestId('compute-link-jl-burst')
    expect(burst.textContent).toContain('Auto-approve')
    expect(burst.textContent).toContain('3 of 5 left · ends in 23 hours · Linux only')
    expect(burst.textContent).toContain('Machines with this line get jobs without asking you.')
    const mac = screen.getByTestId('compute-link-jl-mac')
    expect(mac.textContent).toContain('Join link jl-mac')
    expect(mac.textContent).toContain('macOS only · home folders left as they are')
    expect(within(mac).getByRole('button', { name: 'Revoke Join link jl-mac' })).toBeTruthy()
    expect(screen.getByText('Ended')).toBeTruthy()
    const used = screen.getByTestId('compute-link-jl-used')
    expect(used.textContent).toContain('Used up: all 10 machines joined')
    expect(within(used).queryByRole('button')).toBeNull()
    expect(screen.getByTestId('compute-link-jl-rev').textContent).toMatch(/Revoked by you on [A-Z][a-z]{2} \d{1,2}/)
  })

  it('an Admin login reads its own revoke as you, and the owner’s as the owner', () => {
    renderAdd(
      list({
        viewer: 'login:ana',
        canCreate: false,
        canApprove: false,
        links: [
          link({ id: 'jl-mine', state: 'revoked', revokedBy: 'login:ana', revokedAt: NOW - 60, endedAt: NOW - 60 }),
          link({ id: 'jl-theirs', state: 'revoked', revokedBy: 'owner', revokedAt: NOW - 60, endedAt: NOW - 60 }),
        ],
      }),
    )
    expect(screen.getByTestId('compute-link-jl-mine').textContent).toMatch(/Revoked by you on /)
    expect(screen.getByTestId('compute-link-jl-theirs').textContent).toMatch(/Revoked by the owner on /)
  })

  it('turned-away notes: per reason, with a count and when', () => {
    renderAdd(
      list({
        links: [
          link({ id: 'jl-mac', label: 'mac builders', os: 'macos', refused: [{ code: 'join_link_os', count: 2, lastAt: NOW - 30 }] }),
          link({ id: 'jl-used', label: 'spring pool', state: 'used_up', uses: 10, used: 10, usesLeft: 0, endedAt: NOW - 3600, refused: [{ code: 'join_link_used_up', count: 1, lastAt: NOW - 20 * 60 }] }),
          link({ id: 'jl-exp', label: 'test rack', state: 'expired', endedAt: NOW - 7200, refused: [{ code: 'join_link_revoked', count: 3, lastAt: NOW - 5 * 60 }, { code: 'code_invalid', count: 9, lastAt: NOW - 60 }] }),
        ],
      }),
    )
    expect(screen.getByTestId('compute-link-jl-mac').textContent).toContain('Turned away 2 machines just now: they’re Linux, and this link is for macOS.')
    expect(screen.getByTestId('compute-link-jl-used').textContent).toContain('Turned away 1 machine 20 min ago: this link is used up.')
    const exp = screen.getByTestId('compute-link-jl-exp')
    expect(within(exp).getAllByTestId('compute-link-refused').map((n) => n.textContent)).toEqual(['Turned away 3 machines 5 min ago: this link had ended.'])
  })

  it('Revoke… asks first, then revokes that link by id; Cancel sends nothing', async () => {
    renderAdd(list({ links: [link()] }))
    confirm.mockResolvedValueOnce(false)
    fireEvent.click(screen.getByRole('button', { name: 'Revoke ci pool' }))
    await waitFor(() => expect(confirm).toHaveBeenCalledTimes(1))
    expect(m.revokeJoinLink).not.toHaveBeenCalled()
    fireEvent.click(screen.getByRole('button', { name: 'Revoke ci pool' }))
    await waitFor(() => expect(m.revokeJoinLink).toHaveBeenCalledWith('jl-3f9a2c41d0b7'))
    expect(confirm).toHaveBeenLastCalledWith({
      title: 'Revoke “ci pool”?',
      message: 'Its line stops working at once. Machines that already joined stay, and any still waiting for you stay on your list.',
      confirmLabel: 'Revoke',
      destructive: true,
      safeDefault: true,
    })
    await waitFor(() => expect(onChanged).toHaveBeenCalled())
  })

  it('a refused revoke says so under the row', async () => {
    m.revokeJoinLink.mockRejectedValue(new Error(JSON.stringify({ error: { code: 'owner_only', hint: 'no' } })))
    renderAdd(list({ links: [link()] }))
    fireEvent.click(screen.getByRole('button', { name: 'Revoke ci pool' }))
    const err = await within(screen.getByTestId('compute-link-jl-3f9a2c41d0b7')).findByTestId('compute-action-error')
    expect(err.textContent).toContain('Only the server’s owner can revoke a join link.')
  })

  it('20 live links: Make join link is off, and the notice says why', () => {
    const links = Array.from({ length: 20 }, (_, i) => link({ id: `jl-${i}`, label: `l${i}` }))
    renderAdd(list({ links }))
    expect((screen.getByRole('button', { name: 'Make join link' }) as HTMLButtonElement).disabled).toBe(true)
    expect(screen.getByTestId('compute-links-full').textContent).toBe('20 links are live, the most a server can have. Revoke one to make another.')
  })

  it('throttled: every join is turned away for a few minutes (a status Callout)', () => {
    renderAdd(list({ throttledUntil: NOW + 300 }))
    const c = screen.getByTestId('compute-join-throttled')
    expect(c.getAttribute('role')).toBe('status')
    expect(c.textContent).toContain('Machines can’t join for a few minutes.')
    expect(c.textContent).toContain('revoke links you’ve shared widely')
  })

  it('a throttle that has passed shows nothing', () => {
    renderAdd(list({ throttledUntil: NOW - 10 }))
    expect(screen.queryByTestId('compute-join-throttled')).toBeNull()
  })

  it('an Admin sees the links and may revoke, but makes none', () => {
    renderAdd(list({ canCreate: false, canApprove: false, links: [link()] }))
    expect(screen.queryByRole('button', { name: 'Make join link' })).toBeNull()
    expect(screen.getByTestId('compute-links-owner-only').textContent).toContain('Only the server’s owner can make join links.')
    expect(screen.getByRole('button', { name: 'Revoke ci pool' })).toBeTruthy()
  })

  it('a failed read says so, with the server’s reason', () => {
    renderAdd(null, 'connection refused')
    const e = screen.getByTestId('compute-links-error')
    expect(e.textContent).toContain('Couldn’t load your join links')
    expect(e.textContent).toContain('The server said: connection refused.')
    expect(screen.getByTestId('pair-one-slot')).toBeTruthy()
  })
})

// ── The link sheet ───────────────────────────────────────────────────

function openSheet(): HTMLElement {
  renderAdd(list())
  fireEvent.click(screen.getByRole('button', { name: 'Make join link' }))
  return screen.getByTestId('compute-join-sheet')
}

describe('the link sheet', () => {
  it('opens with focus in Name and the defaults', () => {
    const sheet = openSheet()
    expect(within(sheet).getByRole('heading', { name: 'Make a join link' })).toBeTruthy()
    expect(document.activeElement).toBe(within(sheet).getByLabelText('Name'))
    expect((within(sheet).getByLabelText('Machines it can add') as HTMLInputElement).value).toBe('10')
    expect(within(sheet).getByRole('button', { name: 'Ends after' }).textContent).toContain('7 days')
    expect(within(sheet).getByRole('radio', { name: 'Any' }).getAttribute('aria-checked')).toBe('true')
    expect((within(sheet).getByRole('radio', { name: /Make them private/ }) as HTMLInputElement).checked).toBe(true)
    expect(within(sheet).getByRole('switch', { name: 'Approve machines automatically' }).getAttribute('aria-checked')).toBe('false')
    expect(within(sheet).queryByTestId('compute-link-auto-warning')).toBeNull()
    expect(within(sheet).queryByLabelText('Machines approved automatically, at most')).toBeNull()
  })

  it('posts what was set: the label trimmed, no os for Any, private homes, no auto-approve', async () => {
    const sheet = openSheet()
    fireEvent.change(within(sheet).getByLabelText('Name'), { target: { value: '  ci pool  ' } })
    fireEvent.click(within(sheet).getByRole('button', { name: 'Make link' }))
    await waitFor(() => expect(m.createJoinLink).toHaveBeenCalledTimes(1))
    expect(m.createJoinLink).toHaveBeenCalledWith({ uses: 10, expires: '7d', label: 'ci pool', home: 'private', preApprove: false })
  })

  it('Linux, leave homes, auto-approve: the warning shows and the post carries them', async () => {
    const sheet = openSheet()
    fireEvent.change(within(sheet).getByLabelText('Machines it can add'), { target: { value: '3' } })
    fireEvent.click(within(sheet).getByRole('radio', { name: 'Linux' }))
    fireEvent.click(within(sheet).getByRole('radio', { name: 'Leave them as they are' }))
    fireEvent.click(within(sheet).getByRole('switch', { name: 'Approve machines automatically' }))
    const warn = within(sheet).getByTestId('compute-link-auto-warning')
    expect(warn.textContent).toContain('Anyone with this line and its code can add a machine that receives jobs sent to it, their code and their secrets.')
    expect(within(sheet).getByText(/Until you confirm each one, it runs only jobs sent to it by name/)).toBeTruthy()
    expect(within(sheet).getByTestId('compute-join-kind-hint').textContent).toContain('by what the machine says it runs')
    expect(warn.parentElement?.getAttribute('role')).toBe('status')
    fireEvent.click(within(sheet).getByRole('button', { name: 'Make link' }))
    await waitFor(() => expect(m.createJoinLink).toHaveBeenCalledWith({ uses: 3, expires: '7d', os: 'linux', home: 'leave', preApprove: true }))
  })

  it('auto-approve cap: off by default; on, it posts autoApproveMax and stays within the uses', async () => {
    const sheet = openSheet()
    fireEvent.change(within(sheet).getByLabelText('Machines it can add'), { target: { value: '5' } })
    fireEvent.click(within(sheet).getByRole('switch', { name: 'Approve machines automatically' }))
    const cap = within(sheet).getByLabelText('Machines approved automatically, at most') as HTMLInputElement
    expect(cap.disabled).toBe(true)
    fireEvent.click(within(sheet).getByRole('checkbox', { name: 'Only the first' }))
    expect(cap.disabled).toBe(false)
    fireEvent.change(cap, { target: { value: '6' } })
    expect(cap.getAttribute('aria-invalid')).toBe('true')
    expect(within(sheet).getByText('Use a number from 1 to 5.')).toBeTruthy()
    fireEvent.click(within(sheet).getByRole('button', { name: 'Make link' }))
    expect(m.createJoinLink).not.toHaveBeenCalled()
    fireEvent.change(cap, { target: { value: '2' } })
    fireEvent.click(within(sheet).getByRole('button', { name: 'Make link' }))
    await waitFor(() => expect(m.createJoinLink).toHaveBeenCalledWith({ uses: 5, expires: '7d', home: 'private', preApprove: true, autoApproveMax: 2 }))
  })

  it('a capped auto-approve link says how many it approves', () => {
    renderAdd(list({ links: [link({ id: 'jl-cap', preApprove: true, autoApproveMax: 2, autoApproved: 1 })] }))
    expect(screen.getByTestId('compute-link-jl-cap').textContent).toContain('The first 2 machines with this line get jobs without asking you (1 so far); the rest wait for you.')
  })

  it('uses outside 1–100: marked invalid, the hint says so, nothing is posted', () => {
    const sheet = openSheet()
    const uses = within(sheet).getByLabelText('Machines it can add')
    fireEvent.change(uses, { target: { value: '101' } })
    expect(uses.getAttribute('aria-invalid')).toBe('true')
    expect(within(sheet).getByTestId('compute-join-uses-hint').textContent).toBe('Use a number from 1 to 100.')
    fireEvent.click(within(sheet).getByRole('button', { name: 'Make link' }))
    expect(m.createJoinLink).not.toHaveBeenCalled()
    fireEvent.change(uses, { target: { value: '0' } })
    expect(uses.getAttribute('aria-invalid')).toBe('true')
  })

  it('no answer from the server: nothing made, the sheet stays with what was typed', async () => {
    m.createJoinLink.mockRejectedValue(new TypeError('Failed to fetch'))
    const sheet = openSheet()
    fireEvent.change(within(sheet).getByLabelText('Name'), { target: { value: 'ci pool' } })
    fireEvent.click(within(sheet).getByRole('button', { name: 'Make link' }))
    const err = await within(sheet).findByTestId('compute-action-error')
    expect(err.getAttribute('role')).toBe('alert')
    expect(err.textContent).toContain('Couldn’t make the link: this server isn’t answering.')
    expect(err.textContent).toContain('Nothing was made. Try again once it’s back.')
    expect((within(sheet).getByLabelText('Name') as HTMLInputElement).value).toBe('ci pool')
    expect(screen.queryByTestId('compute-join-made')).toBeNull()
  })

  it('a create that races past 20 live links says so', async () => {
    m.createJoinLink.mockRejectedValue(new Error(JSON.stringify({ error: { code: 'join_links_full', hint: 'too many' } })))
    const sheet = openSheet()
    fireEvent.click(within(sheet).getByRole('button', { name: 'Make link' }))
    const err = await within(sheet).findByTestId('compute-action-error')
    expect(err.textContent).toContain('20 links are live, the most a server can have.')
    expect(err.textContent).toContain('Revoke one you no longer need, then try again.')
  })

  it('owner_only from a stale window goes through the owner words', async () => {
    m.createJoinLink.mockRejectedValue(new Error(JSON.stringify({ error: { code: 'owner_only', hint: 'x' } })))
    const sheet = openSheet()
    fireEvent.click(within(sheet).getByRole('button', { name: 'Make link' }))
    expect((await within(sheet).findByTestId('compute-action-error')).textContent).toContain('Only the server’s owner can make a join link.')
  })

  it('Cancel closes without asking and focus returns to Make join link', async () => {
    const sheet = openSheet()
    fireEvent.click(within(sheet).getByRole('button', { name: 'Cancel' }))
    await waitFor(() => expect(screen.queryByTestId('compute-join-sheet')).toBeNull())
    expect(confirm).not.toHaveBeenCalled()
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Make join link' })))
  })
})

// ── The line, shown once ─────────────────────────────────────────────

async function makeLine(): Promise<HTMLElement> {
  const sheet = openSheet()
  fireEvent.click(within(sheet).getByRole('button', { name: 'Make link' }))
  return screen.findByTestId('compute-join-made')
}

describe('the line, shown once', () => {
  it('shows the line once, with Copy focused, the OS line and the key note', async () => {
    const made = await makeLine()
    expect(within(made).getByRole('heading', { name: 'Join link for “ci pool”' })).toBeTruthy()
    const copy = within(made).getByRole('button', { name: 'Copy the join line' })
    await waitFor(() => expect(document.activeElement).toBe(copy))
    expect(within(made).getByTestId('compute-join-line').textContent).toContain(MADE.line)
    expect(within(made).getByTestId('compute-join-line').textContent).not.toContain(MADE.code.slice(0, 5))
    // The code is in the page exactly once (its own box), never in a title.
    expect(within(made).getByTestId('compute-join-code').textContent).toContain(MADE.code)
    expect(document.body.innerHTML.split(MADE.code).length - 1).toBe(1)
    expect(within(made).getByTestId('compute-join-code-status').textContent).toContain('The line holds no code')
    expect(document.body.querySelector(`[title*="${MADE.code.slice(0, 5)}"]`)).toBeNull()
    expect(within(made).getByTestId('compute-join-copy-status').textContent).toContain(
      'Works on Linux and on Macs with Apple silicon. Windows machines and Intel Macs can’t join yet.',
    )
    const note = within(made).getByTestId('compute-join-key-note')
    expect(note.textContent).toContain('Shown only this once')
    expect(note.textContent).toContain('up to 10 machines. Each one waits for your approval.')
    expect(onChanged).toHaveBeenCalled()
  })

  it('Copy: the button says ✓ Copied, the line says so, and Done closes without asking', async () => {
    const made = await makeLine()
    fireEvent.click(within(made).getByRole('button', { name: 'Copy the join line' }))
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(MADE.line))
    expect((await within(made).findByRole('button', { name: 'Copy the join line' })).textContent).toBe('✓ Copied')
    expect(within(made).getByTestId('compute-join-copy-status').textContent).toContain('Copied. Paste it on each machine.')
    fireEvent.click(within(made).getByRole('button', { name: 'Copy the join code' }))
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(MADE.code))
    expect((await within(made).findByTestId('compute-join-code-status')).textContent).toContain('it leaves the clipboard in a minute')
    fireEvent.click(within(made).getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(screen.queryByTestId('compute-join-made')).toBeNull())
    expect(confirm).not.toHaveBeenCalled()
  })

  it('a failed copy says Couldn’t copy and selects the line for the person', async () => {
    writeText.mockRejectedValue(new Error('denied'))
    const made = await makeLine()
    fireEvent.click(within(made).getByRole('button', { name: 'Copy the join line' }))
    await within(made).findByText('Couldn’t copy')
    expect(within(made).getByTestId('compute-join-copy-status').textContent).toMatch(/Couldn’t copy\. The line is selected: press (⌘C|Ctrl\+C) to copy it\./)
    expect(window.getSelection()?.toString()).toBe(MADE.line)
  })

  it('closing before a copy asks; Go back keeps the sheet with focus on Copy', async () => {
    confirm.mockResolvedValueOnce(false)
    const made = await makeLine()
    fireEvent.click(within(made).getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(confirm).toHaveBeenCalledWith({
      title: 'Close without copying the code?',
      message: 'The code won’t be shown again. To add machines later, you’d revoke this link and make a new one.',
      confirmLabel: 'Close',
      cancelLabel: 'Go back',
      safeDefault: true,
    }))
    expect(screen.getByTestId('compute-join-made')).toBeTruthy()
    await waitFor(() => expect(document.activeElement).toBe(within(made).getByRole('button', { name: 'Copy the join line' })))
    fireEvent.click(within(made).getByRole('button', { name: 'Done' }))
    await waitFor(() => expect(screen.queryByTestId('compute-join-made')).toBeNull())
  })

  it('What the machine shows opens a sample without the code', async () => {
    const made = await makeLine()
    const toggle = within(made).getByRole('button', { name: 'What the machine shows' })
    expect(toggle.getAttribute('aria-expanded')).toBe('false')
    fireEvent.click(toggle)
    expect(toggle.getAttribute('aria-expanded')).toBe('true')
    const sample = within(made).getByTestId('compute-join-sample').textContent ?? ''
    expect(sample).toContain(`$ ${MADE.line}`)
    expect(sample).toContain('Join code (from the Compute page; it stays hidden as you paste):')
    expect(sample).toContain('Joined alex.k2.dev as build-01 (waiting for the owner’s approval)')
    expect(sample).not.toContain('FGHJK')
  })

  it('an auto-approve link: the key note is tagged and says jobs come at once', async () => {
    m.createJoinLink.mockResolvedValue({ ...MADE, link: { ...MADE.link, preApprove: true, label: null } })
    const made = await makeLine()
    expect(within(made).getByRole('heading', { name: 'Your join link' })).toBeTruthy()
    const note = within(made).getByTestId('compute-join-key-note')
    expect(note.textContent).toContain('Auto-approve')
    expect(note.textContent).toContain('Anyone with it can add a machine that runs jobs sent to it at once')
    expect(note.textContent).toContain('Each one is limited until you confirm it.')
  })

  it('a copied code leaves the clipboard after a minute, unless something else was copied since', async () => {
    const made = await makeLine()
    vi.useFakeTimers()
    try {
      readText.mockResolvedValue(MADE.code)
      fireEvent.click(within(made).getByRole('button', { name: 'Copy the join code' }))
      await act(async () => {})
      expect(writeText).toHaveBeenCalledWith(MADE.code)
      expect(writeText).not.toHaveBeenCalledWith('')
      await act(async () => {
        vi.advanceTimersByTime(CLIPBOARD_FORGET_MS)
      })
      expect(writeText).toHaveBeenLastCalledWith('')
      // Something else on the clipboard: left alone.
      writeText.mockClear()
      readText.mockResolvedValue('the person copied this since')
      fireEvent.click(within(made).getByRole('button', { name: 'Copy the join code' }))
      await act(async () => {
        vi.advanceTimersByTime(CLIPBOARD_FORGET_MS)
      })
      expect(writeText).not.toHaveBeenCalledWith('')
    } finally {
      vi.useRealTimers()
    }
  })
})

// ── Waiting for you ──────────────────────────────────────────────────

const onApproved = vi.fn()

function renderWaiting(data: JoinLinksList): ReturnType<typeof render> {
  return render(<WaitingForJoins data={data} onChanged={onChanged} onApproved={onApproved} />)
}

const THREE = [
  machine('n-1', 'build-01', { joinedAt: NOW - 120 }),
  machine('n-2', 'build-02', { joinedAt: NOW - 60, route: 'relay', says: { os: 'linux', os_version: 'Ubuntu 24.04', arch: 'aarch64', cpus: '8', mem_mb: '16384', disk_free_gb: '90', tools_ok: '7', tools_missing: 'cmake,cargo,rustc' } }),
  machine('n-3', 'build-03', { joinedAt: NOW - 30, askedName: 'build', says: { hostname: 'rack7.lan', os: 'linux', arch: 'x86_64' } }),
]

describe('Waiting for you: the join card', () => {
  it('nothing waiting: no group', () => {
    renderWaiting(list())
    expect(screen.queryByTestId('compute-join-waiting')).toBeNull()
  })

  it('one card per link: the count, the link facts, what the server saw and what each machine says', () => {
    renderWaiting(list({ pending: THREE }))
    const card = screen.getByRole('group', { name: '3 machines want to join, via ci pool' })
    expect(card.textContent).toContain('via “ci pool” · 4 of 20 left · ends in 6 days')
    const r1 = within(card).getByTestId('compute-join-row-build-01')
    expect(within(r1).getByTestId('compute-join-seen').textContent).toBe('joined 2 minutes ago · LAN · key 3f9a…c21e · code 482 913')
    expect(within(r1).getByText('3f9a…c21e').getAttribute('title')).toBe('3f9a0011223344556677c21e')
    expect(within(r1).getByTestId('compute-join-says').textContent).toBe('Ubuntu 24.04 · x86-64 · 16 CPUs · 32 GB RAM · 220 GB free · job runner 0.47.1')
    expect(within(r1).getByTestId('compute-join-tools').textContent).toBe('All 10 build tools found')
    const r2 = within(card).getByTestId('compute-join-row-build-02')
    expect(within(r2).getByTestId('compute-join-seen').textContent).toContain('Relay')
    expect(within(r2).getByTestId('compute-join-says').textContent).toContain('Arm')
    expect(within(r2).getByTestId('compute-join-tools').textContent).toBe('Missing cmake, cargo and rustc')
    const r3 = within(card).getByTestId('compute-join-row-build-03')
    expect(r3.textContent).toContain('build was taken')
    // The name the server made, next to the hostname the machine reported.
    expect(within(r3).getByTestId('compute-join-host').textContent).toBe('from hostname rack7.lan')
    expect(within(r3).getByTestId('compute-join-says').textContent).not.toContain('rack7')
    expect(within(r1).queryByTestId('compute-join-host')).toBeNull()
    // Newest arrival first.
    expect(within(card).getAllByTestId(/^compute-join-row-/).map((r) => r.getAttribute('data-testid'))).toEqual([
      'compute-join-row-build-03',
      'compute-join-row-build-02',
      'compute-join-row-build-01',
    ])
    // The row's facts describe its checkbox.
    const pick = within(r1).getByRole('checkbox', { name: 'Pick build-01' })
    const described = (pick.getAttribute('aria-describedby') ?? '').split(' ').map((id) => document.getElementById(id)?.textContent)
    expect(described[0]).toContain('LAN')
    expect(described[1]).toContain('Ubuntu 24.04')
    expect(card.textContent).toContain('marks what a machine reports about itself.')
  })

  it('Approve all sends exactly the ids the card shows', async () => {
    m.approveComputeNodes.mockResolvedValue({ ok: true, approved: ['build-03', 'build-02', 'build-01'], approvedIds: ['n-3', 'n-2', 'n-1'], skipped: [], autoGranted: [] })
    renderWaiting(list({ pending: THREE }))
    fireEvent.click(screen.getByRole('button', { name: 'Approve all (3)' }))
    await waitFor(() => expect(m.approveComputeNodes).toHaveBeenCalledTimes(1))
    expect(m.approveComputeNodes.mock.calls[0][0]).toEqual(['n-3', 'n-2', 'n-1'])
    await waitFor(() => expect(onApproved).toHaveBeenCalledWith(['build-03', 'build-02', 'build-01']))
    expect(addToast).not.toHaveBeenCalled()
  })

  it('Approve all sends the card’s machines, not a machine of another link', async () => {
    const other = machine('n-x', 'other-01', { linkId: 'jl-other', linkLabel: 'other', link: { ...link(), id: 'jl-other', label: 'other' } })
    renderWaiting(list({ pending: [...THREE, other] }))
    const card = screen.getByRole('group', { name: '3 machines want to join, via ci pool' })
    fireEvent.click(within(card).getByRole('button', { name: 'Approve all (3)' }))
    await waitFor(() => expect(m.approveComputeNodes).toHaveBeenCalledWith(['n-3', 'n-2', 'n-1']))
    expect(screen.getByRole('group', { name: '1 machine wants to join, via other' })).toBeTruthy()
  })

  it('picking two: Approve 2 sends those, Clear unpicks; the header box goes mixed', async () => {
    renderWaiting(list({ pending: THREE }))
    fireEvent.click(screen.getByRole('checkbox', { name: 'Pick build-01' }))
    fireEvent.click(screen.getByRole('checkbox', { name: 'Pick build-03' }))
    expect((screen.getByRole('checkbox', { name: 'Pick every machine' }) as HTMLInputElement).indeterminate).toBe(true)
    expect(screen.getByRole('button', { name: 'Reject 2…' })).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Clear' }))
    expect(screen.getByRole('button', { name: 'Approve all (3)' })).toBeTruthy()
    fireEvent.click(screen.getByRole('checkbox', { name: 'Pick build-01' }))
    fireEvent.click(screen.getByRole('checkbox', { name: 'Pick build-03' }))
    fireEvent.click(screen.getByRole('button', { name: 'Approve 2' }))
    await waitFor(() => expect(m.approveComputeNodes).toHaveBeenCalledWith(['n-3', 'n-1']))
  })

  it('pick every machine picks all, then none', () => {
    renderWaiting(list({ pending: THREE }))
    const all = screen.getByRole('checkbox', { name: 'Pick every machine' }) as HTMLInputElement
    fireEvent.click(all)
    expect(screen.getByRole('button', { name: 'Approve 3' })).toBeTruthy()
    fireEvent.click(all)
    expect(screen.getByRole('button', { name: 'Approve all (3)' })).toBeTruthy()
  })

  it('a skipped machine gets a warn toast naming it', async () => {
    m.approveComputeNodes.mockResolvedValue({
      ok: true,
      approved: ['build-03', 'build-02'],
      approvedIds: ['n-3', 'n-2'],
      skipped: [{ id: 'n-1', name: 'build-01', node: 'build-01', reason: 'removed', why: 'build-01 is removed already' }],
      autoGranted: [],
    })
    renderWaiting(list({ pending: THREE }))
    fireEvent.click(screen.getByRole('button', { name: 'Approve all (3)' }))
    await waitFor(() =>
      expect(addToast).toHaveBeenCalledWith('build-03 and build-02 are approved. build-01 wasn’t: it was removed after you opened the card.', 'warning'),
    )
  })

  it('a refused approve says so on the card', async () => {
    m.approveComputeNodes.mockRejectedValue(new Error(JSON.stringify({ error: { code: 'owner_only', hint: 'x' } })))
    renderWaiting(list({ pending: THREE }))
    fireEvent.click(screen.getByRole('button', { name: 'Approve all (3)' }))
    expect((await screen.findByTestId('compute-action-error')).textContent).toContain('Only the server’s owner can approve a machine.')
  })

  it('Reject… asks first (one machine), then rejects it; Cancel sends nothing', async () => {
    renderWaiting(list({ pending: THREE }))
    choose.mockResolvedValueOnce(null)
    fireEvent.click(screen.getByRole('button', { name: 'Reject build-01' }))
    await waitFor(() => expect(choose).toHaveBeenCalledWith({
      title: 'Reject build-01?',
      message: 'It’s removed from this server and gets no jobs. The use it took from “ci pool” isn’t given back.',
      choices: [
        { id: 'reject', label: 'Reject', hint: 'The link keeps working for other machines.' },
        { id: 'reject-revoke', label: 'Reject and turn off the link', hint: 'If the line and code got out: no other machine can join with them.' },
      ],
    }))
    expect(m.rejectComputeNodes).not.toHaveBeenCalled()
    fireEvent.click(screen.getByRole('button', { name: 'Reject build-01' }))
    await waitFor(() => expect(m.rejectComputeNodes).toHaveBeenCalledWith(['n-1'], false))
  })

  it('Reject and turn off the link sends revokeLink', async () => {
    renderWaiting(list({ pending: THREE }))
    choose.mockResolvedValueOnce('reject-revoke')
    fireEvent.click(screen.getByRole('button', { name: 'Reject build-01' }))
    await waitFor(() => expect(m.rejectComputeNodes).toHaveBeenCalledWith(['n-1'], true))
  })

  it('Reject 2… names both', async () => {
    renderWaiting(list({ pending: THREE }))
    fireEvent.click(screen.getByRole('checkbox', { name: 'Pick build-01' }))
    fireEvent.click(screen.getByRole('checkbox', { name: 'Pick build-02' }))
    fireEvent.click(screen.getByRole('button', { name: 'Reject 2…' }))
    await waitFor(() => expect(m.rejectComputeNodes).toHaveBeenCalledWith(['n-2', 'n-1'], false))
    expect(choose.mock.calls[0][0]).toMatchObject({
      title: 'Reject 2 machines?',
      message: 'build-02 and build-01 are removed from this server and get no jobs. The uses they took from “ci pool” aren’t given back.',
    })
  })

  it('Rename: the owner picks the name before approving; the server checks it', async () => {
    renderWaiting(list({ pending: [machine('n-9', 'alexs-macbook-pro', { says: { hostname: 'Alexs-MacBook_Pro.local' } })] }))
    const row = screen.getByTestId('compute-join-row-alexs-macbook-pro')
    expect(within(row).getByTestId('compute-join-host').textContent).toBe('from hostname Alexs-MacBook_Pro.local')
    fireEvent.click(within(row).getByRole('button', { name: 'Rename alexs-macbook-pro' }))
    const input = within(row).getByRole('textbox', { name: 'New name for alexs-macbook-pro' }) as HTMLInputElement
    expect(input.value).toBe('alexs-macbook-pro')
    // A name the server won't take is caught here, nothing sent.
    fireEvent.change(input, { target: { value: '-bad name' } })
    fireEvent.click(within(row).getByRole('button', { name: 'Save' }))
    expect(within(row).getByTestId('compute-join-rename-error').textContent).toContain('1 to 32 of a–z, 0–9 and -')
    expect(m.renameComputeNode).not.toHaveBeenCalled()
    fireEvent.change(input, { target: { value: 'Alex-MBP' } })
    expect(input.value).toBe('alex-mbp')
    fireEvent.click(within(row).getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(m.renameComputeNode).toHaveBeenCalledWith('n-9', 'alex-mbp'))
    await waitFor(() => expect(onChanged).toHaveBeenCalled())
  })

  it('Rename to a taken name says so and keeps the editor', async () => {
    m.renameComputeNode.mockRejectedValueOnce(new Error(JSON.stringify({ error: { code: 'name_taken', message: "'mini' is taken" } })))
    renderWaiting(list({ pending: [machine('n-9', 'mini-2')] }))
    const row = screen.getByTestId('compute-join-row-mini-2')
    fireEvent.click(within(row).getByRole('button', { name: 'Rename mini-2' }))
    fireEvent.change(within(row).getByRole('textbox', { name: 'New name for mini-2' }), { target: { value: 'mini' } })
    fireEvent.click(within(row).getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(within(row).getByTestId('compute-join-rename-error').textContent).toBe('mini is taken by another machine.'))
    expect(within(row).getByRole('textbox', { name: 'New name for mini-2' })).toBeTruthy()
  })

  it('an Admin: no ticks, no Approve, a note; Reject… stays', () => {
    renderWaiting(list({ pending: THREE, canCreate: false, canApprove: false }))
    expect(screen.queryAllByRole('checkbox')).toHaveLength(0)
    expect(screen.queryByRole('button', { name: /^Approve/ })).toBeNull()
    expect(screen.getByTestId('compute-join-owner-only').textContent).toBe('Only the server’s owner approves. You can reject a machine you don’t know.')
    expect(screen.getByRole('button', { name: 'Reject build-01' })).toBeTruthy()
  })

  it('over 8 machines: 8 rows, then Show n more', () => {
    const many = Array.from({ length: 11 }, (_, i) => machine(`n-${i}`, `m-${i}`, { joinedAt: NOW - 100 + i }))
    renderWaiting(list({ pending: many }))
    expect(screen.getAllByTestId(/^compute-join-row-/)).toHaveLength(JOIN_CARD_ROWS)
    fireEvent.click(screen.getByRole('button', { name: 'Show 3 more' }))
    expect(screen.getAllByTestId(/^compute-join-row-/)).toHaveLength(11)
    expect(screen.getByRole('button', { name: 'Approve all (11)' })).toBeTruthy()
  })

  it('at 50 waiting the header says new machines are turned away', () => {
    const many = Array.from({ length: 50 }, (_, i) => machine(`n-${i}`, `m-${i}`))
    renderWaiting(list({ pending: many }))
    expect(screen.getByTestId('compute-join-pending-full').textContent).toContain('That’s as many as can wait.')
  })

  it('a machine that arrives after the card drew is tagged New until a decision', async () => {
    const { rerender } = renderWaiting(list({ pending: THREE.slice(0, 2) }))
    expect(screen.queryByText('New')).toBeNull()
    rerender(<WaitingForJoins data={list({ pending: THREE })} onChanged={onChanged} onApproved={onApproved} />)
    expect(within(screen.getByTestId('compute-join-row-build-03')).getByText('New')).toBeTruthy()
    expect(screen.getByRole('group', { name: '3 machines want to join, via ci pool' })).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Reject build-01' }))
    await waitFor(() => expect(m.rejectComputeNodes).toHaveBeenCalled())
    await act(async () => {})
    expect(screen.queryByText('New')).toBeNull()
  })
})

// ── Limited until you confirm ────────────────────────────────────────

describe('limited until you confirm', () => {
  it('lists machines a pre-approved link let in, with the limits, and Confirm approves exactly that one', async () => {
    const u = [machine('n-7', 'rack-07')]
    render(<UnconfirmedMachines data={list({ unconfirmed: u, unconfirmedNote: 'Added by a pre-approved link: it runs jobs sent to it by name.' })} onChanged={onChanged} />)
    const g = screen.getByTestId('compute-join-unconfirmed')
    expect(g.textContent).toContain('Limited until you confirm')
    expect(g.textContent).toContain('Added by a pre-approved link: it runs jobs sent to it by name.')
    fireEvent.click(within(g).getByRole('button', { name: 'Confirm rack-07' }))
    await waitFor(() => expect(m.approveComputeNodes).toHaveBeenCalledWith(['n-7']))
    expect(onChanged).toHaveBeenCalled()
  })

  it('an Admin sees them but can’t confirm; nothing shows when there are none', () => {
    const { unmount } = render(<UnconfirmedMachines data={list({ unconfirmed: [machine('n-7', 'rack-07')], canApprove: false })} onChanged={onChanged} />)
    expect(screen.queryByRole('button', { name: 'Confirm rack-07' })).toBeNull()
    expect(screen.getByText('The owner confirms')).toBeTruthy()
    unmount()
    render(<UnconfirmedMachines data={list()} onChanged={onChanged} />)
    expect(screen.queryByTestId('compute-join-unconfirmed')).toBeNull()
  })
})
