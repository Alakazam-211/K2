// @vitest-environment jsdom
// A Basic login card with no fixed user asks for the user and the password
// in two fields (the password masked) and sends what the old single
// "user:password" field sent. The joined login is never shown.

import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { SecretCard } from './SecretCard'
import type { ThreadAnswerPayload } from './overlayThread'

afterEach(() => cleanup())

type Sent = ThreadAnswerPayload & { secret: string }

const USER = 'alice'
const PASSWORD = 'pw-Example-123'

function draw(): { calls: Sent[]; container: HTMLElement } {
  const calls: Sent[] = []
  const { container } = render(
    <SecretCard
      secret={{
        name: 'ROBOT_LOGIN',
        status: 'pending',
        hosts: ['https://api.lab.k2.dev:443'],
        delivery: 'fetch',
        inject: { dst: 'basic', fmt: '{}' },
      }}
      agent="sales"
      workspace="sales"
      server="This computer"
      onSubmit={async (p) => {
        calls.push({ ...p })
      }}
      onDismiss={() => {}}
    />,
  )
  return { calls, container }
}

function domText(container: HTMLElement): string {
  const values = Array.from(container.querySelectorAll('input')).map((i) => i.value)
  return `${container.innerHTML} ${values.join(' ')}`
}

describe('guard: the Basic login card splits user and password', () => {
  it('guard: two fields; the user is plain and the password masked', () => {
    draw()
    const user = screen.getByLabelText('User') as HTMLInputElement
    const password = screen.getByLabelText('Password') as HTMLInputElement
    expect(user.type).toBe('text')
    expect(password.type).toBe('password')
    expect(screen.queryByPlaceholderText(/user:password/)).toBeNull()
  })

  it('guard: Save sends what the old single field sent for the same login', async () => {
    const { calls } = draw()
    fireEvent.change(screen.getByLabelText('User'), { target: { value: USER } })
    fireEvent.change(screen.getByLabelText('Password'), { target: { value: PASSWORD } })
    fireEvent.click(screen.getByTestId('thread-secret-submit'))
    await waitFor(() => expect(calls).toHaveLength(1))
    expect(calls[0]).toEqual({ secret: `${USER}:${PASSWORD}`, inject: { dst: 'basic', fmt: '{}' }, disclosed: true })
  })

  it('guard: the joined login never shows in the card', async () => {
    const { calls, container } = draw()
    fireEvent.change(screen.getByLabelText('User'), { target: { value: USER } })
    fireEvent.change(screen.getByLabelText('Password'), { target: { value: PASSWORD } })
    expect(domText(container)).not.toContain(`${USER}:${PASSWORD}`)
    fireEvent.click(screen.getByTestId('thread-secret-submit'))
    await waitFor(() => expect(calls).toHaveLength(1))
    expect(domText(container)).not.toContain(`${USER}:${PASSWORD}`)
    expect(domText(container)).not.toContain(PASSWORD)
  })
})
