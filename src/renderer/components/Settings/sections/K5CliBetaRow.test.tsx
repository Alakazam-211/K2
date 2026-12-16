// @vitest-environment jsdom

// The owner's k5 switch (`GET`/`POST /cli/k5-cli`), in its two faces:
// - brand k2: Settings → General → Advanced → Early features, "New k5
//   command (Beta)", off by default;
// - brand k5: one plain Advanced row, "Use the old k2 shell script", the
//   same switch the other way round (on = the script), no Beta anywhere.
// Each reads `GET /cli/k5-cli` on the focused server; a click posts exactly
// `{"on": <bool>}` to the same route and shows what the daemon answers.
// Anyone but the owner (the route refuses them), and a server from before
// the switch, sees nothing.

import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

const h = vi.hoisted(() => ({
  answer: null as unknown,
  getError: null as Error | null,
  postError: null as Error | null,
  postAnswer: null as unknown,
  gets: [] as string[],
  posts: [] as Array<{ route: string; body: unknown }>,
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))

vi.mock('@/lib/daemon-cli', async (orig) => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    ...(await orig<typeof import('@/lib/daemon-cli')>()),
    daemonCliGet: primaryOnly(async (route: string) => {
      h.gets.push(route)
      if (h.getError) throw h.getError
      return h.answer
    }),
    daemonCliPost: primaryOnly(async (route: string, body: unknown) => {
      h.posts.push({ route, body })
      if (h.postError) throw h.postError
      return h.postAnswer
    }),
  }
})

import { DaemonHttpError } from '@/lib/daemon-http-error'
import { primaryScope } from '@/kessel/server-scope'
import {
  K5_CLI_IS_DEFAULT,
  K5_CLI_LABEL,
  k5CliFaceFor,
  K5CliBetaRow,
  k5CliStatusLine,
  readK5CliState,
  SHELL_SCRIPT_LABEL,
  SHELL_SCRIPT_LINE,
  ShellScriptRow,
} from './K5CliBetaRow'
import { BRAND_ID, CLI_NAME } from '@/lib/brand'
import { GENERAL_MANIFEST } from './GeneralSection'
import { searchManifest } from '../searchManifest'

const sw = (): HTMLButtonElement => screen.getByRole('switch', { name: K5_CLI_LABEL }) as HTMLButtonElement
const scriptSw = (): HTMLButtonElement => screen.getByRole('switch', { name: SHELL_SCRIPT_LABEL }) as HTMLButtonElement

beforeEach(() => {
  h.answer = { on: false }
  h.getError = null
  h.postError = null
  h.postAnswer = null
  h.gets = []
  h.posts = []
})
afterEach(cleanup)

describe('New k5 command (Beta)', () => {
  it('shows the server value, off by default, read from k5-cli', async () => {
    render(<K5CliBetaRow scope={primaryScope()} />)
    await waitFor(() => expect(sw().getAttribute('aria-checked')).toBe('false'))
    expect(h.gets).toEqual(['k5-cli'])
    expect(screen.getByTestId('k5-cli-card').textContent).toContain('Early features')
    expect(screen.getByTestId('k5-cli-card').textContent).toContain('Off by default')
    expect(screen.getByTestId('k5-cli-card').textContent).toContain('Not on Windows yet.')
  })

  it('posts {on} to k5-cli and shows what the daemon answers', async () => {
    h.postAnswer = { on: true, runs: 'binary', note: null, links: [] }
    render(<K5CliBetaRow scope={primaryScope()} />)
    await waitFor(() => expect(sw().getAttribute('aria-checked')).toBe('false'))
    fireEvent.click(sw())
    await waitFor(() => expect(sw().getAttribute('aria-checked')).toBe('true'))
    expect(h.posts).toEqual([{ route: 'k5-cli', body: { on: true } }])
    expect(screen.getByTestId('k5-cli-status').textContent).toContain('run the k5 program')

    h.postAnswer = { on: false, runs: 'script', note: null, links: [] }
    fireEvent.click(sw())
    await waitFor(() => expect(sw().getAttribute('aria-checked')).toBe('false'))
    expect(h.posts[1]).toEqual({ route: 'k5-cli', body: { on: false } })
    expect(screen.queryByTestId('k5-cli-status')).toBeNull()
  })

  it('on, but the links still run the script: says why', async () => {
    h.answer = { on: true, runs: 'script', note: 'this release has no k5 program' }
    render(<K5CliBetaRow scope={primaryScope()} />)
    await waitFor(() => expect(sw().getAttribute('aria-checked')).toBe('true'))
    expect(screen.getByTestId('k5-cli-status').textContent).toBe(
      `The ${CLI_NAME} command still runs the shell script: this release has no k5 program.`,
    )
  })

  it('a refused flip keeps the old value and says so', async () => {
    h.postError = new DaemonHttpError('save the setting: disk full', 500, null)
    render(<K5CliBetaRow scope={primaryScope()} />)
    await waitFor(() => expect(sw().getAttribute('aria-checked')).toBe('false'))
    fireEvent.click(sw())
    await waitFor(() => expect(screen.getByText('Couldn’t turn the new k5 command on.')).toBeTruthy())
    expect(sw().getAttribute('aria-checked')).toBe('false')
  })

  it('no card for anyone the route refuses, or a server from before it', async () => {
    for (const err of [new DaemonHttpError('Only the owner of this server turns the new k5 command on or off.', 403, 'owner_only'), new DaemonHttpError('route not found', 404, null)]) {
      h.getError = err
      const { container } = render(<K5CliBetaRow scope={primaryScope()} />)
      await waitFor(() => expect(h.gets.length).toBeGreaterThan(0))
      await Promise.resolve()
      expect(container.innerHTML).toBe('')
      expect(screen.queryByRole('switch', { name: K5_CLI_LABEL })).toBeNull()
      cleanup()
      h.gets = []
    }
  })

  // A server whose build has no shell script (a partner's, cli.no_bash)
  // answers {on: true, fixed: true}: there is nothing to turn on or off.
  it('no card for a server whose switch is fixed (no shell script)', async () => {
    h.answer = { on: true, runs: 'binary', fixed: true }
    const { container } = render(<K5CliBetaRow scope={primaryScope()} />)
    await waitFor(() => expect(h.gets).toEqual(['k5-cli']))
    await Promise.resolve()
    expect(container.innerHTML).toBe('')
  })

  it('which face each brand shows: the Beta switch in k2, the shell script in k5, none in any other', () => {
    expect(k5CliFaceFor('k2')).toBe('beta')
    expect(k5CliFaceFor('k5')).toBe('script')
    for (const b of ['xy', 'k5-preview', 'acme']) expect(k5CliFaceFor(b), b).toBeNull()
  })

  it('reads the answer strictly', () => {
    expect(readK5CliState({ on: true, runs: 'binary' })).toEqual({ on: true, runs: 'binary', note: null })
    expect(readK5CliState({ on: true, runs: 'binary', fixed: true }).fixed).toBe(true)
    expect('fixed' in readK5CliState({ on: true, fixed: false })).toBe(false)
    expect(() => readK5CliState({})).toThrow()
    expect(() => readK5CliState({ on: 'yes' })).toThrow()
    expect(() => readK5CliState(null)).toThrow()
    expect(k5CliStatusLine({ on: false })).toBeNull()
    expect(k5CliStatusLine({ on: false, runs: 'script', note: 'the setting is off' })).toBeNull()
  })

  it.runIf(!K5_CLI_IS_DEFAULT)('brand k2: is found by searching for k5, as a Beta setting on the Advanced tab', () => {
    const hits = searchManifest(GENERAL_MANIFEST, 'k5').map((e) => e.id)
    expect(hits).toContain('general.k5-cli-beta')
    const e = GENERAL_MANIFEST.find((x) => x.id === 'general.k5-cli-beta')
    expect(e?.beta).toBe(true)
    expect(e?.group).toBe('Advanced')
    expect(e?.description).toContain('Off by default.')
    expect(e?.description).toContain('Not on Windows yet.')
  })
})

describe('Use the old k2 shell script (brand k5)', () => {
  it('shows the k5 switch the other way round: k5 on, the script off', async () => {
    h.answer = { on: true, runs: 'binary', note: null }
    const { container } = render(<ShellScriptRow scope={primaryScope()} />)
    await waitFor(() => expect(scriptSw().getAttribute('aria-checked')).toBe('false'))
    expect(h.gets).toEqual(['k5-cli'])
    const row = screen.getByTestId('shell-script-row')
    expect(row.getAttribute('data-settings-id')).toBe('general.shell-script')
    expect(row.textContent).toContain(SHELL_SCRIPT_LINE)
    expect(row.textContent).toContain('Off by default')
    // A plain row: no card of its own, no Beta, no "Early features", and no
    // line saying what the default already says.
    expect(screen.queryByTestId('k5-cli-card')).toBeNull()
    expect(container.textContent).not.toMatch(/beta|early features/i)
    expect(screen.queryByTestId('k5-cli-status')).toBeNull()
  })

  it('on posts {on: false} (the script), off posts {on: true} (the k5 program)', async () => {
    h.answer = { on: true, runs: 'binary', note: null }
    h.postAnswer = { on: false, runs: 'script', note: null, links: [] }
    render(<ShellScriptRow scope={primaryScope()} />)
    await waitFor(() => expect(scriptSw().getAttribute('aria-checked')).toBe('false'))
    fireEvent.click(scriptSw())
    await waitFor(() => expect(scriptSw().getAttribute('aria-checked')).toBe('true'))
    expect(h.posts).toEqual([{ route: 'k5-cli', body: { on: false } }])
    expect(screen.getByText('On. The commands run the shell script.')).toBeTruthy()

    h.postAnswer = { on: true, runs: 'binary', note: null, links: [] }
    fireEvent.click(scriptSw())
    await waitFor(() => expect(scriptSw().getAttribute('aria-checked')).toBe('false'))
    expect(h.posts[1]).toEqual({ route: 'k5-cli', body: { on: true } })
  })

  it('says why the commands still run the script while the k5 program is asked for', async () => {
    h.answer = { on: true, runs: 'script', note: 'this release has no k5 program' }
    render(<ShellScriptRow scope={primaryScope()} />)
    await waitFor(() => expect(scriptSw().getAttribute('aria-checked')).toBe('false'))
    expect(screen.getByTestId('k5-cli-status').textContent).toMatch(/command still runs the shell script: this release has no k5 program\.$/)
    expect(k5CliStatusLine({ on: true, runs: 'binary' }, true)).toBeNull()
    expect(k5CliStatusLine({ on: false, runs: 'script', note: null }, true)).toBeNull()
  })

  it('back on the k5 program where the server still runs the script: the note never says it runs the k5 program', async () => {
    h.answer = { on: false, runs: 'script', note: null }
    h.postAnswer = { on: true, runs: 'script', note: 'this release has no k5 program', links: [] }
    render(<ShellScriptRow scope={primaryScope()} />)
    await waitFor(() => expect(scriptSw().getAttribute('aria-checked')).toBe('true'))
    fireEvent.click(scriptSw())
    await waitFor(() => expect(scriptSw().getAttribute('aria-checked')).toBe('false'))
    expect(screen.queryByText('Off. The commands run the k5 program.')).toBeNull()
    expect(screen.getByText('Off.')).toBeTruthy()
    expect(screen.getByTestId('k5-cli-status').textContent).toMatch(/still runs the shell script: this release has no k5 program\.$/)
  })

  it('a refused flip keeps the old value and says so', async () => {
    h.answer = { on: true, runs: 'binary', note: null }
    h.postError = new DaemonHttpError('save the setting: disk full', 500, null)
    render(<ShellScriptRow scope={primaryScope()} />)
    await waitFor(() => expect(scriptSw().getAttribute('aria-checked')).toBe('false'))
    fireEvent.click(scriptSw())
    await waitFor(() => expect(screen.getByText('Couldn’t switch to the shell script.')).toBeTruthy())
    expect(scriptSw().getAttribute('aria-checked')).toBe('false')
  })

  it('nothing for anyone the route refuses, an older server, or a build with no shell script', async () => {
    for (const setup of [
      () => (h.getError = new DaemonHttpError('Only the owner of this server turns the new k5 command on or off.', 403, 'owner_only')),
      () => (h.getError = new DaemonHttpError('route not found', 404, null)),
      () => (h.answer = { on: true, runs: 'binary', fixed: true }),
    ]) {
      setup()
      const { container } = render(<ShellScriptRow scope={primaryScope()} />)
      await waitFor(() => expect(h.gets.length).toBeGreaterThan(0))
      await Promise.resolve()
      expect(container.innerHTML).toBe('')
      cleanup()
      h.gets = []
      h.getError = null
    }
  })

  it.runIf(BRAND_ID === 'k5')('brand k5: search finds the shell script row on Advanced, never a Beta k5 setting', () => {
    expect(K5_CLI_IS_DEFAULT).toBe(true)
    const hits = searchManifest(GENERAL_MANIFEST, 'script').map((e) => e.id)
    expect(hits).toContain('general.shell-script')
    expect(searchManifest(GENERAL_MANIFEST, 'k2').map((e) => e.id)).toContain('general.shell-script')
    const e = GENERAL_MANIFEST.find((x) => x.id === 'general.shell-script')
    expect(e?.group).toBe('Advanced')
    expect(e?.beta).toBeFalsy()
    expect(GENERAL_MANIFEST.find((x) => x.id === 'general.k5-cli-beta')).toBeUndefined()
    expect(GENERAL_MANIFEST.find((x) => x.id === 'general.cli-version')).toBeUndefined()
    for (const x of GENERAL_MANIFEST) {
      expect(`${x.label} ${x.description ?? ''} ${(x.keywords ?? []).join(' ')}`, x.id).not.toMatch(/new k5 command|k5 command \(beta\)/i)
    }
  })

  it.runIf(BRAND_ID === 'k2')('brand k2: no shell script row in search; the Beta switch and the command card stay', () => {
    expect(K5_CLI_IS_DEFAULT).toBe(false)
    expect(GENERAL_MANIFEST.find((x) => x.id === 'general.shell-script')).toBeUndefined()
    expect(GENERAL_MANIFEST.find((x) => x.id === 'general.k5-cli-beta')?.beta).toBe(true)
    expect(GENERAL_MANIFEST.find((x) => x.id === 'general.cli-version')).toBeTruthy()
  })
})
