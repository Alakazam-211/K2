// @vitest-environment jsdom
import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import AgentIcon, { agentIconSvg, scopeSvgIds } from './AgentIcon'
import { ProviderIcon } from './ProviderIcon'
import antigravitySvg from '@/assets/llm-icons/antigravity.svg?raw'
import geminiSvg from '@/assets/llm-icons/gemini.svg?raw'

afterEach(cleanup)

/** The `<title>` of the vendored mark AgentIcon rendered. Throws on the
 *  `>_` fallback (an inline <svg> with no <title>). */
function markTitle(container: HTMLElement): string {
  const title = container.querySelector('span > svg > title')
  if (!title) throw new Error(`no vendored mark rendered: ${container.innerHTML.slice(0, 120)}`)
  return title.textContent ?? ''
}

function isTerminalFallback(container: HTMLElement): boolean {
  return container.querySelector('path[d="M7 8L12 12L7 16"]') !== null
}

describe('AgentIcon: Antigravity (agy)', () => {
  const agyForms = [
    'agy',
    'Antigravity',
    'agy --dangerously-skip-permissions',
    'agy --conversation 0f9e',
    '/home/u/.local/bin/agy',
    '/home/u/.local/bin/agy --dangerously-skip-permissions',
    '/Users/me/.antigravity/bin/agy',
    'C:\\Users\\me\\AppData\\Local\\agy.exe',
  ]

  for (const form of agyForms) {
    it(`resolves ${JSON.stringify(form)} to the Antigravity mark, not >_`, () => {
      expect(agentIconSvg(form)).toBe(antigravitySvg)
      const { container } = render(<AgentIcon agent={form} size={14} />)
      expect(markTitle(container)).toBe('Antigravity')
      expect(isTerminalFallback(container)).toBe(false)
    })
  }

  it('maps the agy provider id through ProviderIcon', () => {
    const { container } = render(<ProviderIcon provider="agy" />)
    expect(markTitle(container)).toBe('Antigravity')
  })

  it('does not take words that only contain agy', () => {
    for (const other of ['stagy', 'agyx', '/usr/bin/agyle', 'magyar']) {
      expect(agentIconSvg(other)).toBeNull()
    }
  })

  it('keeps Gemini as Gemini', () => {
    expect(agentIconSvg('gemini --yolo')).toBe(geminiSvg)
    expect(agentIconSvg('Antigravity (Gemini)')).toBe(antigravitySvg)
  })

  it('falls back to >_ only for an unknown CLI', () => {
    const { container } = render(<AgentIcon agent="/opt/bin/some-new-cli" size={14} />)
    expect(isTerminalFallback(container)).toBe(true)
    expect(container.querySelector('title')).toBeNull()
  })

  it('sizes the mark to every size the app uses', () => {
    for (const size of [12, 14, 16]) {
      const { container } = render(<AgentIcon agent="agy" size={size} />)
      const span = container.querySelector('span')
      if (!span) throw new Error('no wrapper span')
      expect(span.style.width).toBe(`${size}px`)
      expect(span.style.height).toBe(`${size}px`)
      expect(span.style.fontSize).toBe(`${size}px`)
      cleanup()
    }
  })
})

describe('AgentIcon: per-instance SVG ids', () => {
  it('gives two Antigravity icons on one page distinct mask and filter ids', () => {
    const { container } = render(
      <div>
        <AgentIcon agent="agy" />
        <AgentIcon agent="Antigravity" />
      </div>,
    )
    const ids = Array.from(container.querySelectorAll('[id]'), (el) => el.id)
    // 1 mask + 11 filters per copy.
    expect(ids.length).toBe(24)
    expect(new Set(ids).size).toBe(24)
    // Every url(#…) reference resolves inside its own copy.
    for (const svg of Array.from(container.querySelectorAll('svg'))) {
      const own = new Set(Array.from(svg.querySelectorAll('[id]'), (el) => el.id))
      const refs = Array.from(svg.innerHTML.matchAll(/url\(#([^)]+)\)/g), (m) => m[1])
      expect(refs.length).toBeGreaterThan(0)
      for (const ref of refs) expect(own.has(ref)).toBe(true)
    }
  })

  it('rewrites ids and their references, and leaves id-free markup alone', () => {
    const svg = '<svg><mask id="m"></mask><g mask="url(#m)" fill="url(#other)"></g><use href="#m"></use></svg>'
    expect(scopeSvgIds(svg, 'x1')).toBe(
      '<svg><mask id="m-x1"></mask><g mask="url(#m-x1)" fill="url(#other)"></g><use href="#m-x1"></use></svg>',
    )
    const plain = '<svg><path d="M0 0"></path></svg>'
    expect(scopeSvgIds(plain, 'x1')).toBe(plain)
  })
})
