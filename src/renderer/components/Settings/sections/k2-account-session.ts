// The k2.dev account session on this computer: its refresh token and email
// in the OS keychain (the access token stays in memory). Moved whole out of
// Settings → Tunnel (K2ConnectSection) so the account card can show on its
// own (K2AccountCard); the keychain items, commands and layouts are
// unchanged.

import { invoke } from '@tauri-apps/api/core'
import { isAirgap } from '@/lib/airgap'
import { refreshSession, type K2Session } from '../lib/k2-account'

// Keychain coordinates for the k2.dev ACCOUNT session. Kept distinct from
// the host-token service (`com.k2so.connect.host-token`) so the two never
// collide. Only the refresh token + email are persisted; the access token
// is memory-only.
const ACCOUNT_KEYCHAIN_SERVICE = 'dev.k2.connect.account'
// Pre-0.40 service name — read fallback only; copied forward on first
// read, never deleted (an un-updated daemon may still read it).
const LEGACY_ACCOUNT_KEYCHAIN_SERVICE = 'com.k2so.connect.account'
// Double-prompt fix: the session is now ONE keychain item — a JSON blob of
// {refreshToken,email} under this single account key — instead of two
// separate items. macOS prompts once per keychain ITEM on first access, so
// one item = one prompt (was two). The OLD two-key layout is still READ as a
// migration fallback (see readAccountSession).
const SESSION_BLOB_KEY = 'session'
// Legacy two-item layout (pre-double-prompt-fix). Read-only fallback.
const SESSION_ACCOUNT_KEY = 'session-refresh-token'
const EMAIL_ACCOUNT_KEY = 'session-email'

interface AccountSession {
  refreshToken: string
  email: string
}

// ── Account keychain helpers (refresh token + email only) ───────────────
// Best-effort + Tauri-only; they no-op (resolve) in the vitest/web env.

// Double-prompt fix: persist the WHOLE session as ONE keychain item (a JSON
// blob) under SESSION_BLOB_KEY. One item ⇒ macOS prompts once on first
// access (was two — refresh-token + email — so two prompts). On a fresh
// write we also clear any stale OLD two-item layout so a later read can't
// resurrect a superseded refresh token.
export async function saveAccountSession(refreshToken: string, email: string): Promise<void> {
  try {
    // Route through the dedicated command that stamps the trusted-application
    // ACL up front (macOS) so the daemon's first read of this item never
    // raises a login-keychain prompt. On non-macOS it writes the identical
    // blob via keyring. Either way the stored bytes match readAccountSession's
    // expected shape ({ refreshToken, email } under the current service/blob).
    await invoke('k2_account_session_set', { refreshToken, email })
    // Best-effort cleanup of the superseded two-item layout (both services).
    for (const service of [ACCOUNT_KEYCHAIN_SERVICE, LEGACY_ACCOUNT_KEYCHAIN_SERVICE]) {
      try { await invoke('k2_secret_delete', { service, account: SESSION_ACCOUNT_KEY }) } catch { /* idempotent */ }
      try { await invoke('k2_secret_delete', { service, account: EMAIL_ACCOUNT_KEY }) } catch { /* idempotent */ }
    }
  } catch {
    /* keychain unavailable — session stays in memory for this run */
  }
}

// Read the persisted session. The PRIMARY read goes through
// k2_account_session_get — on macOS that's the daemon's `security`-CLI
// reader, the only prompt-free way to read an item the `security` CLI
// created: the CLI-created item's `apple-tool:` partition list blocks
// in-process keyring reads from the signed app REGARDLESS of the -T ACL,
// and the rotation writer re-creates the item so an "Always Allow" grant
// never sticks (the 0.40.31 visit-the-page-reprompt regression). It also
// already probes every layout (current blob → legacy blob → bare keys).
// The keyring fallbacks below only matter off-macOS / for app-created
// legacy items, both of which read silently.
export async function readAccountSession(): Promise<AccountSession | null> {
  try {
    // 1. Primary: the dedicated command (CLI-read on macOS, keyring blob
    // read elsewhere). Same JSON blob shape either way.
    const primary = await invoke<string | null>('k2_account_session_get')
    if (primary) {
      try {
        const parsed = JSON.parse(primary) as Partial<AccountSession>
        if (parsed && typeof parsed.refreshToken === 'string' && parsed.refreshToken) {
          return { refreshToken: parsed.refreshToken, email: parsed.email ?? '' }
        }
      } catch { /* corrupt blob — fall through to the layouts below */ }
    }
    // 2. Legacy-service single-item blob via keyring (app-created in the
    // pre-rebrand era ⇒ silent). The CURRENT service is deliberately NOT
    // probed via keyring here: on macOS that item is CLI-created and a
    // keyring read of it is exactly the prompt this function exists to
    // avoid — and step 1 already covered it on every platform.
    {
      const raw = await invoke<string | null>('k2_secret_get', { service: LEGACY_ACCOUNT_KEYCHAIN_SERVICE, account: SESSION_BLOB_KEY })
      if (raw) {
        try {
          const parsed = JSON.parse(raw) as Partial<AccountSession>
          if (parsed && typeof parsed.refreshToken === 'string' && parsed.refreshToken) {
            const sess: AccountSession = { refreshToken: parsed.refreshToken, email: parsed.email ?? '' }
            // Migrate the legacy-service blob forward to the current service.
            await saveAccountSession(sess.refreshToken, sess.email)
            return sess
          }
        } catch { /* corrupt blob — fall through to the two-item layout */ }
      }
    }
    // 3. OLD two-item layout, current service then legacy rebrand service
    // (all app-created via keyring in their era ⇒ silent reads).
    for (const service of [ACCOUNT_KEYCHAIN_SERVICE, LEGACY_ACCOUNT_KEYCHAIN_SERVICE]) {
      const refreshToken = await invoke<string | null>('k2_secret_get', { service, account: SESSION_ACCOUNT_KEY })
      if (refreshToken) {
        const email = (await invoke<string | null>('k2_secret_get', { service, account: EMAIL_ACCOUNT_KEY })) ?? ''
        const sess: AccountSession = { refreshToken, email }
        // Migrate forward: write the single blob + delete the old items.
        await saveAccountSession(sess.refreshToken, sess.email)
        return sess
      }
    }
    return null
  } catch {
    return null
  }
}

/**
 * A fresh k2.dev access token from the stored account session, or null when
 * no one is signed in (or the refresh fails, or air-gap is on). Used by
 * Settings → Compute's one-click pairing. Persists a rotated refresh token
 * exactly like the Tunnel panel's restore does. Never clears the stored
 * session: signing out stays the Tunnel panel's job.
 */
export async function getAccountAccessToken(): Promise<string | null> {
  if (isAirgap()) return null
  const stored = await readAccountSession()
  if (!stored) return null
  let fresh: K2Session
  try {
    fresh = await refreshSession(stored.refreshToken)
  } catch {
    return null
  }
  if (fresh.refreshToken !== stored.refreshToken || fresh.email !== stored.email) {
    await saveAccountSession(fresh.refreshToken, fresh.email)
  }
  return fresh.accessToken
}

export async function clearAccountSession(): Promise<void> {
  // Sign-out clears the single blob AND the legacy two-item layout under
  // BOTH service names — leaving any copy behind would silently re-sign-in
  // via the migration fallback above. The dedicated command deletes via the
  // `security` CLI on macOS (a keyring delete of the CLI-created blob could
  // prompt — same partition-list story as readAccountSession) and via
  // keyring elsewhere; the keyring sweep after it is belt-and-braces for
  // any stray app-created leftovers and is silent once the command ran.
  try { await invoke('k2_account_session_clear') } catch { /* fall through to the sweep */ }
  for (const service of [ACCOUNT_KEYCHAIN_SERVICE, LEGACY_ACCOUNT_KEYCHAIN_SERVICE]) {
    for (const account of [SESSION_BLOB_KEY, SESSION_ACCOUNT_KEY, EMAIL_ACCOUNT_KEY]) {
      try {
        await invoke('k2_secret_delete', { service, account })
      } catch { /* idempotent */ }
    }
  }
}
