import { describe, expect, it } from 'vitest'
import { ACCOUNT_NAME, ACCOUNT_SITE, ACCOUNT_SITE_URL, LEAD_AGENT_NAME, TERMINAL_ENGINE_NAME } from './brand-copy'
import { BRAND_ID, OFFERS_RELEASE_REPO, RELEASE_REPO_URL, RELEASES_URL_PREFIX, SERVER_AGENT_NAME } from './brand'
import { APP_ZONE, CONNECT_FALLBACKS, DASHBOARD_URL, ZONE, ZONE_SUFFIX } from './hosts'
import { OWNED_ELSEWHERE_COPY } from '@/components/Settings/sections/DomainsSection'
import { KESSEL_SHEET_TITLE, KESSEL_EXISTS_TEXT } from '@/components/KesselSheet/KesselSheet'
import { NEEDS_KESSEL_NOTE } from '@/components/SetupChecklist/SetupChecklist'

// Copy that spelled k2.dev, Kessel or K2 now takes them from the brand. In
// brand k2 every one is the word it spelled before, so its screens read
// the same, byte for byte: these pin that.
describe('brand k2 reads as before', () => {
  it('each name is the word the copy spelled', () => {
    if (BRAND_ID !== 'k2') return
    expect(ACCOUNT_NAME).toBe('k2.dev')
    expect(ACCOUNT_SITE).toBe('k2.dev')
    expect(ACCOUNT_SITE_URL).toBe('https://k2.dev')
    expect(LEAD_AGENT_NAME).toBe('Kessel')
    expect(SERVER_AGENT_NAME).toBe('Kessel')
    expect(TERMINAL_ENGINE_NAME).toBe('Kessel')
    expect(ZONE).toBe('k2.dev')
    expect(ZONE_SUFFIX).toBe('.k2.dev')
    expect(APP_ZONE).toBe('app.k2.dev')
    expect(DASHBOARD_URL).toBe('https://k2.dev/dashboard')
    expect(CONNECT_FALLBACKS).toEqual(['https://connect.k5.dev'])
    expect(RELEASE_REPO_URL).toBe('https://github.com/Alakazam-211/K2')
    expect(RELEASES_URL_PREFIX).toBe('https://github.com/Alakazam-211/K2/releases/')
    expect(OFFERS_RELEASE_REPO).toBe(true)
  })

  it('copy made from them is the old text', () => {
    if (BRAND_ID !== 'k2') return
    expect(OWNED_ELSEWHERE_COPY).toBe('This domain belongs to another k2.dev account.')
    expect(KESSEL_SHEET_TITLE).toBe('Meet Kessel')
    expect(KESSEL_EXISTS_TEXT).toBe('Kessel is already on this server.')
    expect(NEEDS_KESSEL_NOTE).toBe('You’ll meet Kessel first.')
  })
})
