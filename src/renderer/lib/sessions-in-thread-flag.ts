// The workspace's "Sessions in the Thread" switch, read in ONE place for the
// Sessions pane and the tab strip: the daemon-owned project field, through
// the setting's own reader (`lib/sessions-in-thread-setting.ts`). Missing (an
// older daemon, a row not refreshed yet) means off, so with it off the app is
// exactly what it was.

import { isSessionsInThreadOn } from '@/lib/sessions-in-thread-setting'

/** Is "Sessions in the Thread" on for this project row? */
export function sessionsInThreadOn(project: object | null | undefined): boolean {
  return isSessionsInThreadOn(project as { sessionsInThread?: number | boolean | null } | null | undefined)
}
