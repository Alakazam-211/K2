// Types for radius-lint.mjs (the tests import it).
export const RADIUS_ALLOWLIST_FILE: string
export const RADIUS_REASONS: Record<'mark' | 'art' | 'debug' | 'later', string>
export interface RadiusAllowlistEntry {
  count: number
  reason: keyof typeof RADIUS_REASONS
  why?: string
}
export interface RadiusAllowlist {
  $comment?: string
  files: Record<string, RadiusAllowlistEntry>
}
export function stripComments(src: string, path: string): string
export function isRadiusLiteral(raw: string): boolean
export function radiusSites(code: string): [number, string][]
export function countRadius(src: string, path: string): number
export function radiusFiles(root: string): string[]
export function scanRadius(root: string): Record<string, number>
export function readRadiusAllowlist(root: string): RadiusAllowlist
export function checkRadius(counts: Record<string, number>, allowlist: RadiusAllowlist): { failures: string[]; improved: string[] }
export function tightenRadiusAllowlist(counts: Record<string, number>, allowlist: RadiusAllowlist): RadiusAllowlist
