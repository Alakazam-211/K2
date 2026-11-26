import { describe, expect, it } from 'vitest'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { CONNECT_BASE, CONNECT_FALLBACKS, DASHBOARD_URL, RELAY_HOST, ZONE, ZONE_SUFFIX, boxHost } from './hosts'
import { SUBDOMAIN_HOST as PUBLISHED_HOST, PLAN_DASHBOARD_URL } from './published-subdomains'
import { SUBDOMAIN_HOST as URLS_HOST } from '@/components/WorkspacePanel/urls-ports'

const RUST = join(dirname(fileURLToPath(import.meta.url)), '../../../crates/k2-client/src/hosts.rs')

/** The value of `pub const NAME: &str = "...";` in the Rust hosts module,
 *  or the brand field (`k2_brand::<table>::<FIELD>`) it is read from. */
function rustConst(name: string): string {
  const src = readFileSync(RUST, 'utf8')
  const m = src.match(new RegExp(`^pub const ${name}: &str = (?:"([^"]*)"|([A-Z_][A-Z0-9_]*)|(k2_brand::[a-z_]+::[A-Z_]+));$`, 'm'))
  if (!m) throw new Error(`no pub const ${name} in ${RUST}`)
  if (m[3] !== undefined) return m[3]
  // A const may name another const (ZONE = PRIMARY_ZONE): follow it.
  return m[1] !== undefined ? m[1] : rustConst(m[2])
}

/** brand/k2's `[zones] label`: the zone the Rust side reads. */
function brandZoneLabel(): string {
  const file = join(dirname(fileURLToPath(import.meta.url)), '../../../brand/k2/brand.toml')
  const zones = readFileSync(file, 'utf8').split(/^\[/m).find((t) => t.startsWith('zones]'))
  const m = zones?.match(/^label = "([^"]*)"$/m)
  if (!m) throw new Error(`no [zones] label in ${file}`)
  return m[1]
}

describe('the renderer hosts module', () => {
  it('holds the zone the Rust side holds', () => {
    // The Rust side reads the brand file's zones.label (ZONE is
    // PRIMARY_ZONE, and the suffix is built from the same field).
    expect(rustConst('ZONE')).toBe('k2_brand::zones::LABEL')
    const src = readFileSync(RUST, 'utf8')
    expect(src).toMatch(/^pub const ZONE_SUFFIX: &str = concat!\("\.", k2_brand::box_zone!\(\)\);$/m)
    expect(ZONE).toBe(brandZoneLabel())
    expect(ZONE_SUFFIX).toBe(`.${brandZoneLabel()}`)
  })

  it('spells the values out, so a change here is seen', () => {
    expect(ZONE).toBe('k2.dev')
    expect(ZONE_SUFFIX).toBe('.k2.dev')
    expect(ZONE_SUFFIX).toBe(`.${ZONE}`)
    expect(DASHBOARD_URL).toBe('https://k2.dev/dashboard')
    expect(RELAY_HOST).toBe('relay.k2.dev')
  })

  it('holds Connect and its k5 twin as the Rust side does', () => {
    expect(CONNECT_BASE).toBe('https://connect.k2.dev')
    expect(CONNECT_FALLBACKS).toEqual(['https://connect.k5.dev'])
    const src = readFileSync(RUST, 'utf8')
    const m = src.match(/^pub const CONNECT_FALLBACKS: &\[&str\] = if OURS \{ &\[([^\]]*)\] \} else \{ &\[\] \};$/m)
    if (!m) throw new Error(`no CONNECT_FALLBACKS in ${RUST}`)
    expect(m[1].split(',').map((v) => v.trim().replace(/^"|"$/g, ''))).toEqual([...CONNECT_FALLBACKS])
  })

  it('boxHost adds the zone and nothing else', () => {
    expect(boxHost('acme')).toBe('acme.k2.dev')
    expect(boxHost('app.acme')).toBe('app.acme.k2.dev')
    expect(boxHost('<sub>')).toBe('<sub>.k2.dev')
    expect(boxHost('')).toBe('.k2.dev')
  })

  it('is where the older names take their values from', () => {
    expect(PUBLISHED_HOST).toBe(ZONE)
    expect(URLS_HOST).toBe(ZONE)
    expect(PLAN_DASHBOARD_URL).toBe(DASHBOARD_URL)
  })
})
