import { describe, expect, it } from 'vitest'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { APP_ZONE, BRAND_IS_OURS, CONNECT_BASE, CONNECT_FALLBACKS, DASHBOARD_URL, K2_DEV_TRUST_ENDS_MS, OUR_ZONES, RELAY_HOST, ZONE, ZONE_SUFFIX, boxHost } from './hosts'
import { BRAND_ID } from './brand'
import { SUBDOMAIN_HOST as PUBLISHED_HOST, PLAN_DASHBOARD_URL } from './published-subdomains'
import { SUBDOMAIN_HOST as URLS_HOST } from '@/components/WorkspacePanel/urls-ports'

const HERE = dirname(fileURLToPath(import.meta.url))
const RUST = join(HERE, '../../../crates/k2-client/src/hosts.rs')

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

/** `[zones] <key>` of brand/<id>'s file, else brand/k2's (the default
 *  brand's value is what a brand that leaves it out takes). */
function brandZone(id: string, key: string): string {
  for (const dir of [id, 'k2']) {
    const file = join(HERE, `../../../brand/${dir}/brand.toml`)
    const zones = readFileSync(file, 'utf8').split(/^\[/m).find((t) => t.startsWith('zones]'))
    const m = zones?.match(new RegExp(`^${key} = "([^"]*)"$`, 'm'))
    if (m) return m[1]
  }
  throw new Error(`no [zones] ${key} in brand/${id} or brand/k2`)
}

describe('the renderer hosts module', () => {
  it('holds our zones as the Rust side spells them (less k2.dev in a brand that isn\u2019t ours)', () => {
    const src = readFileSync(RUST, 'utf8')
    const m = src.match(/^const OUR_ZONES: \[&str; \d+\] = \[([^\]]*)\];$/m)
    if (!m) throw new Error(`no OUR_ZONES in ${RUST}`)
    const rust = m[1].split(',').map((z) => z.trim().replace(/^"|"$/g, ''))
    // A brand that isn't ours names nothing under the first (k2.dev).
    expect(OUR_ZONES).toEqual(BRAND_IS_OURS ? rust : rust.slice(1))
  })

  it('holds the zones the Rust side holds, from the brand file', () => {
    // The Rust side reads the brand file's zones.label (ZONE is
    // PRIMARY_ZONE, and the suffix is built from the same field) and
    // zones.app; the renderer reads the same fields through
    // hosts.generated.ts.
    expect(rustConst('ZONE')).toBe('k2_brand::zones::LABEL')
    expect(rustConst('APP_ZONE')).toBe('k2_brand::zones::APP')
    const src = readFileSync(RUST, 'utf8')
    expect(src).toMatch(/^pub const ZONE_SUFFIX: &str = concat!\("\.", k2_brand::box_zone!\(\)\);$/m)
    expect(ZONE).toBe(brandZone(BRAND_ID, 'label'))
    expect(ZONE_SUFFIX).toBe(`.${brandZone(BRAND_ID, 'label')}`)
    expect(APP_ZONE).toBe(brandZone(BRAND_ID, 'app'))
    expect(APP_ZONE).not.toBe(ZONE)
  })

  it('spells the values out, so a change here is seen', () => {
    expect(ZONE_SUFFIX).toBe(`.${ZONE}`)
    if (BRAND_ID === 'k5') {
      expect(DASHBOARD_URL).toBe('https://k5.dev/dashboard')
      expect(RELAY_HOST).toBe('relay.k5.dev')
    }
    if (BRAND_ID === 'k2') {
      expect(DASHBOARD_URL).toBe('https://k2.dev/dashboard')
      expect(RELAY_HOST).toBe('relay.k2.dev')
      expect(ZONE).toBe('k2.dev')
      expect(ZONE_SUFFIX).toBe('.k2.dev')
      expect(APP_ZONE).toBe('app.k2.dev')
      expect(BRAND_IS_OURS).toBe(true)
    }
    if (BRAND_ID === 'k5') {
      // Our second zone: boxes under k5.dev, signing in through app.k5.dev.
      expect(ZONE).toBe('k5.dev')
      expect(APP_ZONE).toBe('app.k5.dev')
      expect(BRAND_IS_OURS).toBe(true)
    }
    if (BRAND_ID === 'xy') {
      expect(ZONE).toBe('box.desk.example.invalid')
      expect(BRAND_IS_OURS).toBe(false)
    }
  })

  it('reads the zones from the generated module, not a copy', () => {
    const src = readFileSync(join(HERE, 'hosts.ts'), 'utf8')
    expect(src).toMatch(/^import \{ APP_ZONE as BRAND_APP_ZONE, BOX_ZONE, BRAND_IS_OURS as IS_OURS \} from '\.\/hosts\.generated'$/m)
    expect(src).not.toMatch(/^export const ZONE = '/m)
  })

  it('holds Connect and its twin under our other zone as the Rust side does', () => {
    const k5 = CONNECT_BASE === 'https://connect.k5.dev'
    if (!BRAND_IS_OURS) {
      expect(CONNECT_FALLBACKS).toEqual([])
      return
    }
    if (!k5) expect(CONNECT_BASE).toBe('https://connect.k2.dev')
    expect(CONNECT_FALLBACKS).toEqual(k5 ? ['https://connect.k2.dev'] : ['https://connect.k5.dev'])
    const src = readFileSync(RUST, 'utf8')
    const m = src.match(/^pub const CONNECT_FALLBACKS: &\[&str\] = if !OURS \{\n\s*&\[\]\n\} else if CONTROL_IN_K5 \{\n\s*&\["([^"]*)"\]\n\} else \{\n\s*&\["([^"]*)"\]\n\};$/m)
    if (!m) throw new Error(`no CONNECT_FALLBACKS in ${RUST}`)
    expect([k5 ? m[1] : m[2]]).toEqual([...CONNECT_FALLBACKS])
    expect(src).toMatch(new RegExp(`^pub const K2_DEV_TRUST_ENDS_UNIX: i64 = ${String(K2_DEV_TRUST_ENDS_MS / 1000).replace(/\B(?=(\d{3})+$)/g, '_')};$`, 'm'))
  })

  it('boxHost adds the zone and nothing else', () => {
    expect(boxHost('acme')).toBe(`acme.${ZONE}`)
    expect(boxHost('app.acme')).toBe(`app.acme.${ZONE}`)
    expect(boxHost('<sub>')).toBe(`<sub>.${ZONE}`)
    expect(boxHost('')).toBe(`.${ZONE}`)
    if (BRAND_ID === 'k2') expect(boxHost('acme')).toBe('acme.k2.dev')
    if (BRAND_ID === 'k5') expect(boxHost('acme')).toBe('acme.k5.dev')
  })

  it('is where the older names take their values from', () => {
    expect(PUBLISHED_HOST).toBe(ZONE)
    expect(URLS_HOST).toBe(ZONE)
    expect(PLAN_DASHBOARD_URL).toBe(DASHBOARD_URL)
  })
})
