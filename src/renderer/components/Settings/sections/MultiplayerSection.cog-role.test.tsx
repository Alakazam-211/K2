// @vitest-environment jsdom
// Settings → Cores → Multiplayer inside the cog, for your role on the picked
// server (the Settings split): Save every change immediately is the Owner's.
// Without the cog's role (its own tests, the profile panel) it shows.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render, screen, waitFor } from '@testing-library/react'

const h = vi.hoisted(() => ({
  cores: {
    ok: true,
    canChange: true,
    later: [],
    cores: [
      {
        id: 'markdown',
        name: 'Markdown core',
        status: 'beta',
        description: 'Markdown core description.',
        view: 'live',
        on: false,
        open: { files: 0, participants: 0, paths: [] },
        lastChange: null,
      },
    ],
    saves: { saveEveryChangeImmediately: false, canChange: true, running: 'grouped', restartNeeded: false, os: 'macos' },
  },
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    if (route !== 'docs/cores') throw new Error(`unexpected GET ${route}`)
    return h.cores
  }),
  daemonCliPost: vi.fn(async () => ({})),
}))
vi.mock('@/stores/session-events', async (orig) => ({
  ...(await orig<typeof import('@/stores/session-events')>()),
  onDocCoresChanged: () => () => undefined,
}))

import { MultiplayerSection, SAVE_IMMEDIATELY_NAME } from './MultiplayerSection'
import { CogRoleContext } from '../settings-cog-part'
import { COG_ROLE_OFF, type CogRole } from '../settings-role-filter'

async function mount(cog: CogRole | null): Promise<void> {
  const page = <MultiplayerSection />
  render(cog ? <CogRoleContext.Provider value={cog}>{page}</CogRoleContext.Provider> : page)
  await waitFor(() => expect(document.querySelector('[data-settings-id="multiplayer.markdown"]')).not.toBeNull())
}

const savesShown = (): boolean => screen.queryByRole('switch', { name: SAVE_IMMEDIATELY_NAME }) !== null

afterEach(() => cleanup())

describe('Settings → Multiplayer in the cog, by role', () => {
  it('without the cog, or with the switch off, Save every change immediately shows (as today)', async () => {
    for (const cog of [null, COG_ROLE_OFF]) {
      await mount(cog)
      expect(savesShown()).toBe(true)
      cleanup()
    }
  })

  it("is the Owner's: an Admin doesn't see it, an Owner does", async () => {
    await mount({ on: true, role: 'admin', settled: true })
    expect(savesShown()).toBe(false)
    expect(screen.queryByTestId('multiplayer-saves')).toBeNull()
    cleanup()
    await mount({ on: true, role: 'owner', settled: true })
    expect(savesShown()).toBe(true)
  })
})
