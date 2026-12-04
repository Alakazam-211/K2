// The Settings cog's role-aware parts (the Settings split, behind
// `k2.settings.profilePanel`). The rules are in settings-role-filter.ts.
//
//   - useCogRole: your role on the picked server, or "off" with the switch
//     off. Read with the switch only: off, no extra request is made.
//   - CogRoleFoot: mounted under the nav while the switch is on. It reads
//     the role (useActiveHostRole, the read the role-gated pages use) and,
//     for a Member, says "Your admins manage the rest".
//   - CogServerTitle: the nav's title, the picked server drawn the way the
//     server picker draws it (its icon, whose LEDs are the status light,
//     then its name).
//   - useCogSectionFallback: the open page is hidden for your role (a deep
//     link): open the first page you can see.
//
// Settings hands the role to its pages through CogRoleContext
// (settings-cog-part.ts), for their useCogPart.

import { useEffect, useMemo, useSyncExternalStore } from 'react'
import type { SettingsSection } from '@/stores/settings'
import { useConnectHostStore } from '@/stores/connect-host'
import { subscribeLocalFlags } from '@/lib/editor/local-flag'
import { ServerIcon } from '@/components/icons/K2Icons'
import { hostIndicator, SERVER_ICON_PX, THIS_COMPUTER_LABEL } from '@/components/TopBar/ServerSwitcher'
import { profilePanelOn } from './ProfilePanel/profile-panel-flag'
import { useActiveHostRole } from './sections/useActiveHostRole'
import type { HostRoleState } from './sections/host-role'
import {
  COG_FOOT_LINE,
  cogFootShown,
  cogRoleFrom,
  fallbackSection,
  type CogRole,
  type CogRoleRead,
} from './settings-role-filter'
import { useTip } from '@/lib/tip'

// The last role the foot read, kept for the next open so the nav doesn't
// shrink and grow again while the same server is read once more.
let lastRead: CogRoleRead | null = null
const listeners = new Set<() => void>()

function subscribeRead(cb: () => void): () => void {
  listeners.add(cb)
  return () => {
    listeners.delete(cb)
  }
}

function getRead(): CogRoleRead | null {
  return lastRead
}

/** A fresh read for `hostKey`. A known role isn't lost to a read that
 *  hasn't answered yet (`checking`) on the same server. */
export function publishCogRoleRead(hostKey: string, state: HostRoleState): void {
  const prev = lastRead
  if (prev && prev.hostKey === hostKey) {
    if (prev.state === state) return
    if (prev.state.kind === 'known' && state.kind === 'checking') return
  }
  lastRead = { hostKey, state }
  for (const l of listeners) l()
}

/** For tests: forget the last read. */
export function resetCogRoleRead(): void {
  lastRead = null
  for (const l of listeners) l()
}

function useHostKey(): string {
  return useConnectHostStore((s) => (s.activeHost === 'local' ? 'local' : s.activeHost.id))
}

export function useCogRole(): CogRole {
  const on = useSyncExternalStore(subscribeLocalFlags, profilePanelOn, () => false)
  const hostKey = useHostKey()
  const read = useSyncExternalStore(subscribeRead, getRead, getRead)
  return useMemo(() => cogRoleFrom(on, hostKey, read), [on, hostKey, read])
}

export function useCogSectionFallback(
  cog: CogRole,
  section: SettingsSection,
  setSection: (s: SettingsSection) => void,
): void {
  useEffect(() => {
    const to = fallbackSection(section, cog)
    if (to) setSection(to)
  }, [cog, section, setSection])
}

/** Mounted under the cog's nav while the switch is on (so with it off, no
 *  role is read): reads your role and, for a Member, shows the foot line. */
export function CogRoleFoot({ cog }: { cog: CogRole }): React.JSX.Element | null {
  const hostKey = useHostKey()
  const { role } = useActiveHostRole()
  useEffect(() => {
    if (hostKey !== 'local') publishCogRoleRead(hostKey, role)
  }, [hostKey, role])
  if (!cogFootShown(cog)) return null
  return (
    <p
      data-testid="settings-cog-foot"
      className="px-4 py-2 flex-shrink-0 type-hint text-[var(--color-text-secondary)]"
    >
      {COG_FOOT_LINE}
    </p>
  )
}

/** The cog's title: which server these settings are for. */
export function CogServerTitle(): React.JSX.Element {
  const tip = useTip()
  const activeHost = useConnectHostStore((s) => s.activeHost)
  const status = useConnectHostStore((s) => s.connectionStatus)
  const recovery = useConnectHostStore((s) => s.recovery)
  const name = activeHost === 'local' ? THIS_COMPUTER_LABEL : activeHost.label
  const ind = hostIndicator(status, recovery, activeHost !== 'local')
  return (
    <span
      data-testid="settings-cog-title"
      className="min-w-0 flex items-center gap-1.5 text-[var(--color-text-primary)]"
      title={tip(`Settings for ${name} — ${ind.title}`)}
    >
      <ServerIcon ledColor={ind.color} size={SERVER_ICON_PX} />
      <span className="type-name truncate" data-testid="settings-cog-title-name">
        <span className="sr-only">Settings for </span>
        {name}
      </span>
    </span>
  )
}
