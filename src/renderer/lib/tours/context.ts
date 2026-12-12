// What a step's `when` can know about this window, read once when a tour
// starts. Every source is the one the app itself uses to draw that part:
//
//  - role: `auth/whoami` through `fetchViewerRole` (Presence), the same
//    cached read the Mail tab and the kick button use. A Voice & Chat login
//    or an unreadable answer is null.
//  - web: `isWebClient()` (lib/is-web); multiHost: `webFeatures.multiHost`
//    (the server switcher exists only on the desktop app).
//  - mail: `mailTabShownFor(role, fetchMailPresence())` (Mail/mail-tab), the
//    rule the top bar's Mail tab follows.
//  - orgChart: `useSettingsStore.orgChart`, the switch the Org Chart tab
//    reads.
//  - homeServerNav: `homeServerNavOn()` (stores/nav-mode), the bar switch
//    (off in Focus and ticket windows and on the hosted web).
//  - oneServer: no other server saved (`openableHosts(hosts)` is empty), the
//    same test NavLeft makes to draw one list with no Home | Server toggle.
//  - leadAdminAgent: for an Owner only, `leadIsAdminAgent()` (live.ts): the
//    lead agent is on `GET /cli/admin-agent/list`, the read the agent
//    panel's admin-agent switch makes.

import type { TourContext } from './types'
import { fetchViewerRole } from '@/components/Presence/PresenceKickButton'
import { fetchMailPresence, mailRoleAllows, mailTabShownFor } from '@/components/Mail/mail-tab'
import { isWebClient } from '@/lib/is-web'
import { webFeatures } from '@/web/features'
import { useSettingsStore } from '@/stores/settings'
import { homeServerNavOn } from '@/stores/nav-mode'
import { useConnectHostStore } from '@/stores/connect-host'
import { openableHosts } from '@/lib/voice-chat-only'
import { leadIsAdminAgent } from './live'

export async function readTourContext(): Promise<TourContext> {
  const role = await fetchViewerRole().catch(() => null)
  const mail = mailRoleAllows(role) ? mailTabShownFor(role, await fetchMailPresence()) : false
  return {
    role,
    web: isWebClient(),
    multiHost: webFeatures.multiHost,
    mail,
    orgChart: useSettingsStore.getState().orgChart === true,
    homeServerNav: homeServerNavOn(),
    oneServer: openableHosts(useConnectHostStore.getState().hosts).length === 0,
    leadAdminAgent: role === 'owner' ? await leadIsAdminAgent() : false,
  }
}
