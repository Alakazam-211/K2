// @vitest-environment jsdom
// homes-sync-v1: the plain note on Home, only when sync has a real problem.

import { describe, it, expect, afterEach, vi } from 'vitest'
import { render, screen, cleanup, act, fireEvent } from '@testing-library/react'

const h = vi.hoisted(() => ({ openSettings: vi.fn() }))
vi.mock('@/stores/settings', () => ({
  useSettingsStore: { getState: () => ({ openSettings: h.openSettings }) },
}))

import { HomesSyncNote, homesSyncNoteView } from './HomesSyncNote'
import { INITIAL_STATUS, useHomesSyncStatus, type HomesSyncStatus } from '@/lib/homes-sync/runner'
import { PRODUCT_NAME } from '@/lib/brand'

function st(patch: Partial<HomesSyncStatus>): HomesSyncStatus {
  return { ...INITIAL_STATUS, ...patch }
}

const note = (): HTMLElement | null => document.querySelector('[data-homes-sync-note]')

describe('HomesSyncNote', () => {
  afterEach(() => {
    cleanup()
    h.openSettings.mockClear()
    useHomesSyncStatus.setState({ ...INITIAL_STATUS })
  })

  it('says nothing while sync is fine, working, off or not offered', () => {
    for (const phase of ['synced', 'syncing', 'off', 'unsupported', 'offline'] as const) {
      expect(homesSyncNoteView(st({ phase }))).toBeNull()
    }
    // Waiting changes while in step or syncing are normal: they go soon.
    expect(homesSyncNoteView(st({ phase: 'synced', pending: 2 }))).toBeNull()
    expect(homesSyncNoteView(st({ phase: 'syncing', pending: 2 }))).toBeNull()
    render(<HomesSyncNote />)
    act(() => useHomesSyncStatus.setState(st({ phase: 'synced' })))
    expect(note()).toBeNull()
  })

  it('warns when sync stopped, with the reason on its own line', () => {
    expect(homesSyncNoteView(st({ phase: 'error', error: 'This computer isn’t registered for Home sync yet' }))).toEqual({
      tone: 'warn',
      text: 'Home isn’t syncing.',
      detail: 'This computer isn’t registered for Home sync yet',
    })
    expect(homesSyncNoteView(st({ phase: 'error' }))).toEqual({ tone: 'warn', text: 'Home isn’t syncing.', detail: null })
    render(<HomesSyncNote />)
    act(() => useHomesSyncStatus.setState(st({ phase: 'error', error: 'Your groups couldn’t be read on this computer' })))
    expect(note()?.getAttribute('data-homes-sync-note')).toBe('warn')
    expect(note()?.textContent).toContain('Home isn’t syncing.')
    expect(note()?.querySelector('[data-homes-sync-note-detail]')?.textContent).toBe('Your groups couldn’t be read on this computer')
  })

  it('warns when this computer was removed, never naming a server', () => {
    const v = homesSyncNoteView(st({ phase: 'removed' }))
    expect(v).toEqual({ tone: 'warn', text: 'Home isn’t syncing: this computer was removed from Home sync.', detail: null })
    render(<HomesSyncNote />)
    act(() => useHomesSyncStatus.setState(st({ phase: 'removed' })))
    expect(note()?.getAttribute('data-homes-sync-note')).toBe('warn')
    expect(note()?.textContent).not.toContain('This computer was removed from Home sync on')
  })

  it('quietly counts changes waiting while the server can’t be reached', () => {
    expect(homesSyncNoteView(st({ phase: 'offline', pending: 1 }))?.text).toBe('1 change waiting to sync.')
    expect(homesSyncNoteView(st({ phase: 'offline', pending: 3 }))).toEqual({ tone: 'quiet', text: '3 changes waiting to sync.', detail: null })
    render(<HomesSyncNote />)
    act(() => useHomesSyncStatus.setState(st({ phase: 'offline', pending: 3 })))
    expect(note()?.getAttribute('data-homes-sync-note')).toBe('quiet')
    expect(note()?.textContent).toContain('3 changes waiting to sync.')
  })

  it('quietly says when people or channels stay on this computer', () => {
    expect(homesSyncNoteView(st({ phase: 'synced', localOnly: 2 }))).toEqual({
      tone: 'quiet',
      text: '2 people and channels not synced yet.',
      detail: `Your home server needs ${PRODUCT_NAME} 0.46.13 or later.`,
    })
    expect(homesSyncNoteView(st({ phase: 'synced', localOnly: 1 }))?.text).toBe('1 person or channel not synced yet.')
  })

  it('"Open sync settings" opens Settings at Home Sync', () => {
    useHomesSyncStatus.setState(st({ phase: 'removed' }))
    render(<HomesSyncNote />)
    fireEvent.click(screen.getByRole('button', { name: 'Open sync settings' }))
    expect(h.openSettings).toHaveBeenCalledTimes(1)
    expect(h.openSettings).toHaveBeenCalledWith('homes-sync')
  })
})
