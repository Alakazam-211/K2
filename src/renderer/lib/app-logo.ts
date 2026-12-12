/**
 * The app's logo, where the renderer draws it (the top-left menu button,
 * What's New, the Thread's system notices): the brand's own ([look] mark in
 * the brand file, a data URL in brand.generated.ts) when it has one, else
 * the app's own mark. A build shows the logo it was built with.
 */
import k2Logo from '../assets/k2-logo.png'
import { BRAND_MARK } from './brand'

/** The logo for this build, as an <img> src. */
export function appLogoSrc(mark: string | null = BRAND_MARK): string {
  return mark ?? k2Logo
}

/** The logo for this build. */
export const APP_LOGO: string = appLogoSrc()

/**
 * The corner of a logo drawn as a tile of its own, px: a fifth of its size.
 * The artwork has that corner already, so this follows it. A larger corner
 * (a container's) would cut into the drawing.
 */
export function logoRadius(size: number): number {
  return Math.round(size * 0.2)
}
