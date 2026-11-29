// The tabs store's source as one string, for tests that read it as text.
//
// The store is split across stores/tabs.ts and its sibling stores/tabs-*.ts
// files, and code moves between them. A text test that read tabs.ts alone
// would fail, or stop looking, after such a move. This returns tabs.ts and
// then every sibling that is not a test, in sorted order, joined.

import { readFileSync, readdirSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const STORES = join(dirname(fileURLToPath(import.meta.url)), '../stores')

/** The files read, in order: tabs.ts, then the sorted non-test siblings. */
export function tabsStoreFiles(): string[] {
  const siblings = readdirSync(STORES)
    .filter((f) => /^tabs-.+\.ts$/.test(f) && !/\.(ms)?test\.ts$/.test(f))
    .sort()
  return ['tabs.ts', ...siblings]
}

export function tabsStoreSource(): string {
  return tabsStoreFiles()
    .map((f) => readFileSync(join(STORES, f), 'utf8'))
    .join('\n')
}
