// @vitest-environment jsdom
//
// Esc closes the org view, unless something over it (a menu) already
// claimed that Esc: one press closes only the top-most thing.
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@/stores/confirm-dialog', () => ({
  useConfirmDialogStore: { getState: () => ({ confirm: async () => true }) },
}))

import { act } from 'react'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { OrgChartBoard } from './OrgChartBoard'
import { fakeOrgApi } from './org-api.fake'
import { orgChartFixture } from './org-chart-fixture'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const subscribe = (): (() => void) => () => {}

afterEach(() => {
  cleanup()
  localStorage.clear()
})

async function openOrgView(): Promise<void> {
  render(<OrgChartBoard api={fakeOrgApi(orgChartFixture())} subscribe={subscribe} />)
  await screen.findByTestId('org-chart-board')
  const title = document.querySelector('[data-org-bucket-title="org-support"]') as HTMLElement
  fireEvent.pointerDown(title, { clientX: 5, clientY: 5, button: 0 })
  fireEvent.pointerUp(window, { clientX: 5, clientY: 5 })
  await screen.findByTestId('org-panel')
}

function esc(): void {
  act(() => {
    fireEvent.keyDown(document.body, { key: 'Escape' })
  })
}

describe('the org view and Esc', () => {
  it('guard: an Esc already claimed (a menu over it) does not close it; a plain Esc does', async () => {
    await openOrgView()
    const claim = (e: KeyboardEvent): void => {
      if (e.key === 'Escape') e.preventDefault()
    }
    window.addEventListener('keydown', claim, true)
    try {
      esc()
    } finally {
      window.removeEventListener('keydown', claim, true)
    }
    expect(screen.queryByTestId('org-panel')).not.toBeNull()

    esc()
    expect(screen.queryByTestId('org-panel')).toBeNull()
  })
})
