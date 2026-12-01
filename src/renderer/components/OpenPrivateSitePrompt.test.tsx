// @vitest-environment jsdom
// Sign in, then back to a private site (0.46.20): one prompt, nothing without
// the click, the site's name shown as text.
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { OpenPrivateSitePrompt } from './OpenPrivateSitePrompt'

const openPrivateSite = vi.fn()
vi.mock('@/lib/open-site-after-sign-in', () => ({
  openPrivateSite: (...a: unknown[]) => openPrivateSite(...a),
  takeOpenParam: () => null,
}))
vi.mock('@/kessel/server-scope', () => ({ primaryScope: () => ({ id: 'primary' }) }))

afterEach(() => {
  cleanup()
  openPrivateSite.mockReset()
})

describe('OpenPrivateSitePrompt', () => {
  it('shows nothing without a site to open', () => {
    render(<OpenPrivateSitePrompt initial={null} />)
    expect(screen.queryByTestId('open-private-site')).toBeNull()
  })

  it('asks first, then follows only the link it was given', async () => {
    const go = vi.fn()
    openPrivateSite.mockResolvedValue({ ok: true, url: 'https://docs.rosson.example/_k2/site/open?code=abc' })
    render(<OpenPrivateSitePrompt initial="docs" go={go} />)
    expect(screen.getByTestId('open-private-site').textContent).toContain('the private site docs')
    expect(openPrivateSite).not.toHaveBeenCalled()
    fireEvent.click(screen.getByRole('button', { name: 'Open docs' }))
    await waitFor(() => expect(go).toHaveBeenCalledWith('https://docs.rosson.example/_k2/site/open?code=abc'))
    expect(openPrivateSite).toHaveBeenCalledWith({ id: 'primary' }, 'docs')
  })

  it('says why not and goes nowhere', async () => {
    const go = vi.fn()
    openPrivateSite.mockResolvedValue({ ok: false, message: 'Only the owner and Admins can open this private site.' })
    render(<OpenPrivateSitePrompt initial="docs" go={go} />)
    fireEvent.click(screen.getByRole('button', { name: 'Open docs' }))
    expect((await screen.findByRole('alert')).textContent).toBe('Only the owner and Admins can open this private site.')
    expect(go).not.toHaveBeenCalled()
  })

  it('shows a name as text, never markup, and Not now closes it', () => {
    render(<OpenPrivateSitePrompt initial={'<img src=x onerror=alert(1)>'} go={vi.fn()} />)
    const box = screen.getByTestId('open-private-site')
    expect(box.querySelector('img')).toBeNull()
    expect(box.textContent).toContain('<img src=x onerror=alert(1)>')
    fireEvent.click(screen.getByRole('button', { name: 'Not now' }))
    expect(screen.queryByTestId('open-private-site')).toBeNull()
  })
})
