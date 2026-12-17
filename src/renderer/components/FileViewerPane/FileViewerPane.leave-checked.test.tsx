// @vitest-environment jsdom
//
// Closing a file tab with unsaved edits, the new editor switches off (the
// default): the leave write must be the checked one. A file deleted, renamed
// or replaced outside K2 after it was read is refused by the daemon (409
// file_missing / file_changed), never written over or recreated; the edit is
// kept on this computer as a draft, and a toast says so with a way to copy it.
//
// Before this, the old viewer's leave write was a plain fs/write-file with
// no `expect`: the daemon recreated a deleted or renamed file and overwrote a
// replaced one, with no word.

import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react'
import { DaemonHttpError } from '@/lib/daemon-http-error'

const daemonCliGet = vi.hoisted(() => vi.fn())
const daemonCliPost = vi.hoisted(() => vi.fn())
const copied = vi.hoisted(() => vi.fn())
vi.mock('@/lib/daemon-cli', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/daemon-cli')>()
  return {
    ...actual,
    daemonCliGet: (...args: unknown[]) => daemonCliGet(...args),
    daemonCliPost: (...args: unknown[]) => daemonCliPost(...args),
  }
})
vi.mock('@/components/common/chat-copy', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/components/common/chat-copy')>()
  return { ...actual, copyToClipboard: async (t: string) => copied(t) }
})
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async () => null),
}))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
// CodeMirror doesn't type in jsdom: a textarea stands in.
vi.mock('./CodeEditor', () => ({
  getLanguageName: () => 'Plain Text',
  CodeEditor: (props: { code: string; readOnly?: boolean; onChange?: (c: string) => void }) => (
    <textarea
      data-testid="fake-editor"
      value={props.code}
      readOnly={props.readOnly}
      onChange={(e) => props.onChange?.(e.target.value)}
    />
  ),
}))

import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { useTabsStore } from '@/stores/tabs'
import { useToastStore } from '@/stores/toast'
import { getDraft, resetDraftsForTests } from '@/lib/editor/save-model/drafts'
import { sha256Hex } from '@/lib/editor/save-model/write'
import { readEditorPreview } from '@/lib/editor/preview-switch'
import { FileViewerPane } from './FileViewerPane'
import { LEAVE_KEPT_COPY_LABEL, leaveKeptMessage } from './textLock'
import type { Item, PaneGroup, Tab } from '@/stores/tabs'

const FILE = '/ws/notes.txt'
const READ = 'line one\n'
const EDITED = 'line one\nmy unsaved line\n'

const conflict = (code: string, current?: object): DaemonHttpError =>
  new DaemonHttpError('conflict', 409, code, null, { error: 'conflict', code, ...(current ? { current } : {}) })

function writes(): unknown[][] {
  return daemonCliPost.mock.calls.filter(([, route]) => route === 'fs/write-file')
}

function seedTab(): void {
  const item: Item = { id: 'p', type: 'file-viewer', data: { filePath: FILE }, pinned: false }
  const pg: PaneGroup = { id: 'pg', items: [item], activeItemIndex: 0 }
  const tab: Tab = { id: 't', title: 't', mosaicTree: pg.id, paneGroups: new Map([[pg.id, pg]]) }
  useTabsStore.setState({ tabs: [tab], activeTabId: 't', splitCount: 1, extraGroups: [], activeGroupIndex: 0 })
}

/** Open FILE (read as READ), type EDITED, and return the view. The file then
 *  changes outside K2 with no Refresh: the poll is off while edited, so the
 *  pane never re-reads it. */
async function openAndEdit() {
  seedTab()
  daemonCliGet.mockImplementation(async (_scope: unknown, route: string) => {
    if (route === 'fs/read-file') return { content: READ }
    throw new Error(`unexpected route ${route}`)
  })
  const view = renderInPrimaryRoom(<FileViewerPane filePath={FILE} paneId="p" paneGroupId="pg" tabId="t" />)
  const editor = (await screen.findByTestId('fake-editor')) as HTMLTextAreaElement
  expect(editor.value).toBe(READ)
  fireEvent.change(editor, { target: { value: EDITED } })
  await screen.findByText('Modified')
  return view
}

beforeEach(() => {
  globalThis.indexedDB = new IDBFactory()
  resetDraftsForTests()
  window.localStorage.clear()
  daemonCliGet.mockReset()
  daemonCliPost.mockReset()
  copied.mockReset()
  useToastStore.setState({ toasts: [] })
})

afterEach(() => {
  cleanup()
  useTabsStore.setState({ tabs: [], activeTabId: null, splitCount: 1, extraGroups: [], activeGroupIndex: 0 })
})

describe('closing an edited tab (new editor switches off): the leave write is checked', () => {
  it('the new editor switches are off here (the default)', () => {
    expect(readEditorPreview('markdown')).toBe(false)
    expect(readEditorPreview('code')).toBe(false)
  })

  it.each([
    ['deleted outside K2', conflict('file_missing')],
    ['renamed outside K2 (missing at the old name)', conflict('file_missing')],
    ['replaced by another program', conflict('file_changed', { sha256: 'f'.repeat(64), content: 'their version\n' })],
  ])('%s: refused, never written without the check, edit kept and the person told', async (_label, refusal) => {
    daemonCliPost.mockImplementation(async (_s: unknown, route: string) => {
      if (route === 'fs/write-file') throw refusal
      return { success: true }
    })
    const view = await openAndEdit()
    view.unmount()

    // One write, carrying `expect` = the hash of the text last read.
    await waitFor(() => expect(writes()).toHaveLength(1))
    expect(writes()[0][2]).toEqual({ path: FILE, content: EDITED, expect: await sha256Hex(READ) })
    // Never retried as an unchecked write.
    await waitFor(() => expect(useToastStore.getState().toasts).toHaveLength(1))
    expect(writes()).toHaveLength(1)
    expect(writes().every(([, , body]) => typeof (body as { expect?: unknown }).expect === 'string')).toBe(true)

    // The edit is kept on this computer.
    await waitFor(async () => expect(await getDraft('local', FILE)).toMatchObject({ text: EDITED, base: READ }))

    // A plain message, and a way to get the edit back.
    const toast = useToastStore.getState().toasts[0]
    expect(toast.message).toBe(leaveKeptMessage('notes.txt', null))
    expect(toast.message).toContain("changed or was removed outside")
    expect(toast.message).toContain("your edit wasn't written")
    expect(toast.message).toContain('kept on this computer')
    expect(toast.action?.label).toBe(LEAVE_KEPT_COPY_LABEL)
    toast.action!.onClick()
    await waitFor(() => expect(copied).toHaveBeenCalledWith(EDITED))
  })

  it('an unchanged file: the checked write lands, no draft, no message', async () => {
    daemonCliPost.mockImplementation(async () => ({ success: true }))
    const view = await openAndEdit()
    view.unmount()
    await waitFor(() => expect(writes()).toHaveLength(1))
    expect(writes()[0][2]).toEqual({ path: FILE, content: EDITED, expect: await sha256Hex(READ) })
    await new Promise((r) => setTimeout(r, 20))
    expect(useToastStore.getState().toasts).toEqual([])
    expect(await getDraft('local', FILE)).toBeNull()
  })

  it('a failed write (not a disk check): nothing else is tried, the edit is kept, and the message says why', async () => {
    daemonCliPost.mockImplementation(async (_s: unknown, route: string) => {
      if (route === 'fs/write-file') throw new Error('No space left on device (os error 28)')
      return { success: true }
    })
    const errSpy = vi.spyOn(console, 'error').mockImplementation(() => undefined)
    const view = await openAndEdit()
    view.unmount()
    await waitFor(() => expect(useToastStore.getState().toasts).toHaveLength(1))
    expect(writes()).toHaveLength(1)
    expect(useToastStore.getState().toasts[0].message).toBe(leaveKeptMessage('notes.txt', 'the drive is full'))
    await waitFor(async () => expect(await getDraft('local', FILE)).toMatchObject({ text: EDITED }))
    errSpy.mockRestore()
  })
})
