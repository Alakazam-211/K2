// Types for shape-calc.mjs. MIT licence: the notice is at the top of that file.

export const K: number
export const N: number
export const M: number
export const A: number
export const MATCH: number
export const TRUE_CURVE_MIN_PX: number
export const HOLD_APPLE_NATIVE: boolean
export const APPLE_SIGNS: string
export const PATH_SIZE: number
export const PATH_SPAN: number
export const SEAM: number
export const TUCK: number

export interface ShapeFacts {
  /** px. Leave it out when it isn't known. */
  width?: number | null
  height?: number | null
  /** Its radius is at least half its shorter side. */
  fullyRound?: boolean
  hasText?: boolean
  /** A mark that means something by itself: status, unread, presence. */
  isSignal?: boolean
}
export type ShapeClass = 'circle' | 'true-curve' | 'matched'
export function classifyShape(shape: ShapeFacts): ShapeClass

export function nativeCondition(hold?: boolean): string

export function squirclePath(opts?: { size?: number; span?: number; inset?: number; a?: number; m?: number }): string

export type AvatarShape = 'squircle' | 'round'

export interface AvatarOptions {
  /** px, 48 and up. */
  size: number
  shape?: AvatarShape
  /** A CSS colour, also painted under a photo. */
  fill: string
  /** A data: or http(s) URL, cropped to fill. */
  photo?: string
  rim?: { width: number; color: string }
  /** Box-shadow text: its inset layers' vertical offset and colour are drawn. */
  highlight?: string
  /** A ring outside the picture: 2px wide, 2px out, unless told otherwise. */
  ring?: { color: string; gap?: number; width?: number }
  /** The highlight's overlap with the rim, px. */
  seam?: number
}

export interface AvatarPiece {
  /** Path data for a size x size box. */
  d: string
  /** A CSS colour. */
  fill: string
}

/** Back to front. `rim` and `ring` need fill-rule="evenodd"; `ring` goes
 *  outside the group that `clip` clips. */
export interface AvatarLayers {
  size: number
  clip: string
  body: AvatarPiece
  photo: string | null
  highlights: AvatarPiece[]
  rim: AvatarPiece | null
  ring: AvatarPiece | null
}

export interface AvatarShadowBox {
  position: 'absolute'
  top: string
  right: string
  bottom: string
  left: string
  borderRadius: string
  boxShadow: string
  pointerEvents: 'none'
}

export interface AvatarGlass {
  rim: { width: number; color: string }
  highlight: string
  shadow: string
}

export function avatarPath(size: number, shape?: AvatarShape, inset?: number): string
export function avatarBand(size: number, shape: AvatarShape | undefined, inset: number, width: number): string
export function avatarHighlight(size: number, shape: AvatarShape | undefined, inset: number, dy: number, seam?: number): string
export function avatarShadowBox(shape: AvatarShape | undefined, shadow: string | undefined): AvatarShadowBox
export function avatarLayers(options: AvatarOptions): AvatarLayers
export function avatarSvg(options: AvatarOptions & { id: string }): string
export function readAvatarGlass(
  el: Element,
  names: { rim: string; highlight: string; shadow?: string; rimWidth?: string | number },
): AvatarGlass
