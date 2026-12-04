// Guided tour `tour_app`. The top bar (Tour the app). Two shapes: one server saved (one list, no mode toggle) and two or more (the Home | Server toggle).
// Steps are filled in by the tour-content slice; until then the tour is empty
// and the registry treats an empty tour as not ready.

import type { Tour } from './types'

export function tourApp(): Tour {
  return { id: 'tour_app', steps: [] }
}
