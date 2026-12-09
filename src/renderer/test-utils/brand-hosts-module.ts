// Another brand's hosts module, for a test that must run as that brand in
// every run (the committed lib/hosts.generated.ts is brand k2's).
//
// `brandHostsModule('brand/k5')` writes what `scripts/brand-values.mjs hosts
// --print --brand brand/k5` prints (the module a brand-k5 build compiles
// in) to a temp file and returns its path. Use it with
//
//   vi.resetModules()
//   vi.doMock('@/lib/hosts.generated', () => import(/* @vite-ignore */ path))
//   const m = await import('@/lib/login-url')
//
// so lib/hosts.ts and everything importing it see that brand's values. The
// committed generated files are never touched.

import { execFileSync } from 'node:child_process'
import { mkdtempSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../../..')

/** The path of a temp copy of `brandDir`'s (relative to the repo top)
 *  renderer hosts module. Throws when the script refuses the brand. */
export function brandHostsModule(brandDir: string): string {
  const src = execFileSync(process.execPath, [join(ROOT, 'scripts/brand-values.mjs'), 'hosts', '--print', '--brand', brandDir], {
    cwd: ROOT,
    encoding: 'utf8',
  })
  if (!src.includes('export const BOX_ZONE')) throw new Error(`brand-values printed no hosts module for ${brandDir}`)
  const dir = mkdtempSync(join(tmpdir(), 'k2-brand-hosts-'))
  const file = join(dir, `hosts.generated.${brandDir.replace(/[^a-z0-9]+/gi, '-')}.ts`)
  writeFileSync(file, src)
  return file
}
