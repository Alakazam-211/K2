// Types for squircle-svg.mjs (the tests import it).
export const SQUIRCLE_K: number
export const SQUIRCLE_N: number
export const SQUIRCLE_M: number
export const SQUIRCLE_A: number
export const SQUIRCLE_MATCH: number
export const SQUIRCLE_SIZE: number
export const SQUIRCLE_SLICE: number
export const SQUIRCLE_RING_ROLES: readonly { readonly role: string; readonly radius: number }[]
export function squirclePath(opts?: { size?: number; span?: number; inset?: number; a?: number; m?: number }): string
export function squircleFillSvg(): string
export function squircleRingSvg(radius: number, strokePx?: number, insetPx?: number): string
export function svgDataUrl(doc: string): string
export function squircleCustomProperties(): [string, string][]
