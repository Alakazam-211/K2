// @vitest-environment jsdom
// The Files drawer stays still while agents write files: a file batch that
// changes no listing repaints nothing, a change in one folder repaints only
// that folder's rows, and the search box re-asks the server only when the
// query changes or a listing really changed.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { render, fireEvent, act, cleanup } from '@testing-library/react'

type Row = { name: string; path: string; isDirectory: boolean }

const ROOT = '/w'
let fs: Record<string, Row[]> = {}
let mtime = 1
const readDirCalls: string[] = []
const searchCalls: string[] = []
const renders = new Map<string, number>()
let treeRenders = 0 // FileTree calls useRoom once per render; rows never do
let fsChanged: ((e: { paths?: string[] }) => void) | null = null

const file = (dir: string, name: string): Row => ({ name, path: `${dir}/${name}`, isDirectory: false })
const folder = (dir: string, name: string): Row => ({ name, path: `${dir}/${name}`, isDirectory: true })

function walk(dir: string, q: string, out: Row[]): void {
  for (const e of fs[dir] ?? []) {
    if (e.name.toLowerCase().includes(q)) out.push(e)
    if (e.isDirectory) walk(e.path, q, out)
  }
}

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve()) }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }))
vi.mock('@tauri-apps/api/webviewWindow', () => ({
  getCurrentWebviewWindow: () => ({ listen: () => Promise.resolve(() => {}) }),
}))
vi.mock('@/lib/daemon-cli', () => ({
  // Fresh objects on every read, and a new mtime: like a real listing
  // after an agent rewrote a file in place.
  daemonCliGet: vi.fn(async (_scope: unknown, _route: string, q: { path: string }) => {
    readDirCalls.push(q.path)
    return (fs[q.path] ?? []).map((e) => ({ ...e, size: 1, modifiedAt: mtime++ }))
  }),
  daemonCliPost: vi.fn(async (_scope: unknown, route: string, body: { query?: string }) => {
    if (route !== 'fs/search-tree') return {}
    searchCalls.push(body.query ?? '')
    const out: Row[] = []
    walk(ROOT, (body.query ?? '').toLowerCase(), out)
    return out
  }),
}))
const room = {
  scope: { hostKey: 'local', label: 'This computer' },
  tabs: { getState: () => ({ openFileAsTab: vi.fn(), openFileInNewTab: vi.fn() }) },
  activeProjectId: () => null,
  readOnly: false,
  localCommands: true,
}
vi.mock('@/components/Room/RoomContext', () => ({
  useRoom: () => { treeRenders++; return room },
  useRoomProjects: (sel: (p: unknown[]) => unknown) => sel([]),
}))
vi.mock('@/lib/local-only-actions', () => ({
  isRemoteScope: () => false,
  mayRunLocalActions: () => false,
  roomMayRun: () => false,
}))
vi.mock('@/stores/session-events', () => ({
  onFsChanged: (_scope: unknown, fn: (e: { paths?: string[] }) => void) => {
    fsChanged = fn
    return () => { fsChanged = null }
  },
  onWorkspaceResourcesChanged: () => () => {},
}))
vi.mock('@/components/Projects/projects-api', () => ({
  fetchWorkspaceResources: vi.fn(async () => []),
  addWorkspaceResource: vi.fn(),
  removeWorkspaceResource: vi.fn(),
}))
vi.mock('@/lib/seti-file-icons', () => ({ SetiFileIcon: () => null }))
// One render of a row = one render of its name.
vi.mock('./MiddleEllipsisName', () => ({
  MiddleEllipsisName: ({ name }: { name: string }) => {
    renders.set(name, (renders.get(name) ?? 0) + 1)
    return <span>{name}</span>
  },
}))

import FileTree from './FileTree'
import { forgetFileTrees } from './treeMemory'
import { useFileTreeStore } from '@/stores/filetree'
import { useFileSelectionStore } from '@/stores/file-selection'

const wait = (ms: number) => act(() => new Promise<void>((r) => setTimeout(r, ms)))
const totalRenders = () => Array.from(renders.values()).reduce((a, b) => a + b, 0)
const row = (c: HTMLElement, path: string) => c.querySelector(`button[data-path="${path}"]`)

async function batch(paths: string[]): Promise<void> {
  act(() => fsChanged?.({ paths }))
  await wait(400) // 250 ms batch window + the read
}

async function mountWithFolders(open: string[]): Promise<HTMLElement> {
  const { container } = render(<FileTree rootPath={ROOT} />)
  await wait(30)
  for (const p of open) {
    fireEvent.click(row(container, p)!)
    await wait(30)
  }
  renders.clear()
  treeRenders = 0
  readDirCalls.length = 0
  searchCalls.length = 0
  return container
}

beforeEach(() => {
  // Each test starts a fresh session (the drawer keeps rooms for one).
  forgetFileTrees()
  fs = {
    [ROOT]: [folder(ROOT, 'A'), folder(ROOT, 'B'), file(ROOT, 'readme.md')],
    [`${ROOT}/A`]: [file(`${ROOT}/A`, 'a1.ts'), file(`${ROOT}/A`, 'a2.ts')],
    [`${ROOT}/B`]: [file(`${ROOT}/B`, 'b1.ts'), file(`${ROOT}/B`, 'b2.ts')],
  }
  renders.clear()
  readDirCalls.length = 0
  searchCalls.length = 0
  useFileTreeStore.setState({ searchQuery: '', showHiddenFiles: true })
  useFileSelectionStore.getState().clearSelection()
})

afterEach(() => cleanup())

describe('FileTree while files change', () => {
  it('a file batch that changes no listing re-renders neither the tree nor a row', async () => {
    const c = await mountWithFolders([`${ROOT}/A`, `${ROOT}/B`])
    expect(row(c, `${ROOT}/A/a1.ts`)).not.toBeNull()

    await batch([`${ROOT}/A/a1.ts`, `${ROOT}/B/b2.ts`])

    expect(readDirCalls).toEqual(expect.arrayContaining([`${ROOT}/A`, `${ROOT}/B`]))
    expect(treeRenders).toBe(0)
    expect(totalRenders()).toBe(0)
  })

  it('a new file in folder A re-renders no row in folder B', async () => {
    const c = await mountWithFolders([`${ROOT}/A`, `${ROOT}/B`])
    fs[`${ROOT}/A`].push(file(`${ROOT}/A`, 'a3.ts'))

    await batch([`${ROOT}/A/a3.ts`])

    expect(row(c, `${ROOT}/A/a3.ts`)).not.toBeNull()
    expect(renders.get('a3.ts')).toBeGreaterThan(0)
    expect(renders.get('b1.ts') ?? 0).toBe(0)
    expect(renders.get('b2.ts') ?? 0).toBe(0)
    expect(renders.get('readme.md') ?? 0).toBe(0)
    expect(renders.get('a1.ts') ?? 0).toBe(0)
  })

  it('selecting a row re-renders that row, not the tree', async () => {
    const c = await mountWithFolders([`${ROOT}/A`, `${ROOT}/B`])
    fireEvent.click(row(c, `${ROOT}/B/b1.ts`)!)
    await wait(10)
    expect(renders.get('b1.ts')).toBeGreaterThan(0)
    expect(renders.get('a1.ts') ?? 0).toBe(0)
    expect(renders.get('readme.md') ?? 0).toBe(0)
  })
})

describe('FileTree search while files change', () => {
  it('asks once per query: folder loads and file batches do not re-ask', async () => {
    const c = await mountWithFolders([])
    act(() => useFileTreeStore.getState().setSearchQuery('1'))
    await wait(400)
    // The search loaded A and B to show a1.ts and b1.ts; that alone must
    // not fire a second search.
    expect(searchCalls).toEqual(['1'])
    expect(row(c, `${ROOT}/A/a1.ts`)).not.toBeNull()

    await batch([`${ROOT}/A/a1.ts`])
    await wait(1000)
    await wait(400)
    expect(searchCalls).toEqual(['1'])

    act(() => useFileTreeStore.getState().setSearchQuery('2'))
    await wait(300)
    expect(searchCalls).toEqual(['1', '2'])
  })

  it('finds a file that appears in a new folder under the searched root', async () => {
    const c = await mountWithFolders([])
    act(() => useFileTreeStore.getState().setSearchQuery('zz'))
    await wait(300)
    expect(searchCalls).toEqual(['zz'])

    fs[ROOT].push(folder(ROOT, 'C'))
    fs[`${ROOT}/C`] = [file(`${ROOT}/C`, 'zz.ts')]
    await batch([`${ROOT}/C`, `${ROOT}/C/zz.ts`])
    // The re-search waits up to a second, then the 180 ms search debounce.
    // Two waits: React flushes the update queued inside each act at its end.
    await wait(1000)
    await wait(400)

    expect(searchCalls).toEqual(['zz', 'zz'])
    expect(row(c, `${ROOT}/C/zz.ts`)).not.toBeNull()
  })
})
