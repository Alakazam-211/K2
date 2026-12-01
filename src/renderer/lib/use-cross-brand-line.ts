// The sign-in screens' line for a server of another brand (0.46.20):
// "Signing in to <host> (<product>)", once the server's `/boot-status` has
// named a sign-in edge this app accepts (lib/cross-brand-signin). Null for
// every other host, and while it is being read. Hosts outside the built-in
// zone list read nothing.

import { useEffect, useState } from 'react'
import { resolveCrossBrandLogin, signingInLine } from './cross-brand-signin'

export function useCrossBrandLine(hostBaseUrl: string | null, hostname: string): string | null {
  const [line, setLine] = useState<string | null>(null)
  useEffect(() => {
    setLine(null)
    if (!hostBaseUrl) return
    let live = true
    void resolveCrossBrandLogin(hostBaseUrl).then((plan) => {
      if (live && plan.kind === 'edge') setLine(signingInLine(hostname, plan.productName))
    })
    return () => {
      live = false
    }
  }, [hostBaseUrl, hostname])
  return line
}
