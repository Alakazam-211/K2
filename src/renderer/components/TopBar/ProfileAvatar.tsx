// The profile button's face on the Home | Server bar: your own avatar at
// the end of the right cluster, where the generic person icon sits today.
//
// - Who you are: the window's server, as its presence roster names you
//   (`useSelfPresenceUser`: `owner` on this computer, else your saved
//   login's username). The roster's "you" ring uses the same answer.
// - The drawing is the person chip every people surface uses
//   (`PresenceChip`): chamfered in Terminal, round in Glass (globals.css),
//   your picture on this server, else your initials on your colour. The
//   colour and names come from the presence roster: your row when you're
//   on it (exactly what the roster's chip gets, so the two never
//   disagree), else its `colors` / `names` maps. No role mark and no
//   ring: it's the only you here.
// - While that isn't known yet (pictures still listing, your picture's
//   bytes still loading, or no roster yet), the old person icon stays, at
//   the same size, so nothing jumps.
// - `live={false}` (the connecting bar): only what is already in memory,
//   no request to a server that isn't up yet; else the icon.

import { AdminIcon } from '@/components/icons/K2Icons'
import { PresenceChip } from '@/components/Presence/PresenceChip'
import { useSelfPresenceUser } from '@/components/Presence/self-presence'
import { cachedPersonPicture, usePersonPicture, usePersonPicturesStore } from '@/lib/person-pictures'
import { usePresenceStore } from '@/stores/presence'
import { windowTopBarTarget } from './top-bar-scope'

/** The chip's side: the roster's top-bar chips, inside the 24px button. */
export const PROFILE_AVATAR_PX = 20

export function ProfileAvatarFace({ live = true }: { live?: boolean }): React.JSX.Element {
  const scope = windowTopBarTarget().scope
  const hostKey = scope.hostKey
  const self = useSelfPresenceUser()
  const login = self.trim().toLowerCase()
  const fetched = usePersonPicture(live ? scope : null, self)
  const cached = usePersonPicturesStore((s) => cachedPersonPicture(s, hostKey, login))
  const picture = live ? fetched : cached
  const listing = usePersonPicturesStore((s) => {
    const st = s.hosts[hostKey]?.status ?? 'idle'
    return st === 'idle' || st === 'loading'
  })
  const bytesPending = usePersonPicturesStore((s) => Boolean(s.hosts[hostKey]?.byLogin[login]))
  const row = usePresenceStore((s) => s.roster.find((u) => u.user === self) ?? null)
  const mapColor = usePresenceStore((s) => s.colors[self] ?? null)
  const mapNames = usePresenceStore((s) => s.names[self] ?? null)
  const rosterKnown = usePresenceStore((s) => !s.supported || s.roster.length > 0)

  // Your row wins, as the roster draws it (no colour there: the hash).
  const color = row ? row.color ?? null : mapColor
  const names = row ?? mapNames
  const icon = <AdminIcon />
  if (picture) {
    return <PresenceChip name={self} role="member" size={PROFILE_AVATAR_PX} imageUrl={picture} color={color} title="" roleMark={false} />
  }
  if (!live || listing || bytesPending || !rosterKnown) return icon
  return (
    <PresenceChip
      name={self}
      role="member"
      size={PROFILE_AVATAR_PX}
      imageUrl={null}
      color={color}
      names={names}
      title=""
      roleMark={false}
    />
  )
}
