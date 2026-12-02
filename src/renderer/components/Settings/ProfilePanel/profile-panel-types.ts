// One page of the profile panel. Pages live in a small registry
// (profile-panel-pages.ts) that reads one list per group file, so adding a
// page is one line in that group's file.

import type { ComponentType, LazyExoticComponent } from 'react'
import type { PanelGroup } from '../settings-placement'

export type ProfilePanelGroup = PanelGroup

export interface ProfilePanelPage {
  /** Stable id: the nav row's `data-profile-nav`, and where a link lands. */
  id: string
  group: ProfilePanelGroup
  /** The nav row's words and the page's title. */
  label: string
  /** For the narrow window's list (one icon per row); the wide nav shows
   *  none, like Settings' own nav. */
  icon?: ComponentType<{ className?: string }>
  /** The page itself. Usually `lazy(() => import('./pages/…'))`. */
  page: ComponentType | LazyExoticComponent<ComponentType>
  /** A count on the nav row (0 hides it). A hook: it is called while the
   *  row shows. */
  useBadge?: () => number
  /** `fill`: the page owns its padding and scrolling, edge to edge (like
   *  Settings → Tunnel). Default `scroll`: the page scrolls inside the
   *  content area's padding. */
  layout?: 'scroll' | 'fill'
}
