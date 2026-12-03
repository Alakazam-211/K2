// Is a page that exists in both modes of the Home | Server bar (Projects,
// Tickets) showing Home's across-servers view right now
// (prd-home-cross-server-projects-tickets-v1)? Only with the bar's switch on
// (`k2.nav.homeServer`), more than one server (the bar has its toggle), and
// the window in Home mode. Otherwise the page is today's, for this window's
// server.

import { modeForSpot, useHomeServerNav, useNavModeStore, type NavSpot } from '@/stores/nav-mode'
import { useConnectHostStore } from '@/stores/connect-host'
import { openableHosts } from '@/lib/voice-chat-only'

export function useHomePageMode(spot: Extract<NavSpot, 'projects' | 'feedback'>): boolean {
  const on = useHomeServerNav()
  const mode = useNavModeStore((s) => modeForSpot(spot, s.mode))
  const oneServer = useConnectHostStore((s) => openableHosts(s.hosts).length === 0)
  return on && !oneServer && mode === 'home'
}
