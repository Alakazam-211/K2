// @vitest-environment jsdom
// Cards respond optimistically (0.46.20, Rosson 11-30): a person's pick on a
// Thread ask card, a permission card or a secret card shows at once, stays
// when the daemon takes it, and rolls back with the daemon's words when it
// refuses. The daemon's doc stays the truth (each answer is a promise this
// test settles by hand).
import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import type { ReactNode } from 'react'

vi.mock('@/components/Settings/sections/DataSourceConfirm', () => ({
  ConfirmStep: (): ReactNode => null,
}))

import { ChoiceCard } from './ChoiceCard'
import { SecretCard } from './SecretCard'
import { ThreadBubble } from '@/components/Thread/ThreadZenKit'
import { threadItemsFromSnapshot, type OverlayChoice, type OverlayThreadItem } from './overlayThread'
import type { PermissionCardActions } from './permissionCardView'
import { batchDoc, permissionDoc } from './permissionCard.fixtures'
import type { ServerScope } from '@/kessel/server-scope'

afterEach(() => cleanup())

/** A promise the test settles. */
function deferred<T = unknown>(): { promise: Promise<T>; resolve: (v: T) => void; reject: (e: unknown) => void } {
  let resolve!: (v: T) => void
  let reject!: (e: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

/** The daemon's refusal body, as a failed call throws it. */
function refusal(code: string, hint: string): Error {
  return new Error(JSON.stringify({ ok: false, error: { code, hint } }))
}

const chip = (label: string): HTMLButtonElement =>
  screen.getAllByTestId('thread-choice-chip').find((c) => c.getAttribute('data-label') === label) as HTMLButtonElement
const text = (id: string): string => screen.getByTestId(id).textContent ?? ''

function plainCard(onPick: (label: string) => unknown): void {
  render(
    <ChoiceCard options={[{ label: 'Ship it' }, { label: 'Hold' }]} allowCustom={false} status="pending" answer={null} onPick={onPick} />,
  )
}

describe('a Thread ask card answers optimistically', () => {
  it('shows the pick at once, before the daemon answers', () => {
    const d = deferred()
    const onPick = vi.fn(() => d.promise)
    plainCard(onPick)
    fireEvent.click(chip('Ship it'))
    expect(onPick).toHaveBeenCalledWith('Ship it')
    expect(chip('Ship it').getAttribute('data-selected')).toBe('true')
    expect(chip('Ship it').getAttribute('data-optimistic')).toBe('sending')
    expect(chip('Hold').getAttribute('data-selected')).toBeNull()
    expect(text('thread-choice-sending')).toBe('Sending…')
    // One pick at a time: every chip waits.
    for (const c of screen.getAllByTestId('thread-choice-chip')) expect((c as HTMLButtonElement).disabled).toBe(true)
    fireEvent.click(chip('Hold'))
    expect(onPick).toHaveBeenCalledTimes(1)
  })

  it('keeps the pick when the daemon takes it', async () => {
    const d = deferred()
    plainCard(() => d.promise)
    fireEvent.click(chip('Ship it'))
    await act(async () => d.resolve({ ok: true }))
    expect(chip('Ship it').getAttribute('data-selected')).toBe('true')
    expect(chip('Ship it').getAttribute('data-optimistic')).toBe('sent')
    expect(screen.getByTestId('thread-choice-sending').getAttribute('data-phase')).toBe('sent')
    expect(screen.queryByTestId('thread-choice-error')).toBeNull()
  })

  it('rolls the pick back with the daemon’s words when it refuses', async () => {
    const d = deferred()
    plainCard(() => d.promise)
    fireEvent.click(chip('Ship it'))
    await act(async () => d.reject(refusal('card_not_pending', 'Already answered: “Hold” by baden')))
    expect(chip('Ship it').getAttribute('data-selected')).toBeNull()
    expect(screen.queryByTestId('thread-choice-sending')).toBeNull()
    expect(text('thread-choice-error')).toBe('Already answered: “Hold” by baden')
    // Back to waiting: the person may pick again.
    for (const c of screen.getAllByTestId('thread-choice-chip')) expect((c as HTMLButtonElement).disabled).toBe(false)
  })

  it('the daemon’s answer wins once the card is answered', () => {
    const d = deferred()
    const { rerender } = render(
      <ChoiceCard options={[{ label: 'Ship it' }, { label: 'Hold' }]} allowCustom={false} status="pending" answer={null} onPick={() => d.promise} />,
    )
    fireEvent.click(chip('Ship it'))
    rerender(
      <ChoiceCard options={[{ label: 'Ship it' }, { label: 'Hold' }]} allowCustom={false} status="answered" answer="Hold" onPick={() => d.promise} />,
    )
    expect(chip('Hold').getAttribute('data-selected')).toBe('true')
    expect(chip('Ship it').getAttribute('data-selected')).toBeNull()
    expect(screen.queryByTestId('thread-choice-sending')).toBeNull()
  })

  it('in the Thread bubble: shown at once, then rolled back with the refusal', async () => {
    const doc = {
      id: 'tc_1',
      kind: 'choice',
      from: 'sales',
      body: 'Ship it?',
      choice: { prompt: 'Ship it?', options: [{ label: 'Ship it' }, { label: 'Hold' }], allow_custom: false, status: 'pending' },
    }
    const item: OverlayThreadItem = threadItemsFromSnapshot({ conversation_id: 'c', items: [{ collection: 'thread', seq: 1, id: 'tc_1', doc }] }).items[0]
    const d = deferred<void>()
    const onAnswer = vi.fn(() => d.promise)
    render(<ThreadBubble item={item} mine={false} author="sales" timeLabel="now" viewer={null} nowSec={1793978000} onAnswer={onAnswer} />)
    fireEvent.click(chip('Hold'))
    expect(onAnswer).toHaveBeenCalledWith({ answer: 'Hold' })
    expect(chip('Hold').getAttribute('data-selected')).toBe('true')
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined)
    await act(async () => d.reject(refusal('action_card_person_only', 'only this server’s owner answers this card')))
    await waitFor(() => expect(text('thread-choice-error')).toBe('only this server’s owner answers this card'))
    expect(chip('Hold').getAttribute('data-selected')).toBeNull()
    warn.mockRestore()
  })
})

function choiceOf(doc: Record<string, unknown>): OverlayChoice {
  const snap = threadItemsFromSnapshot({ conversation_id: 'c', items: [{ collection: 'thread', seq: 412, id: doc.id, doc }] })
  const c = snap.items[0]?.doc.choice
  if (!c) throw new Error('no choice on the doc')
  return c
}

function permissionCard(doc: Record<string, unknown>, answer: PermissionCardActions['answer']): void {
  const c = choiceOf(doc)
  const actions: PermissionCardActions = { answer, confirmScope: { serverSupports: () => true } as unknown as ServerScope }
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
      from="billing"
      onPick={() => {
        throw new Error('a permission card never answers through onPick')
      }}
    />,
  )
}

describe('a permission card answers optimistically', () => {
  it('shows Allow at once, keeps it when the daemon takes it', async () => {
    const d = deferred()
    const answer = vi.fn(() => d.promise)
    permissionCard(permissionDoc({}), answer)
    fireEvent.click(screen.getByTestId('permission-allow'))
    expect(answer).toHaveBeenCalledWith({ answer: 'Allow' })
    expect(screen.getByTestId('permission-allow').getAttribute('data-chosen')).toBe('')
    expect(text('permission-chosen')).toBe('Allow · Sending…')
    expect((screen.getByTestId('permission-deny') as HTMLButtonElement).disabled).toBe(true)
    await act(async () => d.resolve({ ok: true }))
    expect(text('permission-chosen')).toBe('Allow · Sent')
    expect(screen.getByTestId('permission-allow').getAttribute('data-chosen')).toBe('')
    expect(screen.queryByTestId('permission-error')).toBeNull()
  })

  it('rolls Allow back with the daemon’s words when it refuses', async () => {
    const d = deferred()
    permissionCard(permissionDoc({}), () => d.promise)
    fireEvent.click(screen.getByTestId('permission-allow'))
    expect(text('permission-chosen')).toBe('Allow · Sending…')
    await act(async () => d.reject(refusal('request_not_pending', 'answered')))
    expect(screen.queryByTestId('permission-chosen')).toBeNull()
    expect(screen.getByTestId('permission-allow').getAttribute('data-chosen')).toBeNull()
    expect(text('permission-error')).toBe('Someone answered this first, or it closed.')
    expect((screen.getByTestId('permission-allow') as HTMLButtonElement).disabled).toBe(false)
  })

  it('Deny with its reason: shown at once, rolled back to the reason box on a refusal', async () => {
    const d = deferred()
    permissionCard(permissionDoc({}), () => d.promise)
    fireEvent.click(screen.getByTestId('permission-deny'))
    fireEvent.change(screen.getByTestId('permission-deny-reason'), { target: { value: 'Not this week' } })
    fireEvent.click(screen.getByTestId('permission-deny-send'))
    expect(screen.getByTestId('permission-deny-send').getAttribute('data-chosen')).toBe('')
    expect(text('permission-chosen')).toBe('Deny · Sending…')
    await act(async () => d.reject(new Error('network down')))
    expect(screen.queryByTestId('permission-chosen')).toBeNull()
    expect(text('permission-error')).toBe('network down')
    // The reason the person typed is still there to send again.
    expect((screen.getByTestId('permission-deny-reason') as HTMLInputElement).value).toBe('Not this week')
  })

  it('Allow all: shown at once, rolled back on a refusal', async () => {
    const d = deferred()
    permissionCard(batchDoc({ canAnswerAll: true }), () => d.promise)
    fireEvent.click(screen.getByTestId('permission-allow-all'))
    expect(screen.getByTestId('permission-allow-all').getAttribute('data-chosen')).toBe('')
    expect(text('permission-chosen')).toBe('Allow all · Sending…')
    expect((screen.getByTestId('permission-deny-all') as HTMLButtonElement).disabled).toBe(true)
    await act(async () => d.reject(refusal('request_not_pending', 'answered')))
    expect(screen.queryByTestId('permission-chosen')).toBeNull()
    expect(text('permission-error')).toBe('Someone answered this first, or it closed.')
    expect((screen.getByTestId('permission-deny-all') as HTMLButtonElement).disabled).toBe(false)
  })
})

describe('a secret card answers optimistically', () => {
  function secretCard(onSubmit: () => Promise<void>, onDismiss: () => unknown = () => undefined): void {
    render(
      <SecretCard
        secret={{ name: 'STRIPE_KEY', status: 'pending', delivery: 'file' }}
        agent="sales"
        workspace="sales"
        server="This computer"
        onSubmit={onSubmit}
        onDismiss={onDismiss}
      />,
    )
  }
  const field = (): HTMLInputElement => screen.getByTestId('thread-secret-field') as HTMLInputElement

  it('Save shows Saving… at once and Saved when the daemon takes it', async () => {
    const d = deferred<void>()
    secretCard(() => d.promise)
    fireEvent.change(field(), { target: { value: 'k2test_VALUE' } })
    fireEvent.click(screen.getByTestId('thread-secret-submit'))
    expect(text('thread-secret-picked')).toBe('STRIPE_KEY Saving…')
    expect((screen.getByTestId('thread-secret-dismiss') as HTMLButtonElement).disabled).toBe(true)
    await act(async () => d.resolve())
    expect(text('thread-secret-picked')).toBe('STRIPE_KEY Saved')
    expect(field().value).toBe('')
  })

  it('Save rolls back on a refusal: the error shows and the pasted value is still there', async () => {
    const d = deferred<void>()
    secretCard(() => d.promise)
    fireEvent.change(field(), { target: { value: 'k2test_VALUE' } })
    fireEvent.click(screen.getByTestId('thread-secret-submit'))
    expect(text('thread-secret-picked')).toBe('STRIPE_KEY Saving…')
    await act(async () => d.reject(refusal('vault_locked', 'the vault is locked')))
    expect(screen.queryByTestId('thread-secret-picked')).toBeNull()
    expect(text('thread-secret-error')).toBe('the vault is locked')
    expect(field().value).toBe('k2test_VALUE')
    expect((screen.getByTestId('thread-secret-submit') as HTMLButtonElement).disabled).toBe(false)
  })

  it('Not now shows at once, and rolls back with the refusal', async () => {
    const d = deferred()
    const onDismiss = vi.fn(() => d.promise)
    secretCard(async () => undefined, onDismiss)
    fireEvent.click(screen.getByTestId('thread-secret-dismiss'))
    expect(onDismiss).toHaveBeenCalledTimes(1)
    expect(text('thread-secret-picked')).toBe('STRIPE_KEY Not now…')
    await act(async () => d.reject(refusal('card_not_pending', 'Already answered')))
    expect(screen.queryByTestId('thread-secret-picked')).toBeNull()
    expect(text('thread-secret-error')).toBe('Already answered')
    expect((screen.getByTestId('thread-secret-dismiss') as HTMLButtonElement).disabled).toBe(false)
  })
})
