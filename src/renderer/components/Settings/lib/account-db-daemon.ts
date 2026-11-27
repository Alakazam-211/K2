// account-db-daemon.ts — where this window's k2.dev account calls go.
//
// 0.46.6: the account server address can be set (`connectDbUrl` setting or
// K2_CONNECT_DB_URL on the daemon); the default is unchanged. The LOCAL
// daemon resolves it (`k2_core::connect_db`) and reports it as
// `accountDbUrl` on GET /cli/tunnel/config. App.tsx installs this loader
// once, so the account calls in `k2-account.ts` go to the same server as the
// daemon's own lease loop. Local daemon only, like the Tunnel panel: the
// account session lives on this machine.

import { getLocalDaemonWs, daemonHttpBase, invalidateDaemonWs } from '@/kessel/daemon-ws'
import { withRemoteRetry } from '@/lib/remote-retry'
import { setAccountDbBaseLoader, setAccountDbGuard, type AccountDbCheck } from './k2-account'
import { PRODUCT_NAME } from '@/lib/brand'

/** Ask the local daemon which account server to use. `null` = a daemon
 *  too old to say (it has no override, so the default is right). `''` =
 *  the daemon has none (`accountDbSource: none`: its brand lists no
 *  account database and no override names one). Throws when the daemon
 *  can't be asked: the caller must not guess a host. */
export async function accountDbBaseFromDaemon(): Promise<string | null> {
  const res = await withRemoteRetry(async () => {
    const send = async (): Promise<Response> => {
      const creds = await getLocalDaemonWs()
      return fetch(`${daemonHttpBase(creds)}/cli/tunnel/config?token=${creds.token}`, { method: 'GET' })
    }
    const first = await send()
    if (first.status !== 403) return first
    invalidateDaemonWs()
    return send()
  }, { onRetry: invalidateDaemonWs })
  if (!res.ok) throw new Error(`${PRODUCT_NAME} answered HTTP ${res.status}`)
  const cfg = (await res.json()) as { accountDbUrl?: unknown; accountDbSource?: unknown }
  if (cfg.accountDbSource === 'none') return ''
  return typeof cfg.accountDbUrl === 'string' && cfg.accountDbUrl.trim() ? cfg.accountDbUrl : null
}

/** 0.46.19: have the local daemon check its account server now (`GET
 *  /cli/tunnel/account-db?check=1`, connect-db-guard-v1). Throws when the
 *  daemon can't be asked or is too old to check: the caller then sends
 *  nothing to a base that needs the check. */
export async function accountDbCheckFromDaemon(): Promise<AccountDbCheck> {
  const res = await withRemoteRetry(async () => {
    const send = async (): Promise<Response> => {
      const creds = await getLocalDaemonWs()
      return fetch(`${daemonHttpBase(creds)}/cli/tunnel/account-db?check=1&token=${creds.token}`, { method: 'GET' })
    }
    const first = await send()
    if (first.status !== 403) return first
    invalidateDaemonWs()
    return send()
  }, { onRetry: invalidateDaemonWs })
  if (res.status === 404) throw new Error(`this ${PRODUCT_NAME} is too old to check the account server; update it`)
  if (!res.ok) throw new Error(`${PRODUCT_NAME} answered HTTP ${res.status}`)
  const v = (await res.json()) as { url?: unknown; check?: { ok?: unknown; error?: unknown } }
  if (typeof v.url !== 'string' || !v.check || typeof v.check.ok !== 'boolean') {
    throw new Error(`${PRODUCT_NAME} gave no account server check`)
  }
  return {
    url: v.url,
    ok: v.check.ok,
    error: typeof v.check.error === 'string' ? v.check.error : null,
  }
}

/** Route this window's account calls through the daemon's answer, and its
 *  check of that server. */
export function installAccountDbBaseLoader(): void {
  setAccountDbBaseLoader(accountDbBaseFromDaemon)
  setAccountDbGuard(accountDbCheckFromDaemon)
}
