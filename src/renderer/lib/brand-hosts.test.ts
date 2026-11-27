// The renderer's host golden: every host value the renderer holds, and the
// sign-in URL for a table of hosts, one `name<TAB>value` line each for the
// brand in lib/brand.generated.ts, compared with
// __fixtures__/brand-hosts/<brand id>.txt. The Rust side has its own
// goldens (crates/k2-client/tests/brand_hosts.rs says what they are for).
//
// Another brand's golden: write that brand's module, run this file, and put
// the committed module back:
//
//   node scripts/brand-values.mjs renderer --brand brand/xy
//   npx vitest run src/renderer/lib/brand-hosts.test.ts
//   node scripts/brand-values.mjs renderer
//
// A brand with no golden fails. BRAND_HOSTS_BLESS=1 writes the golden for
// the brand in the module instead of comparing; read the diff before
// committing it.

import { describe, expect, it } from 'vitest'
import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { BRAND_ID, HOSTED_ZONES, INFRA_ZONE, PUBLIC_SITE } from './brand'
import { CONNECT_BASE, CONNECT_FALLBACKS, DASHBOARD_URL, RELAY_HOST, ZONE, ZONE_SUFFIX, boxHost } from './hosts'
import { k2DevApexLabel, loginUrlFor } from './login-url'
import { PLAN_DASHBOARD_URL, SUBDOMAIN_HOST as PUBLISHED_HOST, previewHost } from './published-subdomains'
import { SUBDOMAIN_HOST as URLS_HOST, nestedPublicUrl } from '@/components/WorkspacePanel/urls-ports'
import { COMPUTE_ENROLL_TICKET_URL } from '@/components/Settings/lib/compute-account'
import { controllerSub } from '@/components/Settings/lib/compute-machines'
import { DEFAULT_ACCOUNT_DB_URL } from '@/components/Settings/lib/k2-account'

const GOLDENS = join(dirname(fileURLToPath(import.meta.url)), '__fixtures__/brand-hosts')

/** The sample label the derived hosts are built for. */
const LABEL = 'alex'

/** The hosts the sign-in rule is asked about. */
const LOGIN_HOSTS = [
  `https://${LABEL}.k2.dev`,
  `https://${LABEL.toUpperCase()}.K2.DEV`,
  `https://${LABEL}.app.k2.dev`,
  `https://${LABEL}.k5.dev`,
  'https://a.b.k2.dev',
  'https://app.k2.dev',
  'https://www.k2.dev',
  `http://${LABEL}.k2.dev`,
  'http://192.168.1.50:60710',
  'https://desk.example.com',
]

function list(v: readonly string[]): string {
  return v.length ? v.join(',') : '(empty)'
}

function opt(v: string | null): string {
  return v ?? '(none)'
}

function dump(): string {
  const rows: [string, string][] = [
    ['brand.BRAND_ID', BRAND_ID],
    ['brand.PUBLIC_SITE', PUBLIC_SITE],
    ['brand.INFRA_ZONE', INFRA_ZONE],
    ['brand.HOSTED_ZONES', list(HOSTED_ZONES)],
    ['hosts.ZONE', ZONE],
    ['hosts.ZONE_SUFFIX', ZONE_SUFFIX],
    [`hosts.boxHost(${LABEL})`, boxHost(LABEL)],
    ['hosts.DASHBOARD_URL', DASHBOARD_URL],
    ['hosts.RELAY_HOST', RELAY_HOST],
    ['hosts.CONNECT_BASE', CONNECT_BASE],
    ['hosts.CONNECT_FALLBACKS', list(CONNECT_FALLBACKS)],
    ['published-subdomains.SUBDOMAIN_HOST', PUBLISHED_HOST],
    ['published-subdomains.PLAN_DASHBOARD_URL', PLAN_DASHBOARD_URL],
    [`published-subdomains.previewHost(web, ${LABEL}, null)`, previewHost('web', LABEL, null)],
    ['urls-ports.SUBDOMAIN_HOST', URLS_HOST],
    [`urls-ports.nestedPublicUrl(web, ${LABEL}, null)`, opt(nestedPublicUrl('web', LABEL, null))],
    ['compute-account.COMPUTE_ENROLL_TICKET_URL', COMPUTE_ENROLL_TICKET_URL],
    [`compute-machines.controllerSub(https://${LABEL}.k2.dev)`, opt(controllerSub(`https://${LABEL}.k2.dev`))],
    [`compute-machines.controllerSub(https://${LABEL}.k5.dev)`, opt(controllerSub(`https://${LABEL}.k5.dev`))],
    ['k2-account.DEFAULT_ACCOUNT_DB_URL', opt(DEFAULT_ACCOUNT_DB_URL || null)],
  ]
  for (const host of LOGIN_HOSTS) {
    rows.push([`login-url.k2DevApexLabel(${host})`, opt(k2DevApexLabel(host))])
    rows.push([`login-url.loginUrlFor(${host})`, loginUrlFor(host)])
  }
  for (const [name, value] of rows) {
    if (/[\t\n]/.test(name) || /[\t\n]/.test(value)) throw new Error(`a tab or a newline in ${name}: ${value}`)
  }
  return rows.map(([name, value]) => `${name}\t${value}\n`).join('')
}

describe('the renderer host golden', () => {
  it(`holds the host values of brand ${BRAND_ID}`, () => {
    const file = join(GOLDENS, `${BRAND_ID}.txt`)
    const have = dump()
    if (process.env.BRAND_HOSTS_BLESS === '1') {
      writeFileSync(file, have)
      return
    }
    if (!existsSync(file)) {
      throw new Error(`no host golden for brand ${BRAND_ID} at ${file}; write it with BRAND_HOSTS_BLESS=1 and review it`)
    }
    expect(have).toBe(readFileSync(file, 'utf8'))
  })
})
