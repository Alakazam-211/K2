// Which half of a mixed Settings page to show, once Settings splits in two:
//
//   - 'local': the rows kept on this computer (the profile panel's page);
//   - 'server': the rows saved on the server (the Settings cog's page);
//   - unset: the whole page, as it has always been.

export type SettingsHalf = 'local' | 'server'

/** Whether a page shown as `only` includes rows of `half`. */
export function showsHalf(only: SettingsHalf | undefined, half: SettingsHalf): boolean {
  return only === undefined || only === half
}
