// Settings → Vault client (prd-k2-vault-v1 §15, §16.1, §22.3). Thin over
// `/cli/vault/*` on the window's server. Values only ever travel in POST
// bodies (`valueB64`); nothing here keeps one.

import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'

export interface VaultCounts {
  user: number
  system: number
  disabled: number
  grants: number
  pendingRequests: number
  rotateDue: number
}

export interface VaultStatus {
  open: boolean
  error?: { code: string; hint: string }
  keyHome?: string
  keyHomeLabel?: string
  rollbackGuard?: string
  rollback?: boolean
  tamper?: string
  /** `confirmed` | `unconfirmed` */
  recovery?: string
  recoveryConfirmedAt?: string | null
  /** A vault confirm password is set. */
  confirmPassword?: boolean
  counts?: VaultCounts
  /** The per-box honest sentence (§18). */
  honest?: string
  agentsCanRead?: string
  adopted?: { store: string; moved: number; kept: number; errors: unknown }[]
  legacyCopies?: string
  /** Present while recovery isn't confirmed: the person-only instruction. */
  recoveryHint?: string
  /** The one vault setup form, as the server sees this caller (0.47.0).
   *  Absent from an older daemon: the form then learns from the error
   *  codes. */
  setupForm?: VaultSetupForm
}

/** `mayAnswer`: an Owner (the owner token or an Owner login). `ownerLogins`:
 *  empty on a brand-new server (the form makes the first one), one name
 *  (shown, not sent), or several (a picker, sent as `ownerLogin`). `why`:
 *  the one line for anyone else. `whyOwnerNames`: the Owner logins to ask,
 *  for a signed-in Admin. `lockoutSeconds`: present while the password check
 *  is locked for this caller. `minPasswordLen`: the sign-in password's
 *  shortest length; `minVaultPasswordLen`: the vault password's. Read
 *  these four only through the helpers below. */
export interface VaultSetupForm {
  mayAnswer: boolean
  ownerLogins?: string[]
  why?: string
  whyOwnerNames?: string[]
  lockoutSeconds?: number
  minPasswordLen?: number
  minVaultPasswordLen?: number
}

/** `recovery/show-once`: the phrase, shown once; `checkWords` are 1-based. */
export interface VaultRecoveryChallenge {
  id: string
  phrase: string
  checkWords: number[]
  recipient: string
  note?: string
}

export interface VaultHostDisplay {
  origin: string
  unicode: string
  mixedScript: boolean
}

export interface VaultSecret {
  id: string
  /** `user` | `system` */
  namespace: string
  scope: { kind: string; id?: string }
  name: string
  kind: string
  provider?: string
  hosts: string[]
  defaultDelivery: string
  deliveryCeiling: string
  origin: string
  createdBy: string
  humanGiven: boolean
  latestVersion: number
  /** `active` | `disabled` | `destroyed` */
  status: string
  rotateEveryDays?: number | null
  description?: string
  expiresAt?: string | null
  createdAt?: string
  updatedAt?: string
  ref?: string | null
  agentCanSee: boolean
  /** One of K2's own secrets the Owner or an Admin may reveal with a
   *  confirm (Sew's recovery key, `sew-recovery-key`). */
  personReveal?: boolean
  /** The workspace's handle, for workspace scope. */
  workspace?: string
  hostsDisplay?: VaultHostDisplay[]
  /** A copy another agent sent (`origin` = `handoff:<delivery id>`, 0.46.1):
   *  who sent it and when. Names only. */
  handoff?: { deliveryId: string; from: string; at?: string | null; decidedBy?: string | null } | null
}

export interface VaultAuditRow {
  seq: number
  ts: string
  secretId?: string | null
  version?: number | null
  action: string
  actor: string
  consumer?: string | null
  targetHost?: string | null
  outcome: string
  count: number
}

export interface VaultGrant {
  id: string
  consumerLabel?: string
  delivery?: string
  [k: string]: unknown
}

export interface VaultRequest {
  cardId: string
  workspaceId: string
  requestedBy: string
  name: string
  kind: string
  proposedScope: string
  proposedHosts: string[]
  proposedDelivery: string
  prompt: string
  /** `pending` | `set` | `void` | `expired` */
  status: string
  answeredBy?: string | null
  createdAt: string
  answeredAt?: string | null
}

export interface VaultPreset {
  id: string
  label: string
  hosts: string[]
  dst: string
  fmt: string
}

/** UTF-8 → base64, for `valueB64`. */
export function toBase64(text: string): string {
  const bytes = new TextEncoder().encode(text)
  let bin = ''
  for (const b of bytes) bin += String.fromCharCode(b)
  return btoa(bin)
}

/** base64 → UTF-8 text (a revealed value). */
export function fromBase64(b64: string): string {
  const bin = atob(b64)
  const bytes = Uint8Array.from(bin, (c) => c.charCodeAt(0))
  return new TextDecoder().decode(bytes)
}

const scope = () => primaryScope()

/** The one vault setup form (0.47.0). */
export interface VaultPasswordSetBody {
  /** The new vault password. */
  password: string
  /** The Owner's own sign-in password. */
  ownerPassword: string
  /** Which Owner login, or the first one's name on a brand-new server. */
  ownerLogin?: string
}

/** The one line for anyone but an Owner (the daemon's `owner_only`). */
export const ONLY_AN_OWNER = 'Only an Owner can set up the vault.'
/** The same line once the vault password is set. */
export const ONLY_AN_OWNER_CHANGE = 'Only an Owner can change the vault password.'

const positiveInt = (n: unknown): number | null => (typeof n === 'number' && Number.isInteger(n) && n > 0 ? n : null)

/** The vault password's shortest length: the server's, else 10. */
export function vaultPasswordMinLen(form?: VaultSetupForm): number {
  return positiveInt(form?.minVaultPasswordLen) ?? 10
}

/** The sign-in password's shortest length, only when the server says. */
export function signInPasswordMinLen(form?: VaultSetupForm): number | null {
  return positiveInt(form?.minPasswordLen)
}

/** The Owner logins someone who isn't an Owner can ask, if the server says. */
export function ownersToAsk(form?: VaultSetupForm): string[] {
  const names = form?.whyOwnerNames
  return Array.isArray(names) ? names.filter((n): n is string => typeof n === 'string' && n.trim() !== '') : []
}

/** Seconds to wait before the next try, from a status `setupForm` (where
 *  the server sends it), or from a refusal's error object or body should
 *  one ever carry it; else null. */
export function lockoutSecondsOf(from: unknown): number | null {
  const pick = (o: unknown): number | null => {
    const n = o && typeof o === 'object' ? (o as { lockoutSeconds?: unknown }).lockoutSeconds : undefined
    return typeof n === 'number' && Number.isFinite(n) && n > 0 ? n : null
  }
  if (!from || typeof from !== 'object') return null
  const body = (from as { body?: unknown }).body
  return pick(from) ?? pick((from as { details?: unknown }).details) ?? pick(body) ?? pick(body && typeof body === 'object' ? (body as { error?: unknown }).error : null)
}

/** "sam", "sam or kim", "sam, kim or lee". */
function orList(names: string[]): string {
  return names.length < 2 ? names.join('') : `${names.slice(0, -1).join(', ')} or ${names[names.length - 1]}`
}

/** The line for anyone but an Owner, by whether the vault password is set,
 *  with whom to ask when the server names them. */
export function ownerOnlyLine(passwordSet: boolean, form?: VaultSetupForm): string {
  const names = ownersToAsk(form)
  return `${passwordSet ? ONLY_AN_OWNER_CHANGE : ONLY_AN_OWNER}${names.length > 0 ? ` Ask ${orList(names)}.` : ''}`
}

/** The notice after the vault password is saved. `created`: the Owner
 *  login the form made on a brand-new server (this app stays as it was;
 *  the login is for signing in elsewhere). */
export function vaultPasswordSavedText(created?: string): string {
  return created
    ? `Vault password set. You’re this server’s Owner: sign in as ${created} with your sign-in password on the web app, a phone or another computer.`
    : 'Vault password set.'
}

export interface VaultConfirmFinishBody {
  action: string
  secretId?: string
  method: string
  password?: string
  /** `owner-login-password` only: which owner login. */
  username?: string
  label?: string
}

/** A fresh owner confirm on one server's vault (0.46.5: App Approvals
 *  approves another server's request with THAT server's confirm). The
 *  token only works on the server that minted it. */
export function vaultConfirmOn(s: ServerScope) {
  return {
    start: (action: string, secretId?: string) =>
      daemonCliPost<{ methods: string[]; expiresIn: number; server?: string | null; login?: string | null }>(
        s,
        'vault/confirm/start',
        secretId !== undefined ? { action, secretId } : { action },
      ),
    finish: (body: VaultConfirmFinishBody) =>
      daemonCliPost<{ token: string; expiresIn: number }>(s, 'vault/confirm/finish', body),
  }
}

export const vaultApi = {
  status: () => daemonCliGet<VaultStatus>(scope(), 'vault/status'),
  list: async (opts: { system?: boolean } = {}): Promise<VaultSecret[]> => {
    const r = await daemonCliGet<{ secrets?: VaultSecret[] }>(scope(), 'vault/list', opts.system ? { system: 1 } : undefined)
    return Array.isArray(r?.secrets) ? r.secrets : []
  },
  show: (id: string) =>
    daemonCliGet<{ secret: VaultSecret; grants: VaultGrant[]; audit: VaultAuditRow[] }>(scope(), 'vault/show', { id }),
  requests: async (): Promise<VaultRequest[]> => {
    const r = await daemonCliGet<{ requests?: VaultRequest[] }>(scope(), 'vault/requests')
    return Array.isArray(r?.requests) ? r.requests : []
  },
  presets: async (): Promise<VaultPreset[]> => {
    const r = await daemonCliGet<{ presets?: VaultPreset[] }>(scope(), 'vault/presets')
    return Array.isArray(r?.presets) ? r.presets : []
  },
  set: (body: {
    name: string
    scope: 'workspace' | 'server'
    workspace?: string
    valueB64: string
    preset?: string
    hosts?: string[]
    delivery?: string
    kind?: string
    mode?: 'create'
  }) => daemonCliPost<{ ok: boolean; ref?: string; trimmed?: boolean }>(scope(), 'vault/set', body),
  policy: (body: {
    id: string
    addHosts?: string[]
    removeHosts?: string[]
    delivery?: string
    ceiling?: string
  }) => daemonCliPost<{ ok: boolean; secret: VaultSecret }>(scope(), 'vault/policy', body),
  /** A share they can read (`file`, `env`, `api`) from the owner token needs a
   *  `grant-read` confirm bound to the secret (VC-B2), like reveal. */
  grant: (body: { id: string; to: string; as?: string; confirmToken?: string }) =>
    daemonCliPost<{ ok: boolean }>(scope(), 'vault/grant', body),
  rotate: (body: { id: string; valueB64: string }) =>
    daemonCliPost<{ ok: boolean; version: number; trimmed?: boolean }>(scope(), 'vault/rotate', body),
  disable: (id: string) => daemonCliPost<{ ok: boolean }>(scope(), 'vault/disable', { id }),
  enable: (id: string) => daemonCliPost<{ ok: boolean }>(scope(), 'vault/enable', { id }),
  destroy: (id: string) => daemonCliPost<{ ok: boolean }>(scope(), 'vault/destroy', { id, yes: true }),
  confirmStart: (action: string, secretId?: string) => vaultConfirmOn(scope()).start(action, secretId),
  confirmFinish: (body: VaultConfirmFinishBody) => vaultConfirmOn(scope()).finish(body),
  /** Make a recovery key and show it once (needs a `recovery-setup` confirm from the app). */
  recoveryShowOnce: (confirmToken: string) =>
    daemonCliPost<VaultRecoveryChallenge>(scope(), 'vault/recovery/show-once', { confirmToken }),
  /** Type back the check words; on success the key is the vault's recovery key. */
  recoveryConfirm: (id: string, words: string[]) =>
    daemonCliPost<{ ok: boolean; recovery: string; recipient: string }>(scope(), 'vault/recovery/confirm', { id, words }),
  /** Set up (or change) the vault password (0.47.0, Rosson 12-05): an Owner
   *  only, in one form: the new vault password and the Owner's own sign-in
   *  password together, one request. `ownerLogin` names the Owner login
   *  when the server has several, or, on a brand-new server with none,
   *  the name the server makes the first Owner login with. Never a
   *  vault/confirm/* step. */
  setPassword: (body: VaultPasswordSetBody) =>
    daemonCliPost<{ ok: boolean; note?: string; ownerLoginCreated?: string }>(
      scope(),
      'vault/confirm-password/set',
      body.ownerLogin ? { password: body.password, ownerPassword: body.ownerPassword, ownerLogin: body.ownerLogin } : { password: body.password, ownerPassword: body.ownerPassword },
    ),
  reveal: (id: string, confirmToken: string) =>
    daemonCliPost<{ valueB64: string; version: number }>(scope(), 'vault/reveal', { id, confirmToken }),
}
