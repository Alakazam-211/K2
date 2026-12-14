// @vitest-environment jsdom
// The empty box at the end of #root (index.tsx). Whatever opens in #root
// after the app's own box, and is then #root's last child, costs WebKit a
// restyle of the whole app. This mounts the window's real tree (index.tsx),
// with a stand-in for the app behind the gate that draws the real palette,
// menu, question and toast in the app's order, and Settings' cover.
import { afterAll, beforeAll, expect, it, vi } from 'vitest'
import { act, waitFor } from '@testing-library/react'

vi.mock('./globals.css', () => ({}))
vi.mock('./boot-stores', () => ({ bootStores: () => {} }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: async () => undefined, listen: async () => () => undefined }))
vi.mock('./lib/renderer-heartbeat', () => ({ installRendererHeartbeat: () => {} }))
vi.mock('./lib/k5-k2-import-apply', () => ({ SWITCH_UNFINISHED_TEXT: '', switchUnfinished: async () => false }))
vi.mock('./lib/k5-first/entry', () => ({ firstScreenWaiting: async () => false, K5FirstScreenLazy: null }))
vi.mock('./lib/k5-bridge/entry', () => ({ bridgeBootStatus: async () => null, K5BridgeScreenLazy: null, K5BridgeHostLazy: null }))
vi.mock('./components/ConnectionGate', async () => {
  const { useSettingsStore } = await import('./stores/settings')
  const { default: CommandPalette } = await import('./components/CommandPalette/CommandPalette')
  const { default: ContextMenu } = await import('./components/ContextMenu/ContextMenu')
  const { default: ConfirmDialog } = await import('./components/ConfirmDialog/ConfirmDialog')
  const { default: Toast } = await import('./components/Toast/Toast')
  return {
    ConnectionGate: () => {
      const settingsOpen = useSettingsStore((s) => s.settingsOpen)
      return (
        <>
          <div data-app="" style={settingsOpen ? { display: 'none' } : undefined} />
          {settingsOpen && <div data-settings-cover="" className="fixed inset-0" />}
          <CommandPalette />
          <ContextMenu />
          <ConfirmDialog />
          <Toast />
        </>
      )
    },
  }
})

import { useCommandPaletteStore } from './stores/command-palette'
import { useConfirmDialogStore } from './stores/confirm-dialog'
import { useContextMenuStore } from './stores/context-menu'
import { useSettingsStore } from './stores/settings'
import { useToastStore } from './stores/toast'
import { useWebBundleBar } from './web/bundle-version'

let root: HTMLElement
beforeAll(async () => {
  vi.stubEnv('VITE_WEB', 'true')
  Element.prototype.scrollIntoView ??= () => {}
  root = document.createElement('div')
  root.id = 'root'
  document.body.append(root)
  await act(async () => {
    await import('./index')
  })
  await waitFor(() => expect(root.querySelector('[data-app]')).not.toBeNull())
})
afterAll(() => {
  vi.unstubAllEnvs()
  root.remove()
})

const end = (): HTMLElement => {
  const all = root.querySelectorAll<HTMLElement>(':scope > [data-root-end]')
  expect(all).toHaveLength(1)
  return all[0]
}

/** `adds`: the fewest boxes it puts in #root. Away from Settings a toast sits
 *  inside the page, so it is raised over Settings here. */
const THINGS: Array<[name: string, open: () => void, close: () => void, adds?: number]> = [
  ['Settings', () => useSettingsStore.setState({ settingsOpen: true }), () => useSettingsStore.setState({ settingsOpen: false })],
  ['the palette', () => useCommandPaletteStore.getState().open(), () => useCommandPaletteStore.getState().close()],
  ['a right-click menu', () => void useContextMenuStore.getState().show(10, 10, [{ id: 'a', label: 'Open' }]), () => useContextMenuStore.getState().close()],
  ['a question', () => void useConfirmDialogStore.getState().confirm({ title: 'Remove it?', message: 'It goes.' }), () => useConfirmDialogStore.getState().close()],
  [
    'a toast over Settings',
    () => {
      useSettingsStore.setState({ settingsOpen: true })
      useToastStore.getState().addToast('Saved', 'success')
    },
    () => {
      useToastStore.setState({ toasts: [] })
      useSettingsStore.setState({ settingsOpen: false })
    },
    2,
  ],
  ['the web client’s bar', () => useWebBundleBar.getState().show({ kind: 'updated', version: '9.9.9' } as never), () => useWebBundleBar.getState().show(null)],
]

it('guard: the empty box is #root’s last child, draws nothing and is hidden from everyone', () => {
  const box = end()
  expect(root.lastElementChild).toBe(box)
  expect(box.childNodes).toHaveLength(0)
  expect(box.hidden).toBe(true)
  expect(box.getAttribute('aria-hidden')).toBe('true')
  expect(box.className + (box.getAttribute('style') ?? '')).toBe('')
})

it.each(THINGS)('guard: it stays last while %s opens and after it closes', async (_name, open, close, adds = 1) => {
  const box = end()
  const before = root.childElementCount
  await act(async () => open())
  // The thing really is in #root (else this would prove nothing).
  await waitFor(() => expect(root.childElementCount).toBeGreaterThanOrEqual(before + adds))
  expect(root.lastElementChild).toBe(box)
  await act(async () => close())
  await waitFor(() => expect(root.childElementCount).toBe(before), { timeout: 3000 })
  expect(root.lastElementChild).toBe(box)
})

it('guard: it stays last, and the same box, after all of them at once', async () => {
  const box = end()
  for (const [, open] of THINGS) await act(async () => open())
  expect(root.lastElementChild).toBe(box)
  for (const [, , close] of THINGS) await act(async () => close())
  expect(root.lastElementChild).toBe(box)
})
