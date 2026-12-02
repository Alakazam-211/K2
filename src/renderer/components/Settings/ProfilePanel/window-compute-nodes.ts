// The window's server's compute nodes, for Your computers: the same read
// Settings → Compute makes (`fetchComputeNodes`, GET /cli/compute/nodes on
// the window's server), on the same rhythm while the page is open: on
// open, on a server switch, every 5 s while the window shows, and when the
// daemon says compute changed.

import { useCallback, useEffect, useRef, useState } from 'react'
import { useConnectHostStore } from '@/stores/connect-host'
import { computeErrorInfo, fetchComputeNodes, isComputeDisabled, type ComputeNodesList } from '../sections/compute-api'
import { onComputeSync } from '../sections/compute-packages-api'

const POLL_MS = 5000

export type WindowComputeNodes =
  | { kind: 'loading' }
  | { kind: 'disabled' }
  | { kind: 'error'; reason: string }
  | { kind: 'ready'; list: ComputeNodesList }

function reasonOf(err: unknown): string {
  const { code, hint } = computeErrorInfo(err)
  if (hint) return hint
  if (code) return code.replace(/_/g, ' ')
  return err instanceof Error ? err.message : String(err)
}

function isHostSwitched(err: unknown): boolean {
  return err instanceof Error && err.name === 'HostSwitchedError'
}

export function useWindowComputeNodes(): { state: WindowComputeNodes; refresh: () => Promise<void> } {
  const activeHost = useConnectHostStore((s) => s.activeHost)
  const [state, setState] = useState<WindowComputeNodes>({ kind: 'loading' })
  const mounted = useRef(true)
  const inflight = useRef(false)

  const refresh = useCallback(async (): Promise<void> => {
    if (inflight.current) return
    inflight.current = true
    try {
      const list = await fetchComputeNodes()
      if (mounted.current) setState({ kind: 'ready', list })
    } catch (err) {
      if (!mounted.current || isHostSwitched(err)) return
      setState(isComputeDisabled(err) ? { kind: 'disabled' } : { kind: 'error', reason: reasonOf(err) })
    } finally {
      inflight.current = false
    }
  }, [])

  useEffect(() => {
    mounted.current = true
    setState({ kind: 'loading' })
    void refresh()
    const id = setInterval(() => {
      if (typeof document !== 'undefined' && document.visibilityState === 'hidden') return
      void refresh()
    }, POLL_MS)
    return () => {
      mounted.current = false
      clearInterval(id)
    }
  }, [refresh, activeHost])

  useEffect(() => onComputeSync(() => void refresh()), [refresh])

  return { state, refresh }
}
