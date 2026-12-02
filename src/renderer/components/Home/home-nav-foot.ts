// The foot of the Home nav's roster: the list runs on under the group icons
// (the owner: the bottom fade should sit under the page icons rather than
// all above them). The icon row overlaps the bottom of the list's stage by
// its own height, the list keeps that much room at its end so the last row
// still scrolls fully into view above the icons, and the bottom fade runs up
// from the icons' bottom edge, as tall as `--home-nav-foot-fade` (each
// Style's own token, live: styles/<style>/overrides.css; the owner's picks,
// Glass 39px and Terminal 37px, start it a little above the 26px row).
// Nothing below the icon row moves.

import type { CSSProperties } from 'react'
import { GROUP_BAR_TARGET_PX } from './groups/group-bar-look'

/** The icon row's top padding (px): the footer's `pt-1`. */
export const HOME_ICON_ROW_PAD_PX = 4

/** The icon row's height (px), its top padding and the icons' targets: how
 *  far the row overlaps the bottom of the list (4 + 22 = 26). */
export const HOME_ICON_ROW_PX = HOME_ICON_ROW_PAD_PX + GROUP_BAR_TARGET_PX

/** The Style token for the roster's bottom fade height. */
export const HOME_NAV_FOOT_FADE_VAR = '--home-nav-foot-fade'

/** The roster's bottom band height: the Style's token, or the icon row
 *  when no Style sets it. */
export const HOME_NAV_FOOT_FADE = `var(${HOME_NAV_FOOT_FADE_VAR}, ${HOME_ICON_ROW_PX}px)`

/** The list's own bottom padding (px): `py-1`'s 4, as at the top. */
const LIST_END_PAD_PX = 4

/** The roster's scroller: room at the end for the icon row, and keyboard
 *  focus kept clear of it. */
export const HOME_NAV_SCROLL_STYLE: CSSProperties = {
  paddingBottom: LIST_END_PAD_PX + HOME_ICON_ROW_PX,
  scrollPaddingBottom: HOME_ICON_ROW_PX,
}

/** The icon row's footer: pulled up over the list's stage by its height
 *  (the stage grows by as much, so the footer and all below stay put), and
 *  drawn above the list's bands. */
export const HOME_ICON_ROW_OVERLAP_STYLE: CSSProperties = { marginTop: -HOME_ICON_ROW_PX }
