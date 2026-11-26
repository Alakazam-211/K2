// Every fixed string the Compliance page shows. One place, so the copy tests
// read them all and the design pass can tune them.
//
// Rules kept here: never spell the product name (PRODUCT_NAME instead);
// never "compliant", "certified" or a release promise; "unknown" says what
// evidence is missing, never "failed"; roles are described by what they are
// for; no "Audit" in a name.

import { PRODUCT_NAME } from '@/lib/brand'
import type { ComplianceStatus } from './compliance-api'

export const COMPLIANCE_PAGE_TITLE = 'Compliance'
// Under the shared hint width (75ch, which in Terminal's code face is 75
// characters), so it never leaves one word alone on a second line.
export const COMPLIANCE_PAGE_HINT = 'Evidence about this server’s own controls, and what each check found.'

export type ComplianceTab = 'report' | 'ledger' | 'auditors' | 'devices'

export const COMPLIANCE_TAB_LABEL: Record<ComplianceTab, string> = {
  report: 'SOC 2 report card',
  ledger: 'Evidence ledger',
  auditors: 'Auditors',
  devices: 'Devices',
}

export const NOT_AVAILABLE_COPY = 'Not available in this version.'

/** The banner, shown in every state. */
export const COMPLIANCE_BANNER =
  'Readiness view. A SOC 2 report is issued only by an independent CPA firm. ‘Pass’ means evidence was found when this check last ran; it is not an audit opinion.'

/** The off state (off by default). Approved wording (2026-11-26). It
 *  reads for everyone: Owners see it beside the Turn on button, others
 *  with COMPLIANCE_OFF_WHO. */
export const COMPLIANCE_OFF_COPY = 'Working toward SOC 2? Turn this on to collect evidence and see what’s missing.'

/** Beside the off copy, for everyone but the Owner: what the role is for. */
export const COMPLIANCE_OFF_WHO = 'Owners choose whether this server collects and keeps compliance evidence.'

export const TURN_ON_LABEL = 'Turn on'
export const TURNING_ON_LABEL = 'Turning on…'

/** On an on-demand run's results while collection is off. */
export const NOT_SAVED_NOTE = 'On-demand check: these results weren’t saved. They stay on this page until you leave it.'

/** The card's heading; "as of" only when there's a time to give (before
 *  the first run there is none). */
export function readinessHeading(server: string, asOf: string | null): string {
  const base = `${PRODUCT_NAME} SOC 2 readiness, ${server}`
  return asOf ? `${base}, as of ${asOf}` : base
}

export const REPORT_CARD_TREE_LABEL = 'SOC 2 report card'

/** What each status means: the tooltip, and screen readers. */
export const STATUS_MEANING: Record<ComplianceStatus, string> = {
  pass: 'Evidence was found when this check last ran.',
  gap: `${PRODUCT_NAME} found evidence this isn’t met.`,
  unknown: 'No usable evidence yet. This doesn’t mean failing.',
}

export const SHOW_LABEL = 'Show'
export const FILTER_ALL = 'All'
export const FILTER_GAPS = 'Gaps'
export const FILTER_UNKNOWN = 'Unknown'

export function passCountText(n: number): string {
  return `${n} pass`
}

export const RUN_CHECKS = 'Run checks'

export function checkingText(done: number, total: number | null): string {
  return total ? `Checking… ${done} of ${total}` : 'Checking…'
}

export function lastRunText(when: string, age: string): string {
  return `Last run ${when} (${age})`
}

export function collectorsFailedText(n: number): string {
  return n === 1 ? '1 collector failed' : `${n} collectors failed`
}

export const RUN_STARTED_NOTE = 'Checks started. The card updates as each one finishes.'
export const RUN_REFUSED = 'The checks couldn’t start.'

/** Agents' groups. The card JSON names a group by id only. */
export const GROUP_TITLE: Record<string, string> = {
  setup: 'Set-up',
  use: `How agents use ${PRODUCT_NAME}`,
  build: 'What agents build',
}

/** Who looks after a check, as the owner column says it. The card keeps
 *  its own values; a value not listed here shows as it comes. */
export const OWNER_LABEL_TEXT: Record<string, string> = {
  platform: 'Software',
  operator: 'You',
  inherited: 'Data centre',
  client: 'You',
  alakazam: 'Hosting provider',
}

export function ownerLabelText(value: string): string {
  return Object.hasOwn(OWNER_LABEL_TEXT, value) ? OWNER_LABEL_TEXT[value] : value
}

export const EVIDENCE_BUTTON = 'Evidence'
export const FIX_PREFIX = 'Fix:'

export const NEVER_RUN_TITLE = 'No evidence yet'
export const NEVER_RUN_COPY = `The first check runs about 5 minutes after ${PRODUCT_NAME} starts.`

export const MEMBER_HEADER =
  'This page shows the checks about your agents and the tools they built. Owners and Admins use it for the whole server.'

export const MEMBER_NO_AGENTS_TITLE = 'You don’t have agents on this server yet'
export const MEMBER_NO_AGENTS = 'Checks about your agents will show here.'

export const LOADING_TITLE = 'Loading the report card…'
export const LOADING_COPY = 'The latest results on this server.'

export const UNREACHABLE_TITLE = 'Can’t reach this server'
export const UNREACHABLE_COPY = `${PRODUCT_NAME} can’t reach this server. Check that it’s running and on your network, then try again.`

export const OLD_SERVER_TITLE = 'This server can’t show a report card'
export const OLD_SERVER_COPY = `Update ${PRODUCT_NAME} on this server, then come back here.`

export const FORBIDDEN_TITLE = 'This report card is for Owners, Admins and Members'
export const FORBIDDEN_COPY = 'Owners and Admins use it for the whole server, and Members for their own agents.'

export const ERROR_TITLE = 'The report card couldn’t load'
export const ERROR_COPY = 'Nothing is lost. Try again in a moment.'

export const TRY_AGAIN = 'Try again'

export const NO_MATCH_COPY = 'No checks match this filter.'

// ── Evidence drawer ───────────────────────────────────────────────

/** The drawer's title. The evidence id goes on its own small line under it. */
export const DRAWER_TITLE = 'Evidence'
export const DRAWER_COLLECTED = 'Collected'
export const DRAWER_FROM = 'From'
export const DRAWER_COLLECTOR = 'Collector'
export const DRAWER_QUERY = 'Query'
export const DRAWER_LABEL = 'Basis'
export const DRAWER_FACTS = 'Facts'
export const DRAWER_RAW = 'Raw'
export const VIEW_RAW = 'View raw'
export const CLOSE = 'Close'
export const SELF_REPORTED_WHY = 'self-reported: an agent without isolation could have written this record'
export const DRAWER_LOADING = 'Loading the evidence…'
export const DRAWER_NONE = 'No evidence is on record for this line yet. Run the checks to collect it.'
export const DRAWER_NOT_FOUND = 'This evidence isn’t on record for you.'
export const DRAWER_ERROR = 'The evidence couldn’t load. Try again in a moment.'
export const FACTS_NONE = 'No facts for this view.'
export const COLLECTOR_DOWN = 'This check reads as unknown until the collector runs.'

export function staleLine(ageHours: number, limitHours: number): string {
  return `Collected ${ageHours} h ago. The limit is ${limitHours} h, so this shows as unknown. Run the checks again.`
}

/** The Settings home chip. */
export function chipText(gaps: number): string {
  return `SOC 2 readiness: ${gaps} ${gaps === 1 ? 'gap' : 'gaps'}`
}
export const CHIP_LABEL = 'Open the SOC 2 report card, filtered to gaps'

/** Dev fixtures picker (dev builds only). */
export const DEV_FIXTURE_LABEL = 'Dev fixture'
export const DEV_FIXTURE_LIVE = 'This server'

export const COMPLIANCE_MANIFEST_DESCRIPTION =
  'SOC 2 readiness: what each check found on this server, and the evidence behind it'
