import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { PNG } from 'pngjs'
import { describe, expect, it } from 'vitest'
import k2Logo from '../assets/k2-logo.png'
import { APP_LOGO, appLogoSrc, logoRadius } from './app-logo'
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

describe('a logo drawn as a tile', () => {
  const repo = join(__dirname, '..', '..', '..')

  /** How deep, in CSS px, a round corner of `radius` would cut into the
   *  artwork when it is drawn `size` px wide: the farthest painted point
   *  outside the corner, a soft edge counting for what it covers. */
  function cut(file: string, size: number, radius: number): number {
    const png = PNG.sync.read(readFileSync(join(repo, file)))
    const scale = png.width / size
    let deepest = 0
    for (let y = 0; y < radius * scale; y++) {
      for (let x = 0; x < radius * scale; x++) {
        const alpha = png.data[(y * png.width + x) * 4 + 3] / 255
        const outside = Math.hypot(radius - (x + 0.5) / scale, radius - (y + 0.5) / scale) - radius
        deepest = Math.max(deepest, outside * alpha)
      }
    }
    return deepest
  }

  it('guard: the corner is a fifth of the size, at both sizes the switch draws', () => {
    expect([logoRadius(64), logoRadius(28)]).toEqual([13, 6])
  })

  it('guard: it never cuts into the artwork: the logos have that corner themselves', () => {
    const K2 = 'src/renderer/assets/k2-logo.png'
    const K5 = 'brand/k5/icons/icon.png'
    // Every size the switch draws each at.
    for (const [file, size] of [[K2, 64], [K2, 28], [K5, 64]] as const) expect([file, size, cut(file, size, logoRadius(size)) < 0.1]).toEqual([file, size, true])
    // A container's corner did: this is what the check is for.
    for (const file of [K2, K5]) expect([file, cut(file, 64, 24) > 3]).toEqual([file, true])
  })
})
