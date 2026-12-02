// @vitest-environment jsdom
// The Files drawer with huge open folders: only about a screenful of rows is
// drawn, a file batch in one folder repaints only that folder's rows, the
// keys move focus past the drawn rows (scrolling them in), the search's
// matches are worked out once per listing change, and a room keeps its open
// folders and listings when the drawer closes and comes back.

import { describe, it, expect, vi, beforeAll, afterAll, beforeEach, afterEach } from 'vitest'
import { render, fireEvent, act, cleanup } from '@testing-library/react'

type Row = { name: string; path: string; isDirectory: boolean }
type FsHandler = (e: { paths?: string[] }) => void

const ROOT = '/w'
const VIEW_H = 440
let fs: Record<string, Row[]> = {}
const readDirCalls: string[] = []
const renders = new Map<string, number>()
const fsHandlers = new Set<FsHandler>()

const file = (dir: string, name: string): Row => ({ name, path: `${dir}/${name}`, isDirectory: false })
const folder = (dir: string, name: string): Row => ({ name, path: `${dir}/${name}`, isDirectory: true })
const many = (dir: string, prefix: string, n: number): Row[] =>
  Array.from({ length: n }, (_, i) => file(dir, `${prefix}${String(i).padStart(4, '0')}`))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve()) }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }))
vi.mock('@tauri-apps/api/webviewWindow', () => ({
  getCurrentWebviewWindow: () => ({ listen: () => Promise.resolve(() => {}) }),
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, _route: string, q: { path: string }) => {
    readDirCalls.push(q.path)
    return (fs[q.path] ?? []).map((e) => ({ ...e, size: 1, modifiedAt: 1 }))
  }),
  daemonCliPost: vi.fn(async () => []),
}))
const room = {
  scope: { hostKey: 'local', label: 'This computer' },
  tabs: { getState: () => ({ openFileAsTab: vi.fn(), openFileInNewTab: vi.fn() }) },
  activeProjectId: () => null,
  readOnly: false,
  localCommands: true,
}
vi.mock('@/components/Room/RoomContext', () => ({
  useRoom: () => room,
  useRoomProjects: (sel: (p: unknown[]) => unknown) => sel([]),
}))
vi.mock('@/lib/local-only-actions', () => ({
  isRemoteScope: () => false,
  mayRunLocalActions: () => false,
  roomMayRun: () => false,
}))
vi.mock('@/stores/session-events', () => ({
  onFsChanged: (_scope: unknown, fn: FsHandler) => {
    fsHandlers.add(fn)
    return () => { fsHandlers.delete(fn) }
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

// Count the search index builds (it should run once per listing change).
vi.mock('./flatTree', async (importOriginal) => {
  const m = await importOriginal<typeof import('./flatTree')>()
  return { ...m, searchMatchDirs: vi.fn(m.searchMatchDirs) }
})

import FileTree from './FileTree'
import { searchMatchDirs } from './flatTree'
import { forgetFileTrees } from './treeMemory'
import { useFileTreeStore } from '@/stores/filetree'
import { useFileSelectionStore } from '@/stores/file-selection'

const wait = (ms: number) => act(() => new Promise<void>((r) => setTimeout(r, ms)))
const rowButtons = (c: HTMLElement) => Array.from(c.querySelectorAll<HTMLButtonElement>('button[data-row-key]'))
const row = (c: HTMLElement, path: string) => c.querySelector<HTMLButtonElement>(`button[data-path="${path}"]`)
const scroller = (c: HTMLElement) => c.querySelector<HTMLElement>('[data-file-tree-scroll]')!
const focusedPath = () => (document.activeElement as HTMLElement | null)?.getAttribute('data-path')

async function batch(paths: string[]): Promise<void> {
  act(() => { for (const fn of Array.from(fsHandlers)) fn({ paths }) })
  await wait(400) // 250 ms batch window + the read
}

// jsdom has no layout: give the tree's scroller a height (a screen of rows).
beforeAll(() => {
  Object.defineProperty(HTMLElement.prototype, 'clientHeight', {
    configurable: true,
    get(this: HTMLElement) { return this.hasAttribute('data-file-tree-scroll') ? VIEW_H : 0 },
  })
})
afterAll(() => {
  delete (HTMLElement.prototype as { clientHeight?: number }).clientHeight
})

beforeEach(() => {
  forgetFileTrees()
  fs = {}
  renders.clear()
  readDirCalls.length = 0
  useFileTreeStore.setState({ searchQuery: '', showHiddenFiles: true })
  useFileSelectionStore.getState().clearSelection()
})
afterEach(() => cleanup())

describe('FileTree with a huge open folder', () => {
  it('opening a 3,000-row folder mounts about one screen of rows', async () => {
    fs[ROOT] = [folder(ROOT, 'node_modules'), file(ROOT, 'readme.md')]
    fs[`${ROOT}/node_modules`] = many(`${ROOT}/node_modules`, 'pkg', 3000)
    const { container: c } = render(<FileTree rootPath={ROOT} />)
    await wait(30)
    fireEvent.click(row(c, `${ROOT}/node_modules`)!)
    await wait(30)

    expect(c.querySelector('[data-rows]')!.getAttribute('data-rows')).toBe('3002')
    const drawn = rowButtons(c).length
    // A 440 px screen is about 20 rows; with the overscan it stays well under 60.
    expect(drawn).toBeGreaterThan(15)
    expect(drawn).toBeLessThan(60)
    expect(row(c, `${ROOT}/node_modules/pkg0005`)).not.toBeNull()
    expect(row(c, `${ROOT}/node_modules/pkg2999`)).toBeNull()
  })

  it('a file batch in one folder re-renders only rows in that folder', async () => {
    fs[ROOT] = [folder(ROOT, 'A'), folder(ROOT, 'node_modules')]
    fs[`${ROOT}/A`] = [file(`${ROOT}/A`, 'a1.ts'), file(`${ROOT}/A`, 'a2.ts')]
    fs[`${ROOT}/node_modules`] = many(`${ROOT}/node_modules`, 'pkg', 3000)
    const { container: c } = render(<FileTree rootPath={ROOT} />)
    await wait(30)
    fireEvent.click(row(c, `${ROOT}/A`)!)
    await wait(30)
    fireEvent.click(row(c, `${ROOT}/node_modules`)!)
    await wait(30)
    expect(row(c, `${ROOT}/node_modules/pkg0003`)).not.toBeNull()
    renders.clear()

    fs[`${ROOT}/A`].push(file(`${ROOT}/A`, 'a3.ts'))
    await batch([`${ROOT}/A/a3.ts`])

    expect(row(c, `${ROOT}/A/a3.ts`)).not.toBeNull()
    expect(renders.get('a3.ts')).toBeGreaterThan(0)
    const others = Array.from(renders.entries()).filter(([name]) => name !== 'a3.ts')
    expect(others).toEqual([])
  })

  it('Down and Up past the drawn rows move focus and scroll', async () => {
    fs[ROOT] = many(ROOT, 'f', 3000)
    const { container: c } = render(<FileTree rootPath={ROOT} />)
    await wait(30)
    const drawn = rowButtons(c)
    const last = drawn[drawn.length - 1]
    const lastIndex = Number(last.getAttribute('data-path')!.slice(-4))
    expect(row(c, `${ROOT}/f${String(lastIndex + 1).padStart(4, '0')}`)).toBeNull()

    act(() => last.focus())
    fireEvent.keyDown(last, { key: 'ArrowDown' })
    await wait(10)
    const next = `${ROOT}/f${String(lastIndex + 1).padStart(4, '0')}`
    expect(focusedPath()).toBe(next)
    expect(scroller(c).scrollTop).toBeGreaterThan(0)
    expect(useFileSelectionStore.getState().selectedPaths[next]).toBe(true)

    // Scroll far down: the focused row stays drawn (the drawer's keys still work).
    act(() => {
      scroller(c).scrollTop = 100 * 22.25
      scroller(c).dispatchEvent(new Event('scroll'))
    })
    await wait(50)
    expect(row(c, next)).not.toBeNull()
    expect(focusedPath()).toBe(next)

    // Up from the first row of the window scrolls back to the row above it.
    const top = rowButtons(c).find((b) => b.getAttribute('data-path') !== next)!
    const topIndex = Number(top.getAttribute('data-path')!.slice(-4))
    const above = `${ROOT}/f${String(topIndex - 1).padStart(4, '0')}`
    expect(row(c, above)).toBeNull()
    act(() => top.focus())
    const before = scroller(c).scrollTop
    fireEvent.keyDown(top, { key: 'ArrowUp' })
    await wait(10)
    expect(focusedPath()).toBe(above)
    expect(scroller(c).scrollTop).toBeLessThan(before)
  })
})

describe('FileTree search', () => {
  it('works out the matches once per listing change, not on every render', async () => {
    fs[ROOT] = [folder(ROOT, 'A'), folder(ROOT, 'node_modules')]
    fs[`${ROOT}/A`] = [file(`${ROOT}/A`, 'needle.ts'), file(`${ROOT}/A`, 'a2.ts')]
    fs[`${ROOT}/node_modules`] = many(`${ROOT}/node_modules`, 'pkg', 3000)
    const { container: c } = render(<FileTree rootPath={ROOT} />)
    await wait(30)
    fireEvent.click(row(c, `${ROOT}/A`)!)
    await wait(30)
    fireEvent.click(row(c, `${ROOT}/node_modules`)!)
    await wait(30)
    act(() => useFileTreeStore.getState().setSearchQuery('needle'))
    await wait(300)
    expect(row(c, `${ROOT}/A/needle.ts`)).not.toBeNull()
    expect(row(c, `${ROOT}/A/a2.ts`)).toBeNull()
    expect(row(c, `${ROOT}/node_modules/pkg0001`)).toBeNull()
    vi.mocked(searchMatchDirs).mockClear()

    // Closing and opening a folder re-renders the tree but changes no listing.
    fireEvent.click(row(c, `${ROOT}/A`)!)
    await wait(10)
    fireEvent.click(row(c, `${ROOT}/A`)!)
    await wait(10)
    expect(row(c, `${ROOT}/A/needle.ts`)).not.toBeNull()
    expect(vi.mocked(searchMatchDirs)).not.toHaveBeenCalled()

    // A listing that changes is worked out again, once.
    fs[`${ROOT}/A`].push(file(`${ROOT}/A`, 'needle2.ts'))
    await batch([`${ROOT}/A/needle2.ts`])
    expect(vi.mocked(searchMatchDirs)).toHaveBeenCalledTimes(1)
    expect(row(c, `${ROOT}/A/needle2.ts`)).not.toBeNull()
  })
})

describe('FileTree keeps each room for the session', () => {
  beforeEach(() => {
    fs[ROOT] = [folder(ROOT, 'A'), file(ROOT, 'readme.md')]
    fs[`${ROOT}/A`] = [file(`${ROOT}/A`, 'a1.ts')]
    fs['/v'] = [file('/v', 'other.md')]
  })

  it('closing the drawer and coming back keeps the open folders, with no new listing', async () => {
    const first = render(<FileTree rootPath={ROOT} />)
    await wait(30)
    fireEvent.click(row(first.container, `${ROOT}/A`)!)
    await wait(30)
    first.unmount()
    readDirCalls.length = 0

    const { container: c } = render(<FileTree rootPath={ROOT} />)
    expect(row(c, `${ROOT}/A/a1.ts`)).not.toBeNull()
    await wait(400)
    expect(readDirCalls).toEqual([])
  })

  it('switching rooms and back keeps the open folders, with no new listing', async () => {
    const { container: c, rerender } = render(<FileTree rootPath={ROOT} />)
    await wait(30)
    fireEvent.click(row(c, `${ROOT}/A`)!)
    await wait(30)
    rerender(<FileTree rootPath="/v" />)
    await wait(30)
    expect(row(c, '/v/other.md')).not.toBeNull()
    readDirCalls.length = 0

    rerender(<FileTree rootPath={ROOT} />)
    expect(row(c, `${ROOT}/A/a1.ts`)).not.toBeNull()
    await wait(400)
    expect(readDirCalls).toEqual([])
  })

  it('a change made while the drawer was closed shows when it comes back', async () => {
    const first = render(<FileTree rootPath={ROOT} />)
    await wait(30)
    fireEvent.click(row(first.container, `${ROOT}/A`)!)
    await wait(30)
    first.unmount()

    fs[`${ROOT}/A`].push(file(`${ROOT}/A`, 'a2.ts'))
    act(() => { for (const fn of Array.from(fsHandlers)) fn({ paths: [`${ROOT}/A/a2.ts`] }) })
    readDirCalls.length = 0

    const { container: c } = render(<FileTree rootPath={ROOT} />)
    await wait(400)
    expect(readDirCalls).toEqual([`${ROOT}/A`])
    expect(row(c, `${ROOT}/A/a2.ts`)).not.toBeNull()
  })
})
