// "Show link previews for links I send" (Settings → Workspaces / Agents →
// Workspace settings; link-preview-v1, lib/link-preview-compose). Per-install
// localStorage, not daemon settings: what this person's message box offers
// follows the person at the keyboard, and the daemon's settings.json is
// shared by every user of a server. On by default. Its own module (no
// imports) so the settings store can read it without the request layer.

export const LS_LINK_PREVIEWS_SEND = 'k2.linkPreviewsSend'

export function readLinkPreviewsSend(): boolean {
  if (typeof localStorage === 'undefined') return true
  try {
    return localStorage.getItem(LS_LINK_PREVIEWS_SEND) !== 'false'
  } catch {
    return true
  }
}

export function writeLinkPreviewsSend(on: boolean): void {
  if (typeof localStorage === 'undefined') return
  try {
    localStorage.setItem(LS_LINK_PREVIEWS_SEND, on ? 'true' : 'false')
  } catch {
    /* quota / private mode */
  }
}
