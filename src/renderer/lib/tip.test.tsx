// @vitest-environment jsdom
// tip(): on gives the text back, off gives undefined, and flipping the
// setting re-renders the components that use it without remounting them.
import { afterEach, describe, expect, it } from 'vitest'
import { useRef } from 'react'
import { act, cleanup, render, screen } from '@testing-library/react'
import { tipNow, useTip } from './tip'
import AgentIcon from '@/components/AgentIcon/AgentIcon'
import Markdown from '@/components/Markdown/Markdown'
import { LS_SHOW_HOVER_TIPS, useHoverTipsStore } from '@/stores/hover-tips'

afterEach(() => {
  cleanup()
  localStorage.removeItem(LS_SHOW_HOVER_TIPS)
  useHoverTipsStore.setState({ shown: true })
})

let mounts = 0

function Row({ label }: { label: string | null | undefined }): React.JSX.Element {
  const tip = useTip()
  const seen = useRef(false)
  if (!seen.current) {
    seen.current = true
    mounts += 1
  }
  return (
    <button title={tip(label)} aria-label="Row">
      x
    </button>
  )
}

describe('useTip', () => {
  it('on (the default) keeps the title as it was', () => {
    render(<Row label="Close tab" />)
    expect(screen.getByRole('button', { name: 'Row' }).getAttribute('title')).toBe('Close tab')
  })

  it('off leaves the title out, and on puts it back, with no remount', () => {
    mounts = 0
    render(<Row label="Close tab" />)
    const button = screen.getByRole('button', { name: 'Row' })
    act(() => useHoverTipsStore.getState().setShown(false))
    expect(button.hasAttribute('title')).toBe(false)
    act(() => useHoverTipsStore.getState().setShown(true))
    expect(button.getAttribute('title')).toBe('Close tab')
    expect(mounts).toBe(1)
  })

  it('passes null and undefined through as no title', () => {
    render(
      <>
        <Row label={null} />
        <Row label={undefined} />
      </>,
    )
    for (const b of screen.getAllByRole('button', { name: 'Row' })) expect(b.hasAttribute('title')).toBe(false)
  })

  it('keeps an empty string as is (an explicit empty title)', () => {
    render(<Row label="" />)
    expect(screen.getByRole('button', { name: 'Row' }).getAttribute('title')).toBe('')
  })
})

describe('tipNow', () => {
  it('reads the setting at the call', () => {
    expect(tipNow('Open')).toBe('Open')
    expect(tipNow(null)).toBeUndefined()
    useHoverTipsStore.getState().setShown(false)
    expect(tipNow('Open')).toBeUndefined()
  })
})

describe('tips that are not a title attribute', () => {
  it("an agent mark's SVG title shows only with tips on; off, its words name the svg", () => {
    const { container } = render(<AgentIcon agent="claude" />)
    expect(container.querySelector('svg title')?.textContent).toBe('Claude')
    act(() => useHoverTipsStore.getState().setShown(false))
    expect(container.querySelector('svg title')).toBeNull()
    const svg = container.querySelector('svg')
    expect(svg?.getAttribute('aria-label')).toBe('Claude')
    expect(svg?.getAttribute('role')).toBe('img')
  })

  it('a markdown link title shows only with tips on', () => {
    render(<Markdown>{'[docs](https://example.com "Read the docs")'}</Markdown>)
    expect(screen.getByRole('link', { name: 'docs' }).getAttribute('title')).toBe('Read the docs')
    act(() => useHoverTipsStore.getState().setShown(false))
    expect(screen.getByRole('link', { name: 'docs' }).hasAttribute('title')).toBe(false)
  })
})
