// Guided tour `tour_workspace`. Get around a workspace: the terminal and Thread, the view menu, Chatter, new tabs, the drawers.
// Steps are filled in by the tour-content slice; until then the tour is empty
// and the registry treats an empty tour as not ready.

import type { Tour } from './types'

export function tourWorkspace(): Tour {
  return { id: 'tour_workspace', steps: [] }
}
