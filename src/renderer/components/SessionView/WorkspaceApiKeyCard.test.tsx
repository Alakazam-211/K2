// @vitest-environment jsdom
// K2's own form for a workspace's Anthropic API key on a card (0.47.1, N6,
// `workspace.api-key`): "Set the key" opens it, the key goes straight to the
// key route as this person, naming the asking workspace, and only then is
// Allow sent, with no key in it. A refused save leaves the card open and
// unanswered.
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { ServerScope } from '@/kessel/server-scope'

const post = vi.fn()
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(),
  daemonCliPost: (...a: unknown[]) => post(...a),
}))

import { ChoiceCard } from './ChoiceCard'
import { apiKeyProblem } from './WorkspaceApiKeyForm'
import { threadItemsFromSnapshot, type OverlayChoice } from './overlayThread'
import { permissionDoc } from './permissionCard.fixtures'
import type { PermissionCardActions } from './permissionCardView'

const scope = { id: 'local', hostKey: 'local', isPrimary: true } as unknown as ServerScope

const KEY = 'sk-ant-api03-N6testFAKEkey0123456789abcdefghijklmnop'

const KEY_VIEW = {
  requestId: 'pr_akey1',
  action: 'workspace.api-key',
  setting: "agent-x's Anthropic API key",
  whatChanges: "Set agent-x's own Anthropic API key in K2's own form on this card.",
  grant: 'standing',
  scope: 'agent-x',
  duration: 'until someone replaces or clears it (k2 workspace api-key)',
  consequences: "It goes straight into this server's vault; agent-x never sees it, only whether one is set.",
  values: [
    { key: 'workspace', value: 'agent-x' },
    { key: 'key', value: 'not set' },
  ],
  why: { by: 'agent-x', text: 'My sessions should bill our own key.' },
  notes: [],
  askedFor: null,
  approvers: { floor: 'owner', label: 'owner', names: ['alex'] },
  settingsPage: 'workspaces/agent-x',
}

function choiceOf(doc: Record<string, unknown>): OverlayChoice {
  const snap = threadItemsFromSnapshot({ conversation_id: 'c', items: [{ collection: 'thread', seq: 9, id: doc.id, doc }] })
  const c = snap.items[0]?.doc.choice
  if (!c) throw new Error('no choice on the doc')
  return c
}

function keyCard(actions: PermissionCardActions): void {
  const c = choiceOf(permissionDoc({ view: KEY_VIEW }))
  render(
    <ChoiceCard
      options={c.options}
      allowCustom={c.allow_custom}
      status={c.status}
      answer={c.answer}
      expiresAt={c.expiresAt}
      nowSec={1761062000}
      permission={c.permission}
      permissionActions={actions}
      from="agent-x"
      onPick={() => {
        throw new Error('a permission card never answers through onPick')
      }}
    />,
  )
}

beforeEach(() => post.mockReset())
afterEach(() => cleanup())

describe('workspace.api-key', () => {
  it('opens K2 form; the key goes to the route for the asking workspace and never into the answer', async () => {
    post.mockResolvedValue({ success: true, keySet: true })
    const answer = vi.fn(async () => ({ ok: true }))
    keyCard({ answer, confirmScope: scope })
    expect(screen.getByTestId('permission-api-key-note').textContent).toContain('never sees it')
    expect(screen.queryByTestId('api-key-form')).toBeNull()
    fireEvent.click(screen.getByTestId('permission-allow'))
    expect(answer).not.toHaveBeenCalled()
    const field = screen.getByTestId('api-key-value') as HTMLInputElement
    expect(field.type).toBe('password')
    fireEvent.change(field, { target: { value: KEY } })
    fireEvent.click(screen.getByTestId('api-key-save'))
    await waitFor(() => expect(answer).toHaveBeenCalledTimes(1))
    expect(post).toHaveBeenCalledWith(scope, 'workspace/api-key', { workspace: 'agent-x', key: KEY })
    expect(answer).toHaveBeenCalledWith({ answer: 'Allow' })
    expect(field.value).toBe('')
    expect(JSON.stringify(answer.mock.calls)).not.toContain(KEY)
  })

  it('a refused save leaves the card open and unanswered', async () => {
    post.mockImplementationOnce(async () => {
      throw new Error('workspace not registered')
    })
    const answer = vi.fn(async () => ({ ok: true }))
    keyCard({ answer, confirmScope: scope })
    fireEvent.click(screen.getByTestId('permission-allow'))
    fireEvent.change(screen.getByTestId('api-key-value'), { target: { value: KEY } })
    fireEvent.click(screen.getByTestId('api-key-save'))
    await waitFor(() => expect(screen.getByTestId('api-key-error').textContent).toContain('not registered'))
    expect(answer).not.toHaveBeenCalled()
  })

  it('checks the value before sending anything', () => {
    const answer = vi.fn(async () => ({ ok: true }))
    keyCard({ answer, confirmScope: scope })
    fireEvent.click(screen.getByTestId('permission-allow'))
    fireEvent.click(screen.getByTestId('api-key-save'))
    expect(screen.getByTestId('api-key-error').textContent).toContain('sk-ant-')
    expect(post).not.toHaveBeenCalled()
    expect(apiKeyProblem('  ')).not.toBeNull()
    expect(apiKeyProblem(KEY)).toBeNull()
  })

  it('a client with no server to post to keeps the plain Allow (the daemon refuses it until set)', () => {
    const answer = vi.fn(async () => ({ ok: true }))
    keyCard({ answer })
    expect(screen.queryByTestId('permission-api-key-note')).toBeNull()
    expect(screen.getByTestId('permission-allow').textContent).toBe('Allow')
  })
})
