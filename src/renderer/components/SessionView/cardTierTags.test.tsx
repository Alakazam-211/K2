// @vitest-environment jsdom
// Two kinds of card in the Thread (prd-permission-card-tiers-v1; K2
// Design's note 3): with the server listing `card-tiers-v1`, an admin card
// (a permission or permission.batch card) wears an "Admin" word tag in its
// header; general cards (a plain choice) look exactly as before. A QA
// sample card (`choice.origin === "sample"`) wears "Sample card" on a header
// line beside its kind, and is otherwise an ordinary choice card.
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@/components/Settings/sections/postal-api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/components/Settings/sections/postal-api')>()),
  fetchPostalFriends: vi.fn(async () => ({ ok: true, state: 'on', handle: null, friends: [] })),
}))

import { ChoiceCard } from './ChoiceCard'
import { isSampleChoice, threadItemsFromSnapshot, type OverlayChoice } from './overlayThread'
import { batchDoc, permissionDoc } from './permissionCard.fixtures'

afterEach(() => cleanup())

function choiceOf(doc: Record<string, unknown>): OverlayChoice {
  const snap = threadItemsFromSnapshot({ conversation_id: 'c', items: [{ collection: 'thread', seq: 1, id: doc.id, doc }] })
  const c = snap.items[0]?.doc.choice
  if (!c) throw new Error('no choice on the doc')
  return c
}

function draw(doc: Record<string, unknown>, adminTag: boolean): OverlayChoice {
  const c = choiceOf(doc)
  render(
    <ChoiceCard
      options={c.options}
      allowCustom={c.allow_custom}
      status={c.status}
      permission={c.permission ?? null}
      from="billing"
      nowSec={1761062000}
      adminTag={adminTag}
      sample={isSampleChoice(c)}
      onPick={() => undefined}
    />,
  )
  return c
}

const SAMPLE = {
  id: 'tc_sample1',
  kind: 'choice',
  from: 'billing',
  to: 'billing',
  created_at: 1761060000,
  choice: {
    prompt: 'Sample: accept a file from ops?',
    options: [{ label: 'Accept' }, { label: 'Decline' }],
    allow_custom: false,
    status: 'pending',
    origin: 'sample',
    general: { kind: 'accept', sample: true },
  },
}

describe('the Admin tag', () => {
  it('a permission card wears "Admin" in its header while the server has two kinds of card', () => {
    draw(permissionDoc({}), true)
    const tag = screen.getByTestId('permission-admin-tag')
    expect(tag.textContent).toBe('Admin')
    // In the header row, beside the card's name, before what it changes.
    expect(tag.parentElement?.textContent).toContain('Permission')
    expect(screen.getByTestId('permission-headline').textContent).toContain('compute')
    // The shared Tag, neutral and as written: a kind of card, not an alarm.
    expect(tag.classList.contains('k2-tag')).toBe(true)
    expect(tag.getAttribute('data-tone')).toBe('neutral')
    expect(tag.getAttribute('data-case')).toBe('as-written')
    // The direction tag beside it is the same shared Tag, in the card's
    // corner and chamfer, keeping its own words and warn tone.
    const direction = screen.getByTestId('permission-direction')
    expect(direction.textContent).toBe('Loosens access')
    expect(direction.classList.contains('k2-tag')).toBe(true)
    expect(direction.getAttribute('data-tone')).toBe('warn')
    for (const el of [tag, direction]) {
      expect(el.getAttribute('data-chamfer')).toBe('')
      expect(el.getAttribute('data-case')).toBe('as-written')
      expect(el.className).toBe(tag.className)
      expect(el.getAttribute('style') ?? '').toContain('--k2-tag-ink')
      expect(el.getAttribute('style') ?? '').toContain('--thread-card-control-radius')
    }
  })

  it('a batch card wears it too', () => {
    draw(batchDoc(), true)
    expect(screen.getByTestId('permission-admin-tag').textContent).toBe('Admin')
  })

  it('without card-tiers-v1, no tag: the card is exactly as before', () => {
    draw(permissionDoc({}), false)
    expect(screen.queryByTestId('permission-admin-tag')).toBeNull()
  })

  it('a general card (a plain choice) never wears it', () => {
    draw({ ...SAMPLE, choice: { ...SAMPLE.choice, origin: undefined, general: undefined } }, true)
    expect(screen.queryByTestId('permission-admin-tag')).toBeNull()
    expect(screen.queryByTestId('thread-choice-sample-tag')).toBeNull()
    expect(screen.queryByTestId('thread-choice-header')).toBeNull()
    expect(screen.getAllByTestId('thread-choice-chip')).toHaveLength(2)
  })
})

describe('the Sample card tag', () => {
  it('a sample card keeps origin and general through the snapshot, wears "Sample card", and answers as a choice', () => {
    const picks: string[] = []
    const c = choiceOf(SAMPLE)
    expect(c.origin).toBe('sample')
    expect(c.general).toEqual({ kind: 'accept', sample: true })
    render(<ChoiceCard options={c.options} allowCustom={false} status="pending" sample={isSampleChoice(c)} onPick={(l) => picks.push(l)} />)
    expect(screen.getByTestId('thread-choice-sample-tag').textContent).toBe('Sample card')
    expect(screen.getByTestId('thread-choice-sample-tag').classList.contains('k2-tag')).toBe(true)
    // On a header line beside the card's kind (as Admin beside Permission),
    // so it never reads as one more option.
    const header = screen.getByTestId('thread-choice-header')
    expect(header.contains(screen.getByTestId('thread-choice-sample-tag'))).toBe(true)
    expect(header.textContent).toBe('ChoiceSample card')
    const chips = screen.getAllByTestId('thread-choice-chip')
    expect(chips.map((x) => x.getAttribute('data-label'))).toEqual(['Accept', 'Decline'])
    fireEvent.click(chips[0])
    expect(picks).toEqual(['Accept'])
  })

  it('a card from anywhere else is not a sample', () => {
    expect(isSampleChoice({ origin: 'agent' })).toBe(false)
    expect(isSampleChoice({})).toBe(false)
    expect(isSampleChoice(null)).toBe(false)
  })
})
