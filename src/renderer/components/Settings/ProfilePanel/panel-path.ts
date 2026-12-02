// How words outside Settings name a page the profile panel holds (the
// Settings split): with its switch on, "your settings (the avatar →
// Settings…) → Gardens", the form the CLI's help and study pages use too;
// off, the words each place used before.

import { profilePanelOn } from './profile-panel-flag'

/** Where your settings open from. */
export const PANEL_PATH_HEAD = 'your settings (the avatar → Settings…)'

/** The path to a panel page (`page`: its name in the panel), or `before`
 *  with the switch off. */
export function panelPagePath(page: string, before: string): string {
  return profilePanelOn() ? `${PANEL_PATH_HEAD} → ${page}` : before
}
