// Server's people (the Home | Server bar, after the page tabs): while
// someone besides you is on the server, their faces in a bubble of their
// own, just touching the tabs' bubble (top-bar-merge.ts joins the two in
// Terminal), with the bar's divider between them. It took the place of the ⋯ menu, whose
// only row was "People here": a click opens the same people panel.
//
// The roster's own faces, colours and pictures (PresenceRoster), at most
// NAV_PEOPLE_FACES of them, then +N.

import { useState } from 'react'
import { usePresenceStore, rosterDisplay, shouldShowRoster } from '@/stores/presence'
import PresenceAvatar, { useSelfPresenceUser } from '@/components/Presence/PresenceAvatar'
import { PresenceMoreChip } from '@/components/Presence/PresenceChip'
import PresenceModal from '@/components/Presence/PresenceModal'
import { PictureScopeContext } from '@/contexts/PictureScopeContext'
import { useTopBarScope } from './top-bar-scope'
import { navNeckStyle } from './top-bar-merge'
import TopBarPipe from './TopBarPipe'
import { useTip } from '@/lib/tip'

/** Faces shown before the +N chip. */
export const NAV_PEOPLE_FACES = 3

/** The bubble's accessible name: the people panel's own words. */
export function navPeopleLabel(count: number): string {
  return `People here (${count})`
}

export default function NavPeopleBubble(): React.JSX.Element | null {
  const tip = useTip()
  const roster = usePresenceStore((s) => s.roster)
  const supported = usePresenceStore((s) => s.supported)
  const self = useSelfPresenceUser()
  const scope = useTopBarScope(false).scope
  const [open, setOpen] = useState(false)
  if (!shouldShowRoster(roster, supported)) return null
  const { visible, overflow } = rosterDisplay(roster, NAV_PEOPLE_FACES)
  return (
    // Pictures come from this window's server.
    <PictureScopeContext.Provider value={scope}>
      {/* The bar's own divider between the page tabs and the people, as in
          the right cluster; only while the people show, so it never stands
          alone. top-bar-merge.css centres it in the neck. */}
      <TopBarPipe style={navNeckStyle(true)} />
      <div data-nav-people="" data-material="frost" data-frost-shape="pill" className="flex items-center no-drag" style={navNeckStyle(true)}>
        <button
          type="button"
          data-testid="nav-people"
          aria-label={navPeopleLabel(roster.length)}
          aria-haspopup="dialog"
          title={tip(`${roster.length} connected — click for details`)}
          onClick={() => setOpen(true)}
          className="flex h-6 items-center px-1 transition-colors hover:bg-[var(--color-bg-elevated)] no-drag"
          style={{ WebkitAppRegion: 'no-drag' } as React.CSSProperties}
        >
          {/* The roster's spacing: chamfered faces 3px apart, you ringed. */}
          <span className="flex items-center" style={{ gap: 3 }}>
            {visible.map((u) => (
              <PresenceAvatar key={u.user} name={u.user} role={u.role} size={20} you={u.user === self} color={u.color} names={u} roleMark={false} />
            ))}
            {overflow > 0 && <PresenceMoreChip count={overflow} size={20} title={`${overflow} more connected`} />}
          </span>
        </button>
      </div>
      {open && <PresenceModal onClose={() => setOpen(false)} />}
    </PictureScopeContext.Provider>
  )
}
