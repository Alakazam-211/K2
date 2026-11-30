import { describe, expect, it } from 'vitest'
import k2Logo from '../assets/k2-logo.png'
import { APP_LOGO, appLogoSrc } from './app-logo'
import { BRAND_MARK } from './brand'

describe('the app logo', () => {
  it('is the brand\'s mark when it has one, else the app\'s own', () => {
    expect(appLogoSrc(null)).toBe(k2Logo)
    expect(appLogoSrc('data:image/svg+xml;base64,PHN2Zy8+')).toBe('data:image/svg+xml;base64,PHN2Zy8+')
  })

  it('this build\'s logo follows its brand file (brand/k2: no mark, K2\'s own)', () => {
    expect(BRAND_MARK).toBeNull()
    expect(APP_LOGO).toBe(k2Logo)
  })
})
