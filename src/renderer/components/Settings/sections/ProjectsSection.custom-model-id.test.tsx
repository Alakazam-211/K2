// @vitest-environment jsdom
//
// Settings → workspace → Default model → Custom model ID: a model ID is typed
// as it is. macOS smart dashes, quotes, autocorrect and auto-capitals stay off,
// so `my--model` isn't saved as `my—model`.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('@/lib/daemon-settings', () => ({ settingsGet: vi.fn(async () => ({})), settingsUpdate: vi.fn(async () => ({})), settingsReset: vi.fn() }))

import { DefaultModelControls } from './ProjectsSection'

afterEach(() => cleanup())

describe('Custom model ID field', () => {
  it('has spell check, autocorrect and auto-capitals off', () => {
    const project = {
      id: 'p1',
      name: 'atlas',
      path: '/ws/atlas',
      color: '#3b82f6',
      workspaces: [],
      pinned: 0,
      focusGroupId: null,
      defaultModel: 'my-own--model',
      forceModelOnResume: 0,
    }
    render(<DefaultModelControls project={project as never} />)
    const field = screen.getByLabelText('Custom model ID')
    expect(field.getAttribute('spellcheck')).toBe('false')
    expect(field.getAttribute('autocorrect')).toBe('off')
    expect(field.getAttribute('autocapitalize')).toBe('off')
  })
})
