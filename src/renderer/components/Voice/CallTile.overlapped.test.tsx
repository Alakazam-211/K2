// @vitest-environment jsdom
// The floating call tile (z-index 160) sits under every app dialog, but a dialog
// a pane draws lives in the pane's own layer (40): the tile steps aside while
// any dialog's dim is up and in sight, and comes back when it goes.
import { afterEach, expect, it } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'
import { useRef } from 'react'
import { useCallTileOverlapped } from './CallTile'
import { claimBrowserOverlay } from '@/lib/browser-overlay'
import { dimOpened } from '@/lib/dialog-keys'

function Tile(): React.JSX.Element {
  const ref = useRef<HTMLDivElement>(null)
  const overlapped = useCallTileOverlapped(ref)
  return <div ref={ref} data-testid="tile" data-overlapped={overlapped ? 'true' : 'false'} />
}

afterEach(() => {
  cleanup()
  document.body.replaceChildren()
})

it('guard: the call tile steps aside while a dialog a pane draws is up, and comes back after it', () => {
  render(<Tile />)
  const tile = (): string | undefined => screen.getByTestId('tile').dataset.overlapped
  expect(tile()).toBe('false')
  // Pin Dimensions, Chat about this, "Still running": a dim drawn inside a pane.
  const pane = document.createElement('div')
  pane.setAttribute('data-tab-group-index', '0')
  const scrim = document.createElement('div')
  scrim.setAttribute('data-scrim', '')
  pane.append(scrim)
  document.body.append(pane)
  let undim = (): void => {}
  let claim: { release: () => void } | null = null
  act(() => {
    undim = dimOpened(scrim)
    claim = claimBrowserOverlay({ kind: 'modal', area: 'fullscreen', element: scrim })
  })
  expect(tile()).toBe('true')
  act(() => {
    claim?.release()
    undim()
  })
  expect(tile()).toBe('false')
})

it('guard: a dim kept behind a hidden tab is out of sight, and the tile stays', () => {
  render(<Tile />)
  const tab = document.createElement('div')
  tab.style.display = 'none'
  const scrim = document.createElement('div')
  tab.append(scrim)
  document.body.append(tab)
  let undim = (): void => {}
  let claim: { release: () => void } | null = null
  act(() => {
    undim = dimOpened(scrim)
    claim = claimBrowserOverlay({ kind: 'modal', area: 'fullscreen', element: scrim })
  })
  expect(screen.getByTestId('tile').dataset.overlapped).toBe('false')
  act(() => {
    claim?.release()
    undim()
  })
})
