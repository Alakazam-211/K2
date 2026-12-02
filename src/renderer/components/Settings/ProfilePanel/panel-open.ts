// Opening the profile panel from anywhere: a deep link, a search result, ⌘,
// in Home mode.
//
// The panel is drawn by an avatar (TopBar/profile-panel-host.tsx). A
// window can have more than one avatar mounted (the page's top bar stays
// mounted, hidden, under Settings' own), so each registers here as a host
// and a request goes to one: the one with the panel open, else one whose
// avatar shows, else the last mounted. No host (no avatar in this window):
// the request isn't taken and the caller opens the cog as before.

/** The panel's Profile page (pages-profile.ts): who you are on the window's
 *  server, where the avatar opens the panel. */
export const OWN_PROFILE_PAGE = 'profile'

/** Where the panel opens. No page: its first. `rowId`: a search result's
 *  row, brought into view once the page shows. */
export interface PanelOpenRequest {
  pageId?: string
  rowId?: string
  /** Bumped on every request, so asking for the open page again still
   *  moves to it (and to the row). */
  seq: number
}

export interface PanelHost {
  /** The panel is open in this host. */
  isOpen(): boolean
  /** Its avatar is on screen (not under a hidden page). */
  isShown(): boolean
  open(request: PanelOpenRequest): void
}

const hosts: PanelHost[] = []
let seq = 0

/** Registers a host while it is mounted; returns its unregister. */
export function registerPanelHost(host: PanelHost): () => void {
  hosts.push(host)
  return () => {
    const at = hosts.indexOf(host)
    if (at >= 0) hosts.splice(at, 1)
  }
}

function pickHost(): PanelHost | null {
  return hosts.find((h) => h.isOpen()) ?? [...hosts].reverse().find((h) => h.isShown()) ?? hosts[hosts.length - 1] ?? null
}

/** Opens the profile panel at `pageId` (and `rowId`). False when no host
 *  can draw it. */
export function requestProfilePanel(pageId?: string, rowId?: string): boolean {
  const host = pickHost()
  if (!host) return false
  seq += 1
  host.open({ pageId, rowId, seq })
  return true
}

/** Whether an element is on screen: in the page, and under no hidden
 *  ancestor (`hidden`, or `display: none` like a page under Settings). */
export function elementShown(el: Element | null): boolean {
  if (!el || !el.isConnected) return false
  for (let at: Element | null = el; at; at = at.parentElement) {
    if (at instanceof HTMLElement && at.hidden) return false
    if (getComputedStyle(at).display === 'none') return false
  }
  return true
}
