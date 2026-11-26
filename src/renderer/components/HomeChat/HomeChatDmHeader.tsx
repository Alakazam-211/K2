// A DM's header: the agent Thread's header (Thread view's floating objects),
// with the other person in place of the agent, as the phone's DM screen has
// it. Their picture over their name, centred; the Thread's band behind it
// (Glass: the frosted header band once the list scrolls; Terminal: the plain
// fade, no blur); the objects floating either side.
//
// Only what a DM needs from the Thread's header: Notify (the bell, where the
// Thread's bell sits, at the left) and Call (at the right, where the phone
// puts it). None of the agent's own controls (the view menu, the drawers,
// search, Token, the session, restart). A call's recording shows as its chip
// at the left. A DM on another server says which under the name, as an
// agent's Thread on another server does.
//
// The header's parent is the floats' host: it must be `relative` and hold
// the scrolling list, which pads its top by `--thread-float-inset` so the
// first message starts below the header and the rest scroll under it.

import type { JSX, ReactNode } from 'react'
import { ThreadViewIdentity } from '@/components/SessionView/ThreadViewIdentity'
import {
  THREAD_FLOATS_GRID,
  THREAD_FLOATS_GRID_ATTR,
  THREAD_FLOAT_CENTRE_CLASS,
  THREAD_FLOAT_GROUP_CLASS,
  ThreadFloatScrim,
  useThreadFloats,
} from '@/components/SessionView/threadFloats'
import { ThreadFloatMerge } from '@/components/SessionView/ThreadFloatMerge'
import { HomeChatPersonAvatar } from './HomeChatGlyphs'

/** The list's top padding under a DM's header (the Thread's, ThreadOverlayPane). */
export const DM_LIST_PAD_TOP = 'calc(14px + var(--thread-float-inset, 0px))'
/** Where a scrolled-to message stops: below the header, never under it. */
export const DM_LIST_SCROLL_PAD_TOP = 'var(--thread-float-inset, 0px)'

export function HomeChatDmHeader({
  name,
  address,
  username,
  picture,
  server,
  left,
  right,
}: {
  /** Their shown name: the header's heading. */
  name: string
  /** The DM's address (the picture's key while there is no picture). */
  address: string
  /** Their username on that server (their colour comes from it). */
  username: string
  picture: string | null
  /** The DM's server when it isn't the one connected; null for none. */
  server: string | null
  /** The left group: Notify, a call's recording chip. */
  left: ReactNode
  /** The right group: Call. */
  right: ReactNode
}): JSX.Element {
  const ref = useThreadFloats(true)
  return (
    <div
      ref={ref}
      className={THREAD_FLOATS_GRID}
      data-testid="home-chat-header"
      data-home-chat-dm-header=""
      data-thread-floats=""
      {...{ [THREAD_FLOATS_GRID_ATTR]: '' }}
    >
      <ThreadFloatScrim />
      <ThreadFloatMerge />
      <div className={THREAD_FLOAT_GROUP_CLASS} data-testid="home-chat-header-left">
        {left}
      </div>
      <div className={THREAD_FLOAT_CENTRE_CLASS} data-testid="home-chat-header-centre">
        <ThreadViewIdentity
          name={name}
          addr={address}
          server={server}
          heading
          picture={(size) => <HomeChatPersonAvatar username={username} name={name} picture={picture} size={size} />}
        />
      </div>
      <div className={`${THREAD_FLOAT_GROUP_CLASS} justify-end`} data-testid="home-chat-header-right">
        {right}
      </div>
    </div>
  )
}
