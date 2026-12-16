// scripts/brand-values.mjs: the brand's values for the renderer and the
// packagers, read from the brand file when building. These tests run the
// script the way a build does and read what it prints.

import { execFileSync, spawnSync } from 'node:child_process'
import { generateKeyPairSync, randomBytes } from 'node:crypto'
import { mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync, mkdirSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { afterAll, describe, expect, it } from 'vitest'
import { BRAND_ID, CLI_ALIASES, CLI_NAME, COMPANY_NAME, CONTACT_EMAIL, LOGIN_NAME, PRODUCT_LOCKUP, PRODUCT_NAME, PUBLIC_SITE, RELEASE_REPO, SUPPORT_EMAIL } from './brand'

const ROOT = resolve(__dirname, '../../..')
const SCRIPT = join(ROOT, 'scripts/brand-values.mjs')
const scratch = mkdtempSync(join(tmpdir(), 'brand-values-'))
afterAll(() => rmSync(scratch, { recursive: true, force: true }))

/** Run the script with a clean K2_BRAND_DIR; throws on a non-zero exit. */
function run(args: string[], env: Record<string, string> = {}): string {
  const { K2_BRAND_DIR: _drop, ...rest } = process.env
  return execFileSync(process.execPath, [SCRIPT, ...args], { cwd: ROOT, encoding: 'utf8', env: { ...rest, ...env } })
}

/** Run it expecting a refusal; returns stderr. */
function refused(args: string[]): string {
  const { K2_BRAND_DIR: _drop, ...rest } = process.env
  const r = spawnSync(process.execPath, [SCRIPT, ...args], { cwd: ROOT, encoding: 'utf8', env: rest })
  expect(r.status, r.stdout + r.stderr).toBe(1)
  return r.stderr
}

/** `key = "value"` from one [table] of a brand file, read on its own. */
function field(file: string, table: string, key: string): string {
  const text = readFileSync(file, 'utf8')
  const body = text.split(/^\[/m).find((part) => part.startsWith(`${table}]`))
  if (!body) throw new Error(`no [${table}] in ${file}`)
  const m = body.match(new RegExp(`^${key} = "([^"]*)"$`, 'm'))
  if (!m) throw new Error(`no ${table}.${key} in ${file}`)
  return m[1]
}

/** A brand folder in the scratch dir holding `text` as brand.toml. */
function brandFolder(name: string, text: string): string {
  const dir = join(scratch, name)
  mkdirSync(dir, { recursive: true })
  writeFileSync(join(dir, 'brand.toml'), text)
  return dir
}

/** A minisign public key line made for this run; its private half is
 *  dropped at once, so nothing can sign for it. */
function throwawayKey(): { id: string; line: string } {
  const { publicKey } = generateKeyPairSync('ed25519')
  const x = Buffer.from(publicKey.export({ format: 'jwk' }).x as string, 'base64url')
  const id = randomBytes(8)
  return { id: id.readBigUInt64LE().toString(16).toUpperCase().padStart(16, '0'), line: Buffer.concat([Buffer.from('Ed'), id, x]).toString('base64') }
}
const TEST_KEY = throwawayKey()

/** K2's own keys, as the brand file spells them (brand/k2's [update]):
 *  U2 (z3mbpZ) and U2b (the M5, from 0.47.4) primary, U3 the backup. */
const K2_PRIMARY = { id: '76CA14D3B7EE2B69', line: 'RWRpK+630xTKdopKvlpWVqvnEwqyK1CZ+F5deeRjpGA2ywyWS8NnOrpv' }
const K2_PRIMARY_M5 = { id: 'FD5816D3F7B2A925', line: 'RWQlqbL30xZY/fU1urbKBchhtcGIDz2d8bT1Ptd5kNeiJ4PJ/Zlkoc8d' }
const K2_BACKUP = { id: '5101A5781A5102A4', line: 'RWSkAlEaeKUBUZhQA52GoMLa0rt8KLdEoto26gLHRpm9QIC5ColsvG/Y' }
const K2_RETIRED = { id: 'E9111446F65EBB05', line: 'RWQFu172RhQR6QBqzmij2E9btDGhDWmpdH+ah1/M4PmuHPINUWvKLf6o' }

/** An [update] table holding one primary key. */
const updateTable = (k: { id: string; line: string }) => `[update]\nkeys = [\n    { role = "primary", key_id = "${k.id}", pubkey = "${k.line}" },\n]\n`

/** brand/xy's own file with its [update] table swapped for `k`. */
function xyWithKey(name: string, k: { id: string; line: string }): string {
  const xy = readFileSync(join(ROOT, 'brand/xy/brand.toml'), 'utf8')
  const at = xy.indexOf('\n[update]\n')
  if (at < 0) throw new Error('brand/xy has no [update] table')
  const rest = xy.slice(at + 1)
  const end = rest.indexOf('\n]\n')
  if (end < 0) throw new Error('brand/xy [update] keys list does not end with ]')
  return brandFolder(name, xy.slice(0, at + 1) + updateTable(k) + rest.slice(end + 3))
}

/** A brand that isn't ours: it sets its own company, site, support and
 *  contact addresses, source repo and update feed (k2-brand's SETS_ITS_OWN,
 *  the ones this script reads). */
const GOOD = [
  'id = "ab"',
  'schema = 1',
  '[names]',
  'product = "Acme Desk"',
  'company = "Acme Inc"',
  'login = "Acme Account"',
  '[cli]',
  'name = "ab"',
  'aliases = [',
  '    { name = "cd", mode = "notice" },',
  ']',
  '[links]',
  'site = "https://acme.example"',
  'support_email = "help@acme.example"',
  'contact_email = "hello@acme.example"',
  'repo = "https://acme.example/source"',
  '[package]',
  'bundle_id = "com.example.acme"',
  'update_feed = "https://updates.example/acme/latest.json"',
  'desktop_id = "acme"',
  'gui_binary = "acme-gui"',
  '',
].join('\n').replace('[package]', `${updateTable(TEST_KEY)}[package]`)

describe('the renderer module', () => {
  it('is what brand/k2 makes (run `node scripts/brand-values.mjs renderer` when this fails)', () => {
    expect(run(['renderer', '--check'])).toContain('is current for k2')
  })

  it('carries the default brand file\'s names, each from its own field', () => {
    const file = join(ROOT, 'brand/k2/brand.toml')
    expect(BRAND_ID).toBe('k2')
    expect(PRODUCT_NAME).toBe(field(file, 'names', 'product'))
    expect(CLI_NAME).toBe(field(file, 'cli', 'name'))
    expect(CLI_ALIASES).toEqual(['k2so'])
    expect(COMPANY_NAME).toBe(field(file, 'names', 'company'))
    expect(PRODUCT_LOCKUP).toBe(field(file, 'names', 'lockup'))
    expect(PUBLIC_SITE).toBe(field(file, 'links', 'site'))
    expect(SUPPORT_EMAIL).toBe(field(file, 'links', 'support_email'))
    expect(CONTACT_EMAIL).toBe(field(file, 'links', 'contact_email'))
    expect(LOGIN_NAME).toBe(field(file, 'names', 'login'))
  })

  it('brand/xy\'s overlay and shell values name its own company and site', () => {
    const overlay = JSON.parse(run(['tauri', '--brand', 'brand/xy']))
    // brand/xy is a no-bash brand (cli.no_bash), so its bundle also restates the app's resources
    // without the shell CLI; the no-bash tests below pin that list. Its
    // stand-in icons (look.icons) and its disk image background are pinned
    // by the app icon and disk image tests below.
    const { resources, icon, macOS, ...named } = overlay.bundle
    expect(macOS.dmg.background).toBe('../brand/xy/assets/icons/dmg-background.png')
    expect(icon).toContain('../brand/xy/assets/icons/icon.icns')
    expect(named).toEqual({
      shortDescription: 'AI workspace orchestration by Globex Corporation',
      longDescription:
        'Globex Desk is an AI workspace orchestration tool: run and supervise coding agents across workspaces, terminals, ' +
        'and machines from one cockpit. Ships with the Globex Desk daemon front-ends connect to, terminal multiplexing, and remote access.',
      homepage: 'https://desk.example.invalid',
    })
    expect(resources).not.toContain('../cli/k2')
    const shell = run(['shell', '--brand', 'brand/xy'])
    expect(shell).toContain("BRAND_COMPANY='Globex Corporation'\n")
    expect(shell).toContain("BRAND_LOCKUP='Globex Desk by Globex Corporation'\n")
    expect(shell).toContain("BRAND_SITE='https://desk.example.invalid'\n")
    expect(shell).not.toContain('Alakazam')
  })

  it('brand/xy names its own company, lockup, site and support address (written to a scratch file, not the committed one)', () => {
    const committed = readFileSync(join(ROOT, 'src/renderer/lib/brand.generated.ts'), 'utf8')
    const file = join(ROOT, 'brand/xy/brand.toml')
    const out = join(scratch, 'xy', 'brand.generated.ts')
    expect(run(['renderer', '--brand', 'brand/xy', '--out', out])).toContain('for xy')
    const made = readFileSync(out, 'utf8')
    expect(field(file, 'names', 'company')).toBe('Globex Corporation')
    expect(field(file, 'names', 'lockup')).toBe('Globex Desk by Globex Corporation')
    expect(field(file, 'links', 'site')).toBe('https://desk.example.invalid')
    expect(made).toContain("export const PRODUCT_NAME: string = 'Globex Desk'")
    expect(made).toContain("export const COMPANY_NAME: string = 'Globex Corporation'")
    expect(made).toContain("export const PRODUCT_LOCKUP: string = 'Globex Desk by Globex Corporation'")
    expect(made).toContain("export const LOGIN_NAME: string = 'Globex Account'")
    expect(made).toContain("export const PUBLIC_SITE: string = 'https://desk.example.invalid'")
    expect(made).toContain(`export const SUPPORT_EMAIL: string = '${field(file, 'links', 'support_email')}'`)
    expect(made).toContain("export const CONTACT_EMAIL: string = 'hello@desk.example.invalid'")
    expect(made).not.toContain('Alakazam')
    expect(made).not.toContain('alakazamlabs')
    expect(made).not.toContain('k2.dev')
    expect(readFileSync(join(ROOT, 'src/renderer/lib/brand.generated.ts'), 'utf8')).toBe(committed)
  })

  it('K2_BRAND_DIR with --out writes the brand it names', () => {
    const out = join(scratch, 'xy-env', 'brand.generated.ts')
    run(['renderer', '--out', out], { K2_BRAND_DIR: 'brand/xy' })
    expect(readFileSync(out, 'utf8')).toContain("export const PRODUCT_LOCKUP: string = 'Globex Desk by Globex Corporation'")
  })

  it.each([
    ['names.company', 'company = "Acme Inc"\n'],
    ['names.login', 'login = "Acme Account"\n'],
    ['links.site', 'site = "https://acme.example"\n'],
    ['links.support_email', 'support_email = "help@acme.example"\n'],
    ['links.contact_email', 'contact_email = "hello@acme.example"\n'],
    ['links.repo', 'repo = "https://acme.example/source"\n'],
  ])('a brand that isn\'t ours with no %s is refused, naming it, as k2-brand refuses it', (name, line) => {
    expect(GOOD).toContain(line)
    const dir = brandFolder(`no-${name}`, GOOD.replace(line, ''))
    expect(refused(['renderer', '--print', '--brand', dir])).toContain(
      `${name} is missing: a brand that isn't ours sets its own (the default brand's would show ours)`,
    )
  })

  it.each([
    ['names.company', 'company = "Acme Inc"', 'names', 'company'],
    ['names.login', 'login = "Acme Account"', 'names', 'login'],
    ['links.site', 'site = "https://acme.example"', 'links', 'site'],
    ['links.support_email', 'support_email = "help@acme.example"', 'links', 'support_email'],
    ['links.contact_email', 'contact_email = "hello@acme.example"', 'links', 'contact_email'],
    ['links.repo', 'repo = "https://acme.example/source"', 'links', 'repo'],
    ['package.update_feed', 'update_feed = "https://updates.example/acme/latest.json"', 'package', 'update_feed'],
  ])('a brand that isn\'t ours given the default brand\'s own %s is refused', (name, line, table, key) => {
    const ours = field(join(ROOT, 'brand/k2/brand.toml'), table, key)
    const dir = brandFolder(`ours-${name}`, GOOD.replace(line, `${key} = "${ours}"`))
    expect(refused(['renderer', '--print', '--brand', dir])).toContain(
      `${name} is the default brand's own value "${ours}": a brand that isn't ours sets its own`,
    )
  })

  it('a brand file with its own company and no lockup: "<product> by <its company>"', () => {
    const out = run(['renderer', '--print', '--brand', brandFolder('own-company', GOOD)])
    expect(out).toContain("export const COMPANY_NAME: string = 'Acme Inc'")
    expect(out).toContain("export const PRODUCT_LOCKUP: string = 'Acme Desk by Acme Inc'")
    expect(out).toContain("export const LOGIN_NAME: string = 'Acme Account'")
    expect(out).toContain("export const PUBLIC_SITE: string = 'https://acme.example'")
    expect(out).toContain("export const SUPPORT_EMAIL: string = 'help@acme.example'")
    expect(out).toContain("export const CONTACT_EMAIL: string = 'hello@acme.example'")
  })

  it('every brand in the repo makes a module with its own two names', () => {
    for (const id of readdirSync(join(ROOT, 'brand'), { withFileTypes: true }).filter((d) => d.isDirectory()).map((d) => d.name)) {
      const file = join(ROOT, 'brand', id, 'brand.toml')
      const out = run(['renderer', '--print', '--brand', `brand/${id}`])
      expect(out, id).toContain(`export const BRAND_ID: string = '${id}'`)
      expect(out, id).toContain(`export const PRODUCT_NAME: string = '${field(file, 'names', 'product')}'`)
      expect(out, id).toContain(`export const CLI_NAME: string = '${field(file, 'cli', 'name')}'`)
      expect(out, id).toContain(`export const COMPANY_NAME: string = '${field(file, 'names', 'company')}'`)
      expect(out, id).toContain(`export const PRODUCT_LOCKUP: string = '${field(file, 'names', 'lockup')}'`)
      expect(out, id).toContain(`export const LOGIN_NAME: string = '${field(file, 'names', 'login')}'`)
    }
  })

  it('K2_BRAND_DIR picks the brand, as it does for cargo', () => {
    const dir = brandFolder('env', GOOD)
    const out = run(['renderer', '--print'], { K2_BRAND_DIR: dir })
    expect(out).toContain("export const PRODUCT_NAME: string = 'Acme Desk'")
    expect(out).toContain("export const CLI_NAME: string = 'ab'")
    expect(out).toContain("export const CLI_ALIASES: readonly string[] = ['cd']")
  })

  it('a product name with a quote is written as a string', () => {
    const dir = brandFolder('quote', GOOD.replace('"Acme Desk"', '"Acme\'s Desk"'))
    expect(run(['renderer', '--print', '--brand', dir])).toContain("export const PRODUCT_NAME: string = 'Acme\\'s Desk'")
  })
})

describe('the packaging values', () => {
  it('brand/k2 is what src-tauri/tauri.conf.json already says, so the default build is unchanged', () => {
    const conf = JSON.parse(readFileSync(join(ROOT, 'src-tauri/tauri.conf.json'), 'utf8'))
    const overlay = JSON.parse(run(['tauri']))
    expect(overlay).toEqual({
      productName: conf.productName,
      identifier: conf.identifier,
      bundle: { shortDescription: conf.bundle.shortDescription, longDescription: conf.bundle.longDescription, homepage: conf.bundle.homepage },
      plugins: { updater: { endpoints: conf.plugins.updater.endpoints, pubkey: conf.plugins.updater.pubkey } },
    })
  })

  it('brand/k2 is what the Arch package installs (command, desktop file, GUI program)', () => {
    const values = Object.fromEntries(
      run(['shell'])
        .trim()
        .split('\n')
        .map((l) => {
          const m = l.match(/^([A-Z0-9_]+)='(.*)'$/)
          if (!m) throw new Error(`not an assignment: ${l}`)
          return [m[1], m[2]]
        }),
    )
    const pkgbuild = readFileSync(join(ROOT, 'packaging/arch/PKGBUILD'), 'utf8')
    const desktop = readFileSync(join(ROOT, `packaging/arch/${values.BRAND_DESKTOP_ID}.desktop`), 'utf8')
    expect(pkgbuild).toContain(`"\${pkgdir}/usr/bin/${values.BRAND_CLI}"`)
    expect(pkgbuild).toContain(`"\${pkgdir}/usr/share/applications/${values.BRAND_DESKTOP_ID}.desktop"`)
    expect(pkgbuild).toContain(`"\${pkgdir}/usr/bin/${values.BRAND_GUI_BINARY}"`)
    expect(desktop).toContain(`Name=${values.BRAND_PRODUCT}\n`)
    expect(desktop).toContain(`Exec=${values.BRAND_GUI_BINARY}\n`)
    expect(desktop).toContain(`Icon=${values.BRAND_DESKTOP_ID}\n`)
    expect(values.BRAND_CLI_ALIASES).toBe('k2so')
    // The package's maker and description name the brand's company, the
    // same line the app bundle has (tauri shortDescription).
    for (const file of ['packaging/arch/PKGBUILD', 'packaging/omarchy/k2-bin/PKGBUILD']) {
      const text = readFileSync(join(ROOT, file), 'utf8')
      expect(text, file).toContain(`# Maintainer: ${values.BRAND_COMPANY} <${values.BRAND_SUPPORT_EMAIL}>\n`)
      expect(text, file).toContain(`pkgdesc="AI workspace orchestration by ${values.BRAND_COMPANY} (GUI + daemon + CLI)"\n`)
      expect(text, file).toContain(`url="${values.BRAND_SITE}"\n`)
    }
    expect(desktop).toContain(`Comment=${JSON.parse(run(['tauri'])).bundle.shortDescription}\n`)
  })

  it('the app ships the CLI under the brand\'s command name and its aliases', () => {
    const conf = JSON.parse(readFileSync(join(ROOT, 'src-tauri/tauri.conf.json'), 'utf8'))
    for (const name of [CLI_NAME, ...CLI_ALIASES]) expect(conf.bundle.resources, name).toContain(`../cli/${name}`)
  })

  it('brand/k2\'s update feed is the release repo\'s, as k2-client builds it (APP_FEED_URL)', () => {
    const feed = JSON.parse(run(['tauri'])).plugins.updater.endpoints
    expect(feed).toEqual([`https://github.com/${RELEASE_REPO}/releases/download/k2-feed/latest.json`])
    const rust = readFileSync(join(ROOT, 'crates/k2-client/src/brand.rs'), 'utf8')
    // k2-client reads the same field: brand/k2's [package] update_feed.
    expect(rust).toContain('pub const APP_FEED_URL: Option<&str> = package::UPDATE_FEED;')
  })

  it('a brand of its own gets its own overlay, with no shell CLI in its resources', () => {
    const conf = JSON.parse(readFileSync(join(ROOT, 'src-tauri/tauri.conf.json'), 'utf8'))
    const dir = brandFolder('own', GOOD)
    expect(JSON.parse(run(['tauri', '--brand', dir]))).toEqual({
      productName: 'Acme Desk',
      identifier: 'com.example.acme',
      bundle: {
        shortDescription: 'AI workspace orchestration by Acme Inc',
        longDescription:
          'Acme Desk is an AI workspace orchestration tool: run and supervise coding agents across workspaces, terminals, ' +
          'and machines from one cockpit. Ships with the Acme Desk daemon front-ends connect to, terminal multiplexing, and remote access.',
        homepage: 'https://acme.example',
        resources: conf.bundle.resources.filter((r: string) => r !== '../cli/k2' && r !== '../cli/k2so'),
      },
      app: { windows: conf.app.windows.map((w: { title: string }) => ({ ...w, title: w.title.replace(/^K2 \| /, 'Acme Desk | ') })) },
      plugins: {
        updater: {
          endpoints: ['https://updates.example/acme/latest.json'],
          pubkey: Buffer.from(`untrusted comment: minisign public key: ${TEST_KEY.id}\n${TEST_KEY.line}\n`).toString('base64'),
        },
      },
    })
  })

  // cli.no_bash: left out it is true (a partner never ships the shell CLI
  // by forgetting a line); brand/k2 and brand/k5 say false. A brand with
  // the shell other than k2 ships its own copy at the script's place
  // (tests/packaging/brand-shell-copy.sh runs the copy and the bundle).
  it('a no-bash overlay drops only the script and its alias shim; brand k2 keeps the base list; another shell brand swaps in its own copy', () => {
    const conf = JSON.parse(readFileSync(join(ROOT, 'src-tauri/tauri.conf.json'), 'utf8'))
    const own = JSON.parse(run(['tauri', '--brand', brandFolder('nb-own', GOOD)]))
    expect(own.bundle.resources).not.toContain('../cli/k2')
    expect(own.bundle.resources).not.toContain('../cli/k2so')
    expect(own.bundle.resources).toContain('../cli/k2-widget-shot.mjs')
    expect(own.bundle.resources.length).toBe(conf.bundle.resources.length - 2)
    const xy = JSON.parse(run(['tauri', '--brand', join(ROOT, 'brand/xy')]))
    expect(xy.bundle.resources).toEqual(own.bundle.resources)
    const keeps = brandFolder('nb-false', GOOD.replace('name = "ab"\n', 'name = "ab"\nno_bash = false\n'))
    const kept = JSON.parse(run(['tauri', '--brand', keeps]))
    const want: Record<string, string> = {}
    for (const r of conf.bundle.resources as string[]) {
      if (r === '../cli/k2') want['../target/brand-shell/ab/k2'] = '_up_/cli/k2'
      else if (r === 'dfn3/*') want[r] = 'dfn3'
      else want[r] = r.replace(/^\.\.\//, '_up_/')
    }
    expect(kept.bundle.resources).toEqual(want)
    expect(kept.build).toEqual({
      beforeBuildCommand: `bash scripts/build-cli.sh --brand ab --out target/brand-shell/ab/k2 && ${conf.build.beforeBuildCommand}`,
      beforeDevCommand: `bash scripts/build-cli.sh --brand ab --out target/brand-shell/ab/k2 && ${conf.build.beforeDevCommand}`,
    })
    const k5 = JSON.parse(run(['tauri', '--brand', join(ROOT, 'brand/k5')]))
    expect(k5.bundle.resources['../target/brand-shell/k5/k2']).toBe('_up_/cli/k2')
    expect(k5.bundle.resources).not.toHaveProperty('../cli/k2')
    const k2 = JSON.parse(run(['tauri']))
    expect(k2.bundle).not.toHaveProperty('resources')
    expect(k2).not.toHaveProperty('build')
    // The JS rule's brand is the Rust rule's (k2_brand::bridge::SERVE_BRAND).
    expect(readFileSync(join(ROOT, 'crates/k2-brand/src/lib.rs'), 'utf8')).toContain('pub const SERVE_BRAND: &str = "k2";')
  })

  // [look] icons: the app's icons (tauri's bundle.icon) from the brand's
  // folder; left out, the app's own (src-tauri/icons) and no key at all.
  it('a brand with [look] icons gets bundle.icon from its folder: the base list\'s names plus icon.ico; brand k2 gets none', () => {
    const conf = JSON.parse(readFileSync(join(ROOT, 'src-tauri/tauri.conf.json'), 'utf8'))
    const names = (conf.bundle.icon as string[]).map((p) => p.replace(/^icons\//, ''))
    expect(names).not.toContain('icon.ico')
    const k5 = JSON.parse(run(['tauri', '--brand', 'brand/k5']))
    expect(k5.bundle.icon).toEqual([...names, 'icon.ico'].map((n) => `../brand/k5/icons/${n}`))
    const xy = JSON.parse(run(['tauri', '--brand', join(ROOT, 'brand/xy')]))
    expect(xy.bundle.icon).toEqual([...names, 'icon.ico'].map((n) => `../brand/xy/assets/icons/${n}`))
    expect(JSON.parse(run(['tauri'])).bundle).not.toHaveProperty('icon')
    expect(JSON.parse(run(['tauri', '--brand', 'brand/k5-preview'])).bundle).not.toHaveProperty('icon')
    expect(JSON.parse(run(['tauri', '--brand', brandFolder('icons-none', GOOD)])).bundle).not.toHaveProperty('icon')
  })

  it('the helpers\' .icns is the brand\'s own, else src-tauri/icons/icon.icns', () => {
    expect(run(['icns'])).toBe(`${join(ROOT, 'src-tauri/icons/icon.icns')}\n`)
    expect(run(['icns', '--brand', 'brand/k5'])).toBe(`${join(ROOT, 'brand/k5/icons/icon.icns')}\n`)
    expect(run(['icns'], { K2_BRAND_DIR: 'brand/k5' })).toBe(`${join(ROOT, 'brand/k5/icons/icon.icns')}\n`)
  })

  it('the disk image background is the brand\'s own (660x400, not K2\'s), else src-tauri/icons/dmg-background.png', () => {
    const k2File = join(ROOT, 'src-tauri/icons/dmg-background.png')
    expect(run(['dmg-background'])).toBe(`${k2File}\n`)
    expect(run(['dmg-background', '--brand', 'brand/k5-preview'])).toBe(`${k2File}\n`)
    for (const [brand, file] of [
      ['brand/k5', 'brand/k5/icons/dmg-background.png'],
      ['brand/xy', 'brand/xy/assets/icons/dmg-background.png'],
    ]) {
      expect(run(['dmg-background', '--brand', brand])).toBe(`${join(ROOT, file)}\n`)
      const data = readFileSync(join(ROOT, file))
      expect([data.readUInt32BE(16), data.readUInt32BE(20)]).toEqual([660, 400])
      expect(data.equals(readFileSync(k2File)), `${file} is K2's background`).toBe(false)
    }
    // tauri build's own DMG (its dmg target leaves bundle_dmg.sh for
    // release.sh Step 6) takes the brand's background from the overlay;
    // the window's size and positions stay tauri.conf.json's (a merge patch).
    expect(JSON.parse(run(['tauri', '--brand', 'brand/k5'])).bundle.macOS).toEqual({ dmg: { background: '../brand/k5/icons/dmg-background.png' } })
    expect(JSON.parse(run(['tauri', '--brand', 'brand/xy'])).bundle.macOS).toEqual({ dmg: { background: '../brand/xy/assets/icons/dmg-background.png' } })
    expect(JSON.parse(run(['tauri'])).bundle).not.toHaveProperty('macOS')
    expect(JSON.parse(run(['tauri', '--brand', 'brand/k5-preview'])).bundle).not.toHaveProperty('macOS')
    const dir = brandFolder('dmg-none', GOOD.replace('[package]', '[look]\nicons = "icons"\n[package]'))
    mkdirSync(join(dir, 'icons'))
    expect(refused(['dmg-background', '--brand', dir])).toContain('look.icons icons/dmg-background.png is not a file')
    writeFileSync(join(dir, 'icons', 'dmg-background.png'), readFileSync(join(ROOT, 'brand/xy/assets/icons/512x512.png')))
    expect(refused(['dmg-background', '--brand', dir])).toContain('look.icons icons/dmg-background.png is 512x512, not 660x400')
  })

  it('a brand\'s icons folder that is missing, short of a file or holding a wrong one is refused', () => {
    const withIcons = GOOD.replace('[package]', '[look]\nicons = "icons"\n[package]')
    const icons = (name: string) => {
      const dir = brandFolder(name, withIcons)
      mkdirSync(join(dir, 'icons'))
      for (const f of readdirSync(join(ROOT, 'brand/xy/assets/icons')).filter((n) => n.endsWith('.png') || n.startsWith('icon.'))) {
        writeFileSync(join(dir, 'icons', f), readFileSync(join(ROOT, 'brand/xy/assets/icons', f)))
      }
      return dir
    }
    const whole = icons('icons-whole')
    expect(JSON.parse(run(['tauri', '--brand', whole])).bundle.icon).toHaveLength(8)
    expect(refused(['tauri', '--brand', brandFolder('icons-gone', withIcons)])).toContain(
      'look.icons "icons" is not a folder in the brand folder',
    )
    const short = icons('icons-short')
    rmSync(join(short, 'icons', 'icon.ico'))
    expect(refused(['tauri', '--brand', short])).toContain('look.icons icons/icon.ico is not a file')
    expect(refused(['icns', '--brand', short])).toContain('look.icons icons/icon.ico is not a file')
    const wrong = icons('icons-wrong')
    writeFileSync(join(wrong, 'icons', '128x128@2x.png'), readFileSync(join(ROOT, 'brand/xy/assets/icons/128x128.png')))
    expect(refused(['tauri', '--brand', wrong])).toContain('look.icons icons/128x128@2x.png is 128x128, not 256x256')
    const notIcns = icons('icons-not-icns')
    writeFileSync(join(notIcns, 'icons', 'icon.icns'), readFileSync(join(ROOT, 'brand/xy/assets/icons/icon.png')))
    expect(refused(['tauri', '--brand', notIcns])).toContain('look.icons icons/icon.icns is not an .icns file')
    expect(refused(['tauri', '--brand', brandFolder('icons-up', GOOD.replace('[package]', '[look]\nicons = "../icons"\n[package]'))])).toContain(
      'look.icons "../icons" must be a path inside the brand folder',
    )
  })

  it('the shell values say whether the build carries the shell CLI', () => {
    const noBash = (args: string[]) => run(['shell', ...args]).split('\n').filter((l) => l.startsWith('BRAND_NO_BASH='))
    expect(noBash([])).toEqual(["BRAND_NO_BASH='0'"])
    expect(noBash(['--brand', join(ROOT, 'brand/k5')])).toEqual(["BRAND_NO_BASH='0'"])
    expect(noBash(['--brand', join(ROOT, 'brand/xy')])).toEqual(["BRAND_NO_BASH='1'"])
    expect(noBash(['--brand', brandFolder('nb-shell', GOOD)])).toEqual(["BRAND_NO_BASH='1'"])
  })
})

/** `shell`'s assignments as a map. */
function shellMap(args: string[]): Record<string, string> {
  return Object.fromEntries(
    run(['shell', ...args])
      .trim()
      .split('\n')
      .map((l) => {
        const m = l.match(/^([A-Z0-9_]+)='(.*)'$/)
        if (!m) throw new Error(`not an assignment: ${l}`)
        return [m[1], m[2]]
      }),
  )
}

describe('the app identity made from bundle_id', () => {
  // Today's ids, as the helper scripts, k2sign and the Rust code spelled
  // them before they came from the brand (crates/k2-brand's
  // the_default_brand_gives_todays_ids pins the same list).
  const TODAY = {
    BRAND_ID_PREFIX: 'dev.k2',
    BRAND_HELPER_ID_DAEMON: 'dev.k2.app.daemon',
    BRAND_HELPER_ID_SCREEN: 'dev.k2.app.screen',
    BRAND_HELPER_ID_PTYD: 'dev.k2.app.ptyd',
    BRAND_HELPER_ID_EXPORT: 'dev.k2.app.export',
    BRAND_HELPER_ID_DECKRENDER: 'dev.k2.app.deckrender',
    BRAND_HELPER_ID_SCENERENDER: 'dev.k2.app.scenerender',
    BRAND_HELPER_ID_CLI: 'dev.k2.app.k5-cli',
    BRAND_LAUNCHD_DAEMON: 'dev.k2.daemon',
    BRAND_LAUNCHD_MENUBAR: 'dev.k2.menubar',
    BRAND_LAUNCHD_HEARTBEAT: 'dev.k2.heartbeat',
    BRAND_LAUNCHD_DESKD: 'dev.k2.deskd',
    BRAND_LAUNCHD_CLAUDE_AUTH: 'dev.k2.claude-auth',
    BRAND_KEYCHAIN_VAULT: 'dev.k2.vault',
    BRAND_KEYCHAIN_CONNECT_ACCOUNT: 'dev.k2.connect.account',
    BRAND_KEYCHAIN_CONNECT_HOST_TOKEN: 'dev.k2.connect.host-token',
    BRAND_KEYCHAIN_CONNECT_HOST_PASSWORD: 'dev.k2.connect.host-password',
    BRAND_KEYCHAIN_VOICE_DEVICE: 'dev.k2.voice.device',
    BRAND_URL_SCHEME: '',
    BRAND_HOME: '.k2',
  }
  const identity = (m: Record<string, string>) =>
    Object.fromEntries(Object.entries(m).filter(([k]) => k in TODAY || k.startsWith('BRAND_HELPER_ID_') || k.startsWith('BRAND_LAUNCHD_') || k.startsWith('BRAND_KEYCHAIN_')))

  it('brand/k2 makes today\'s ids, byte for byte', () => {
    expect(identity(shellMap([]))).toEqual(TODAY)
  })

  it('the helper scripts take release-names.sh\'s ids and default to the same ones', () => {
    const daemon = readFileSync(join(ROOT, 'scripts/macos-daemon-helper-app.sh'), 'utf8')
    const screen = readFileSync(join(ROOT, 'scripts/macos-screen-helper-app.sh'), 'utf8')
    for (const [part, id] of [
      ['DAEMON', TODAY.BRAND_HELPER_ID_DAEMON],
      ['PTYD', TODAY.BRAND_HELPER_ID_PTYD],
      ['EXPORT', TODAY.BRAND_HELPER_ID_EXPORT],
      ['DECKRENDER', TODAY.BRAND_HELPER_ID_DECKRENDER],
      ['SCENERENDER', TODAY.BRAND_HELPER_ID_SCENERENDER],
    ]) {
      expect(daemon, part).toContain(`"\${K2RN_ID_${part}:-${id}}"`)
    }
    expect(daemon).toContain('K2_DAEMON_HELPER_APP="${K2RN_DAEMON_APP:-K2 Daemon.app}"')
    // k5-cli's identifier follows the brand too, with K2's as the default,
    // set once (tests/packaging/k5_cli_signing_pins.sh holds the line).
    expect(daemon).toContain(`K2_K5_CLI_IDENTIFIER="\${K2RN_ID_CLI:-${TODAY.BRAND_HELPER_ID_CLI}}"`)
    expect(screen).toContain(`"\${K2RN_ID_SCREEN:-${TODAY.BRAND_HELPER_ID_SCREEN}}"`)
    expect(screen).toContain('K2_SCREEN_HELPER_APP="${K2RN_SCREEN_APP:-K2 Screen.app}"')
  })

  it('brand/k5-preview and every other brand in the repo share none of k2\'s ids', () => {
    const k2 = new Set(Object.values(identity(shellMap([]))).filter((v) => v && v !== '.k2'))
    const preview = identity(shellMap(['--brand', 'brand/k5-preview']))
    expect(preview.BRAND_ID_PREFIX).toBe('dev.k5.preview')
    expect(preview.BRAND_URL_SCHEME).toBe('k5preview')
    expect(preview.BRAND_HOME).toBe('.k5-preview')
    for (const [k, v] of Object.entries(preview)) expect(k2.has(v), `${k}=${v}`).toBe(false)
    // xy is a stand-in with its own bundle id: none of ours either.
    for (const [k, v] of Object.entries(identity(shellMap(['--brand', 'brand/xy'])))) {
      if (k === 'BRAND_HOME' || k === 'BRAND_URL_SCHEME') continue
      expect(k2.has(v), `${k}=${v}`).toBe(false)
    }
  })

  it('brand/k5-preview\'s overlay registers its own scheme and no update feed', () => {
    const o = JSON.parse(run(['tauri', '--brand', 'brand/k5-preview']))
    expect(o.identifier).toBe('dev.k5.preview.app')
    expect(o.productName).toBe('K5 Preview')
    expect(o.plugins.updater.endpoints).toEqual([])
    expect(o.plugins['deep-link']).toEqual({ desktop: { schemes: ['k5preview'] } })
    // brand/k2 registers none, as tauri.conf.json does today.
    expect(JSON.parse(run(['tauri'])).plugins['deep-link']).toBeUndefined()
  })

  it('brand/k5\'s long description (the deb Description, the rpm %description) names K5 and never K2', () => {
    const conf = JSON.parse(readFileSync(join(ROOT, 'src-tauri/tauri.conf.json'), 'utf8'))
    // Bite: the base file's text names K2 (and K2 Connect), so a K5 package
    // without the overlay's longDescription would say K2.
    expect(conf.bundle.longDescription).toMatch(/\bK2\b/)
    const k5 = JSON.parse(run(['tauri', '--brand', 'brand/k5'])).bundle.longDescription
    expect(k5).toMatch(/^K5 is an AI workspace orchestration tool/)
    expect(k5).not.toMatch(/\bK2\b/)
  })

  it('a window is titled for the brand\'s product; brand/k2\'s overlay leaves the windows as they are', () => {
    const conf = JSON.parse(readFileSync(join(ROOT, 'src-tauri/tauri.conf.json'), 'utf8'))
    expect(conf.app.windows[0].title).toBe('K2 | local')
    expect(JSON.parse(run(['tauri'])).app).toBeUndefined()
    const o = JSON.parse(run(['tauri', '--brand', 'brand/k5-preview']))
    expect(o.app.windows.map((w: { title: string }) => w.title)).toEqual(['K5 Preview | local'])
    expect(o.app.windows[0]).toEqual({ ...conf.app.windows[0], title: 'K5 Preview | local' })
  })

  it('the Info.plist is src-tauri/Info.plist byte for byte for brand/k2, and names the preview in its usage strings', () => {
    expect(run(['info-plist'])).toBe(readFileSync(join(ROOT, 'src-tauri/Info.plist'), 'utf8'))
    const preview = run(['info-plist', '--brand', 'brand/k5-preview'])
    expect(preview).toContain('<string>K5 Preview uses your microphone')
    expect(preview).toContain('<string>K5 Preview uses your camera')
    expect(preview).not.toContain('<string>K2 ')
  })

  it.each([
    ['scheme-shape', GOOD.replace('gui_binary = "acme-gui"', 'gui_binary = "acme-gui"\nurl_scheme = "acme-desk"'), 'package.url_scheme "acme-desk" must be a URL scheme'],
    ['feed-http', GOOD.replace('https://updates', 'http://updates'), 'package.update_feed must be an https URL ("" for none)'],
  ])('refuses %s', (name, text, msg) => {
    expect(refused(['tauri', '--brand', brandFolder(name, text)])).toContain(msg)
  })

  it('an empty update feed is no feed', () => {
    const dir = brandFolder('no-feed', GOOD.replace('update_feed = "https://updates.example/acme/latest.json"', 'update_feed = ""'))
    expect(JSON.parse(run(['tauri', '--brand', dir])).plugins.updater.endpoints).toEqual([])
    expect(shellMap(['--brand', dir]).BRAND_UPDATE_FEED).toBe('')
  })
})

describe('a brand file the build can\'t use stops it, naming the field', () => {
  it.each([
    ['no-cli', GOOD.replace(/\[cli\][\s\S]*?\]\n/, ''), '[cli] is missing'],
    ['bad-name', GOOD.replace('name = "ab"', 'name = "A B"'), 'cli.name "A B" must match'],
    ['bad-mode', GOOD.replace('"notice"', '"loud"'), 'cli.aliases[0].mode "loud" must be silent, notice or tombstone'],
    ['alias-self', GOOD.replace('{ name = "cd"', '{ name = "ab"'), 'cli.aliases[0].name "ab" is cli.name itself'],
    ['schema', GOOD.replace('schema = 1', 'schema = 2'), 'schema must be 1'],
    ['pkg-key', GOOD.replace('gui_binary', 'gui_bin'), '[package] holds a key it does not know: gui_bin'],
    ['pkg-feed', GOOD.replace('https://updates', 'http://updates'), 'package.update_feed must be an https URL'],
    ['empty-company', GOOD.replace('company = "Acme Inc"', 'company = ""'), 'names.company is empty'],
    ['spaced-lockup', GOOD.replace('product = "Acme Desk"', 'product = "Acme Desk"\nlockup = " Acme"'), 'names.lockup " Acme" must be one line'],
    ['http-site', GOOD.replace('site = "https://acme.example"', 'site = "http://acme.example"'), 'links.site "http://acme.example" must be an https URL'],
    ['bad-email', GOOD.replace('support_email = "help@acme.example"', 'support_email = "help"'), 'links.support_email "help" must be an email address'],
    ['no-bash-text', GOOD.replace('name = "ab"\n', 'name = "ab"\nno_bash = "no"\n'), 'cli.no_bash must be true or false'],
    ['no-bash-int', GOOD.replace('name = "ab"\n', 'name = "ab"\nno_bash = 1\n'), 'cli.no_bash must be true or false'],
    ['app-zone', `${GOOD}[zones]\napp = "App"\n`, 'zones.app "App" must be a domain name in lower case'],
    ['ns-one', `${GOOD}[zones]\nnameservers = ["ns1.acme.example"]\n`, 'zones.nameservers must be a list of two or more domain names in lower case, none twice'],
    ['ns-twice', `${GOOD}[zones]\nnameservers = ["ns1.acme.example", "ns1.acme.example"]\n`, 'zones.nameservers must be a list of two or more domain names in lower case, none twice'],
    ['ns-bare', `${GOOD}[zones]\nnameservers = [ns1, ns2]\n`, 'zones.nameservers must be a list of "..." strings'],
    ['edge-short', `${GOOD}[zones]\nedge_keys = [{ kid = "acme-edge", pubkey = "AAAA" }]\n`, 'zones.edge_keys[0].pubkey is not an Ed25519 public key: standard base64 of 32 bytes'],
    ['edge-kid', `${GOOD}[zones]\nedge_keys = [{ kid = "acme edge", pubkey = "Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=" }]\n`, 'zones.edge_keys[0].kid "acme edge" must be 1 to 64 letters'],
    ['edge-key', `${GOOD}[zones]\nedge_keys = [{ kid = "acme-edge", key = "x" }]\n`, 'zones.edge_keys[0] holds a key it does not know: key'],
    ['app-updates', `${GOOD}[feeds]\napp_updates = "http://apps.acme.example"\n`, 'feeds.app_updates "http://apps.acme.example" must be an https URL'],
  ])('%s', (name, text, msg) => {
    const dir = brandFolder(name, text)
    expect(refused(['renderer', '--print', '--brand', dir])).toContain(msg)
  })

  it('a packaging build refuses a brand with no [package]; the renderer does not need one', () => {
    const dir = brandFolder('no-package', GOOD.replace(/\[package\][\s\S]*$/, ''))
    expect(run(['renderer', '--print', '--brand', dir])).toContain("export const CLI_NAME: string = 'ab'")
    expect(refused(['tauri', '--brand', dir])).toContain('[package] is missing')
    expect(refused(['shell', '--brand', dir])).toContain('[package] is missing')
  })

  it('a missing folder names K2_BRAND_DIR', () => {
    expect(refused(['renderer', '--print', '--brand', join(scratch, 'nowhere')])).toContain('K2_BRAND_DIR names the folder')
  })

  it('reads true and false (the hosted fields use them), and still refuses another bare word', () => {
    const dir = brandFolder('bools', `${GOOD}[mail]\npostal = false\n`)
    expect(run(['renderer', '--print', '--brand', dir])).toContain("export const CLI_NAME: string = 'ab'")
    const bad = brandFolder('bare-word', `${GOOD}[mail]\npostal = yes\n`)
    expect(refused(['renderer', '--print', '--brand', bad])).toContain('mail.postal is not a string, an integer, true or false, or a list of tables: yes')
  })
})

describe('the update keys', () => {
  /** The key lines a bash copy assigns: NAME="line line". */
  function bashKeys(file: string, name: string): string[] {
    const m = readFileSync(join(ROOT, file), 'utf8').match(new RegExp(`^${name}="([^"]*)"$`, 'm'))
    if (!m) throw new Error(`no ${name}="..." in ${file}`)
    return m[1].split(' ')
  }
  /** brand/<id>'s [update] keys, as update-keys prints them. */
  function printed(args: string[]): { role: string; id: string; line: string }[] {
    return run(['update-keys', ...args])
      .trim()
      .split('\n')
      .filter((l) => !l.startsWith('brand-values:'))
      .map((l) => {
        const [role, id, line] = l.split(' ')
        return { role, id, line }
      })
  }

  it('every brand in the repo passes the ship check', () => {
    for (const id of readdirSync(join(ROOT, 'brand'), { withFileTypes: true }).filter((d) => d.isDirectory()).map((d) => d.name)) {
      expect(run(['update-keys', '--brand', `brand/${id}`]), id).toContain(`${id}'s update keys are its own`)
    }
  })

  it('brand/k2 carries exactly the ceremony\'s keys: k2-release-keys, tauri.conf.json and the two bash copies', () => {
    const keys = printed([])
    const rs = readFileSync(join(ROOT, 'crates/k2-release-keys/src/lib.rs'), 'utf8')
    const block = rs.slice(rs.indexOf('// BEGIN UPDATER_KEYS'), rs.indexOf('// END UPDATER_KEYS'))
    const inRust = [...block.matchAll(/role: "([a-z]+)",\s*key_id: "([0-9A-F]{16})",\s*public_key_b64: "([^"]+)"/g)].map((m) => ({ role: m[1], id: m[2], line: m[3] }))
    expect(inRust.length).toBeGreaterThan(0)
    expect(keys).toEqual(inRust)
    expect(keys).toEqual([
      { role: 'primary', ...K2_PRIMARY },
      { role: 'primary', ...K2_PRIMARY_M5 },
      { role: 'backup', ...K2_BACKUP },
    ])
    const conf = JSON.parse(readFileSync(join(ROOT, 'src-tauri/tauri.conf.json'), 'utf8'))
    expect(Buffer.from(conf.plugins.updater.pubkey, 'base64').toString()).toBe(`untrusted comment: minisign public key: ${keys[0].id}\n${keys[0].line}\n`)
    expect(bashKeys('cli/src/daemon-install.sh', '_DAEMON_UPDATE_PUBKEYS')).toEqual(keys.map((k) => k.line))
    expect(bashKeys('scripts/install-daemon.sh', 'K2_DAEMON_PUBKEYS')).toEqual(keys.map((k) => k.line))
  })

  it('brand/k5 carries the same keys as brand/k2', () => {
    expect(printed(['--brand', 'brand/k5'])).toEqual(printed([]))
  })

  it('brand/xy holds a placeholder key that is none of K2\'s', () => {
    const [k] = printed(['--brand', 'brand/xy'])
    expect(k.role).toBe('primary')
    for (const own of [...printed([]), { role: 'retired', ...K2_RETIRED }]) {
      expect(k.id).not.toBe(own.id)
      expect(k.line).not.toBe(own.line)
    }
  })

  it('brand/xy given K2\'s primary key on purpose is refused by the ship check, the overlay and the shell values', () => {
    const dir = xyWithKey('xy-our-key', K2_PRIMARY)
    const msg = `carries the ceremony's update key ${K2_PRIMARY.id}; only k2, k5 and k5-preview may ship it`
    expect(refused(['update-keys', '--brand', dir])).toContain(msg)
    expect(refused(['tauri', '--brand', dir])).toContain(msg)
    expect(refused(['shell', '--brand', dir])).toContain(msg)
  })

  it('brand/xy given the M5\'s primary U2b or the backup U3 is refused too', () => {
    for (const k of [K2_PRIMARY_M5, K2_BACKUP]) {
      const dir = xyWithKey(`xy-key-${k.id}`, k)
      expect(refused(['update-keys', '--brand', dir])).toContain(`carries the ceremony's update key ${k.id}; only k2, k5 and k5-preview may ship it`)
    }
  })

  it('brand/xy given the retired key U1 is refused too', () => {
    const dir = xyWithKey('xy-retired-key', K2_RETIRED)
    expect(refused(['update-keys', '--brand', dir])).toContain(`carries the ceremony's update key ${K2_RETIRED.id}`)
  })

  it('brand/xy given its own fresh key passes', () => {
    const dir = xyWithKey('xy-fresh-key', throwawayKey())
    expect(run(['update-keys', '--brand', dir])).toContain("xy's update keys are its own")
  })

  it('ours is k2 or k5 in this repo\'s own brand/<id>, the rule of crates/k2-brand/src/ours.rs', async () => {
    // A plain path, not a file URL: Vite reads a URL's %20 (a space in the
    // checkout's path) as a name and can't find the file.
    const mod = await import(/* @vite-ignore */ SCRIPT)
    expect(mod.isOurs('k2', join(ROOT, 'brand/k2'))).toBe(true)
    expect(mod.isOurs('k5', join(ROOT, 'brand/k5'))).toBe(true)
    expect(mod.isOurs('xy', join(ROOT, 'brand/xy'))).toBe(false)
    expect(mod.isOurs('k5', join(ROOT, 'brand/k2'))).toBe(false)
    expect(mod.isOurs('k2', brandFolder('brand/k2', ''))).toBe(false)
  })

  it('a brand of ours with keys other than the ceremony\'s is refused', async () => {
    // A plain path, not a file URL: Vite reads a URL's %20 (a space in the
    // checkout's path) as a name and can't find the file.
    const mod = await import(/* @vite-ignore */ SCRIPT)
    const keys = [{ role: 'primary', key_id: TEST_KEY.id, pubkey: TEST_KEY.line }]
    expect(mod.updateKeyProblems({ file: join(ROOT, 'brand/k2/brand.toml'), id: 'k2', ours: true, update: { keys } }).join('\n')).toContain(
      "brand k2 must carry exactly the ceremony's update keys",
    )
  })

  it('a copy of brand/k2 in a folder named k2 outside the repo\'s brand/ is not ours: our values and our keys are refused', () => {
    const k2 = readFileSync(join(ROOT, 'brand/k2/brand.toml'), 'utf8')
    const company = field(join(ROOT, 'brand/k2/brand.toml'), 'names', 'company')
    const copy = brandFolder('copy/brand/k2', k2)
    expect(refused(['update-keys', '--brand', copy])).toContain(`names.company is the default brand's own value "${company}": a brand that isn't ours sets its own`)
    // Its own names, sign-in name, site, support and contact addresses, repo
    // and feed, but still our keys.
    const site = field(join(ROOT, 'brand/k2/brand.toml'), 'links', 'site')
    const support = field(join(ROOT, 'brand/k2/brand.toml'), 'links', 'support_email')
    const contact = field(join(ROOT, 'brand/k2/brand.toml'), 'links', 'contact_email')
    const repo = field(join(ROOT, 'brand/k2/brand.toml'), 'links', 'repo')
    const feed = field(join(ROOT, 'brand/k2/brand.toml'), 'package', 'update_feed')
    const login = field(join(ROOT, 'brand/k2/brand.toml'), 'names', 'login')
    const own = k2
      .replace(`company = "${company}"`, 'company = "Acme Inc"')
      .replace(`login = "${login}"`, 'login = "Acme Account"')
      .replace(`site = "${site}"`, 'site = "https://acme.example"')
      .replace(`support_email = "${support}"`, 'support_email = "help@acme.example"')
      .replace(`contact_email = "${contact}"`, 'contact_email = "hello@acme.example"')
      .replace(`repo = "${repo}"`, 'repo = "https://acme.example/source"')
      .replace(`update_feed = "${feed}"`, 'update_feed = "https://updates.example/acme/latest.json"')
    const ownCopy = brandFolder('copy-own/brand/k2', own)
    expect(refused(['update-keys', '--brand', ownCopy])).toContain(`carries the ceremony's update key ${K2_PRIMARY.id}; only k2, k5 and k5-preview may ship it`)
    // Given a key of its own it passes the ship check: it is another brand.
    const fresh = brandFolder('copy-fresh/brand/k2', own.slice(0, own.indexOf('[update]')) + updateTable(TEST_KEY) + own.slice(own.indexOf('\n]\n', own.indexOf('[update]')) + 3))
    expect(run(['update-keys', '--brand', fresh])).toContain("k2's update keys are its own")
  })

  it.each([
    ['no-update', (t: string) => t.replace(/\[update\][\s\S]*?\n\]\n/, ''), '[update] is missing'],
    ['bad-line', (t: string) => t.replace(TEST_KEY.line, 'RWQnotakey'), 'update.keys[0].pubkey is not a minisign public key line'],
    ['bad-id', (t: string) => t.replace(`key_id = "${TEST_KEY.id}"`, 'key_id = "0000000000000000"'), `is not the pubkey's key id (${TEST_KEY.id})`],
    ['bad-role', (t: string) => t.replace('role = "primary"', 'role = "spare"'), 'must be primary or backup'],
  ])('%s is refused', (name, edit, msg) => {
    const dir = brandFolder(name, edit(GOOD))
    expect(refused(['update-keys', '--brand', dir])).toContain(msg)
  })
})

describe('a run through a linked path', () => {
  // A macOS temp folder under /var is a symlink to /private/var. The script
  // used to compare the path it was started as with its own resolved path,
  // so a run through any linked path quietly did nothing: a brand build
  // would have shipped the default brand's values.
  it('still runs, and prints the same values', () => {
    const dir = mkdtempSync(join(tmpdir(), 'brand-values-link-'))
    try {
      const link = join(dir, 'scripts')
      symlinkSync(join(ROOT, 'scripts'), link)
      const direct = execFileSync(process.execPath, [SCRIPT, 'renderer', '--print'], { cwd: ROOT, encoding: 'utf8' })
      const linked = execFileSync(process.execPath, [join(link, 'brand-values.mjs'), 'renderer', '--print'], { cwd: ROOT, encoding: 'utf8' })
      expect(direct.length).toBeGreaterThan(0)
      expect(linked).toBe(direct)
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  })
})

describe('the web loader and the bundle page take the brand product name', () => {
  const loader = (brand: string) => {
    const dir = mkdtempSync(join(scratch, `web-loader-${brand}-`))
    run(['web-loader', '--brand', `brand/${brand}`, '--out', dir])
    return (name: string) => readFileSync(join(dir, name), 'utf8')
  }

  it('leaves brand k2 loader files as they are', () => {
    const got = loader('k2')
    for (const name of ['index.html', 'loader.js']) {
      expect(got(name)).toBe(readFileSync(join(ROOT, 'web/loader', name), 'utf8'))
    }
  })

  it('says K5 for brand k5 and the partner name for xy, names a program reads kept', () => {
    const k5 = loader('k5')
    expect(k5('index.html')).toContain('<title>K5</title>')
    expect(k5('index.html')).toContain("' | K5'")
    const xy = loader('xy')
    const html = xy('index.html')
    const js = xy('loader.js')
    expect(html).toContain('<title>Globex Desk</title>')
    expect(html).toContain("' | Globex Desk'")
    expect(js).toContain("'Could not reach this Globex Desk server.")
    expect(js).toContain('root.K2Loader = api')
    for (const text of [html, js]) {
      expect(text).not.toMatch(/'[^'\n]*(?<![A-Za-z0-9_.$/@-])K2(?![A-Za-z0-9_])[^'\n]*'/)
      expect(text).not.toContain('<title>K2</title>')
    }
  })

  it('brands the bundle page the same way (viteBrandValues transformIndexHtml)', async () => {
    const mod = await import(/* @vite-ignore */ SCRIPT)
    const page = readFileSync(join(ROOT, 'src/renderer/index.html'), 'utf8')
    const out = mod.brandWebText(page, { product: 'Globex Desk' })
    expect(out).toContain('<title>Globex Desk</title>')
    expect(out).toContain("'localhost | Globex Desk'")
    expect(out).toContain("' | Globex Desk'")
    expect(mod.brandWebText(page, { product: 'K2' })).toBe(page)
    expect(mod.brandWebText("<title>K2</title> 'K2 &'", { product: "A<B'C" })).toBe("<title>A&lt;B'C</title> 'A\\x3cB\\'C &'")
    expect(typeof mod.viteBrandValues().transformIndexHtml).toBe('function')
  })
})

describe('the brand\'s logo and tab icons ([look] mark and favicons)', () => {
  /** A file the readers take: a PNG's signature and IHDR of `size`, an ICO
   *  header, or a plain SVG. */
  const png = (size: number, pad = 0): Buffer => {
    const b = Buffer.alloc(33 + pad)
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(b, 0)
    b.writeUInt32BE(13, 8)
    b.write('IHDR', 12, 'latin1')
    b.writeUInt32BE(size, 16)
    b.writeUInt32BE(size, 20)
    return b
  }
  const ICO = Buffer.from([0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0])
  const SVG = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32" rx="5" fill="#1F4FD8"/></svg>\n'
  const FAVICONS: Record<string, Buffer> = {
    'favicon.ico': ICO,
    'favicon-16.png': png(16),
    'favicon-32.png': png(32),
    'apple-touch-icon.png': png(180),
    'icon-192.png': png(192),
    'icon-512.png': png(512),
    'favicon.svg': Buffer.from(SVG),
  }
  /** GOOD with a mark and a favicons folder; `change` edits the files. */
  function iconBrand(name: string, change: (dir: string) => void = () => {}, look = 'mark = "icons/mark.svg"\nfavicons = "icons/favicons"'): string {
    const dir = brandFolder(name, `${GOOD}[look]\n${look}\n`)
    mkdirSync(join(dir, 'icons/favicons'), { recursive: true })
    writeFileSync(join(dir, 'icons/mark.svg'), SVG)
    for (const [n, data] of Object.entries(FAVICONS)) writeFileSync(join(dir, 'icons/favicons', n), data)
    change(dir)
    return dir
  }

  it('brand/k2 has none: its module says null', () => {
    const k2 = run(['renderer', '--print'])
    expect(k2.split('\n')).toContain('export const BRAND_MARK: string | null = null')
  })

  it('a brand\'s mark is in its module as a data URL of the file, byte for byte', () => {
    const out = run(['renderer', '--print', '--brand', iconBrand('icons-good')])
    const m = out.match(/^export const BRAND_MARK: string \| null = '(data:image\/svg\+xml;base64,[A-Za-z0-9+/=]+)'$/m)
    expect(m, out).not.toBeNull()
    expect(Buffer.from(m![1].split(',')[1], 'base64').toString('utf8')).toBe(SVG)
  })

  it('a PNG mark is taken as image/png', () => {
    const dir = iconBrand('icons-png', (d) => writeFileSync(join(d, 'icons/mark.png'), png(64)), 'mark = "icons/mark.png"')
    expect(run(['renderer', '--print', '--brand', dir])).toContain("BRAND_MARK: string | null = 'data:image/png;base64,")
  })

  it('refuses a missing, oversized or unsafe mark, and a path out of the brand folder', () => {
    const cases: [string, (d: string) => void, string, string][] = [
      ['missing', (d) => rmSync(join(d, 'icons/mark.svg')), 'mark = "icons/mark.svg"', 'look.mark "icons/mark.svg" is not a file in the brand folder'],
      ['big', (d) => writeFileSync(join(d, 'icons/mark.svg'), SVG + ' '.repeat(64 * 1024)), 'mark = "icons/mark.svg"', 'more than 65536'],
      ['script', (d) => writeFileSync(join(d, 'icons/mark.svg'), '<svg><script>alert(1)</script></svg>'), 'mark = "icons/mark.svg"', 'holds a <script>'],
      ['href', (d) => writeFileSync(join(d, 'icons/mark.svg'), '<svg><image href="https://x.example/a.png"/></svg>'), 'mark = "icons/mark.svg"', 'holds a link out of itself'],
      ['notpng', (d) => writeFileSync(join(d, 'icons/mark.png'), SVG), 'mark = "icons/mark.png"', 'look.mark "icons/mark.png" is not a PNG'],
      ['gif', () => {}, 'mark = "icons/mark.gif"', 'must be an .svg or a .png file'],
      ['dotdot', () => {}, 'mark = "../mark.svg"', 'must be a path inside the brand folder'],
    ]
    for (const [name, change, look, want] of cases) {
      expect(refused(['renderer', '--print', '--brand', iconBrand(`icons-bad-${name}`, change, look)]), name).toContain(want)
    }
  })

  it('refuses a favicons folder with a file missing, of the wrong size, too big, or one it does not know', () => {
    const fav = 'favicons = "icons/favicons"'
    const cases: [string, (d: string) => void, string][] = [
      ['missing', (d) => rmSync(join(d, 'icons/favicons/apple-touch-icon.png')), 'has no apple-touch-icon.png'],
      ['size', (d) => writeFileSync(join(d, 'icons/favicons/favicon-32.png'), png(31)), 'favicon-32.png is 31x31, not 32x32'],
      ['big', (d) => writeFileSync(join(d, 'icons/favicons/icon-512.png'), png(512, 128 * 1024)), 'more than 131072'],
      ['extra', (d) => writeFileSync(join(d, 'icons/favicons/notes.txt'), 'x'), 'holds notes.txt, which it does not know'],
      ['ico', (d) => writeFileSync(join(d, 'icons/favicons/favicon.ico'), png(32)), 'favicon.ico is not an ICO file'],
      ['nofolder', (d) => rmSync(join(d, 'icons/favicons'), { recursive: true }), 'is not a folder in the brand folder'],
    ]
    for (const [name, change, want] of cases) {
      expect(refused(['renderer', '--print', '--brand', iconBrand(`fav-bad-${name}`, change, fav)]), name).toContain(want)
    }
    // favicon.svg is optional.
    run(['renderer', '--print', '--brand', iconBrand('fav-nosvg', (d) => rmSync(join(d, 'icons/favicons/favicon.svg')), fav)])
  })

  it('the bundle page links the brand\'s icons from the bundle, and brand/k2\'s page is as it is', async () => {
    const mod = await import(/* @vite-ignore */ SCRIPT)
    const page = readFileSync(join(ROOT, 'src/renderer/index.html'), 'utf8')
    const k2 = mod.readBrand(join(ROOT, 'brand/k2'))
    expect(k2.mark).toBeNull()
    expect(k2.favicons).toBeNull()
    expect(mod.brandFavicons(page, k2, '/app/1.0.0/brand-icons/')).toBe(page)
    const brand = mod.readBrand(iconBrand('icons-page'))
    const out = mod.brandFavicons(page, brand, '/app/1.0.0/brand-icons/')
    expect(out).not.toContain('href="/favicon.ico"')
    expect(out).not.toContain('Absolute origin path')
    for (const link of [
      '<link rel="icon" href="/app/1.0.0/brand-icons/favicon.ico" sizes="any" />',
      '<link rel="icon" type="image/svg+xml" href="/app/1.0.0/brand-icons/favicon.svg" />',
      '<link rel="icon" type="image/png" href="/app/1.0.0/brand-icons/favicon-32.png" sizes="32x32" />',
      '<link rel="icon" type="image/png" href="/app/1.0.0/brand-icons/favicon-16.png" sizes="16x16" />',
      '<link rel="apple-touch-icon" href="/app/1.0.0/brand-icons/apple-touch-icon.png" sizes="180x180" />',
    ]) {
      expect(out).toContain(`    ${link}\n`)
    }
    expect(() => mod.brandFavicons('<html></html>', brand, '/')).toThrow(/0 runs of <link rel="icon">/)
  })

  it('the Vite hook puts the icons in the bundle under brand-icons/ and links them under its base', async () => {
    const mod = await import(/* @vite-ignore */ SCRIPT)
    const dir = iconBrand('icons-vite')
    const page = readFileSync(join(ROOT, 'src/renderer/index.html'), 'utf8')
    const saved = process.env.K2_BRAND_DIR
    process.env.K2_BRAND_DIR = dir
    try {
      const plugin = mod.viteBrandValues()
      plugin.configResolved({ base: '/app/9.9.9/', command: 'build' })
      expect(plugin.transformIndexHtml(page)).toContain('href="/app/9.9.9/brand-icons/favicon-32.png"')
      const emitted: { fileName: string; source: Buffer }[] = []
      plugin.generateBundle.call({ emitFile: (f: { fileName: string; source: Buffer }) => emitted.push(f) })
      expect(emitted.map((f) => f.fileName).sort()).toEqual(Object.keys(FAVICONS).map((n) => `brand-icons/${n}`).sort())
      for (const f of emitted) expect(Buffer.compare(f.source, FAVICONS[f.fileName.slice('brand-icons/'.length)])).toBe(0)
      // A dev server keeps the page's own links.
      const dev = mod.viteBrandValues()
      dev.configResolved({ base: '/', command: 'serve' })
      expect(dev.transformIndexHtml(page)).toContain('href="/favicon.ico"')
    } finally {
      if (saved === undefined) delete process.env.K2_BRAND_DIR
      else process.env.K2_BRAND_DIR = saved
    }
  })

  it('the web loader carries the brand\'s icons beside it, linked from the origin\'s root', () => {
    const out = mkdtempSync(join(scratch, 'web-loader-icons-'))
    run(['web-loader', '--brand', iconBrand('icons-loader'), '--out', out])
    expect(readdirSync(out).sort()).toEqual([...Object.keys(FAVICONS), 'index.html', 'loader.js'].sort())
    for (const [n, data] of Object.entries(FAVICONS)) expect(Buffer.compare(readFileSync(join(out, n)), data), n).toBe(0)
    const html = readFileSync(join(out, 'index.html'), 'utf8')
    expect(html).toContain('<link rel="icon" type="image/svg+xml" href="/favicon.svg" />')
    expect(html).toContain('<link rel="apple-touch-icon" href="/apple-touch-icon.png" sizes="180x180" />')
  })
})

describe('the hosts and names a partner build shows: its own, never ours', () => {
  /** `export const NAME: <type> = <value>` from a printed module. */
  const exported = (text: string, name: string): string => {
    const m = text.match(new RegExp(`^export const ${name}: [^=]+ = (.*)$`, 'm'))
    if (!m) throw new Error(`no export ${name} in:\n${text}`)
    return m[1]
  }

  it('brand/k2: the values the renderer spelled before, appended after the base exports', () => {
    const brand = run(['renderer', '--print'])
    expect(exported(brand, 'SERVER_AGENT_NAME')).toBe("'Kessel'")
    expect(exported(brand, 'TERMINAL_ENGINE_NAME')).toBe("'Kessel'")
    expect(exported(brand, 'REPO_URL')).toBe("'https://github.com/AlakazamLabs/K5'")
    expect(exported(brand, 'TERMS_URL')).toBe("''")
    expect(exported(brand, 'PRIVACY_URL')).toBe("''")
    const hosts = readFileSync(join(ROOT, 'src/renderer/lib/hosts.generated.ts'), 'utf8')
    expect(exported(hosts, 'DASHBOARD_URL')).toBe("'https://k2.dev/dashboard'")
    expect(exported(hosts, 'RELAY_HOST')).toBe("'relay.k2.dev'")
    expect(exported(hosts, 'CONNECT_BASE')).toBe("'https://connect.k2.dev'")
  })

  it('brand/xy: its own control hosts, no dashboard, a neutral lead agent and a plain terminal name', () => {
    const brand = run(['renderer', '--print', '--brand', 'brand/xy'])
    expect(exported(brand, 'SERVER_AGENT_NAME')).toBe("'Server Assistant'")
    expect(exported(brand, 'TERMINAL_ENGINE_NAME')).toBe("'Terminal'")
    expect(exported(brand, 'REPO_URL')).toBe("'https://desk.example.invalid/source'")
    expect(exported(brand, 'TERMS_URL')).toBe("'https://desk.example.invalid/terms'")
    expect(exported(brand, 'PRIVACY_URL')).toBe("'https://desk.example.invalid/privacy'")
    const hosts = run(['hosts', '--print', '--brand', 'brand/xy'])
    expect(exported(hosts, 'DASHBOARD_URL')).toBe("''")
    expect(exported(hosts, 'RELAY_HOST')).toBe("'relay.k5.dev'")
    expect(exported(hosts, 'CONNECT_BASE')).toBe("'https://connect.k5.dev'")
    // The values (not the comments, which minifying drops) name none of ours.
    for (const line of [brand, hosts].join('\n').split('\n').filter((l) => l.startsWith('export const '))) {
      expect(line).not.toMatch(/k2\.dev|Kessel/)
    }
  })

  it('a partner brand names its own lead agent when its file does', () => {
    const dir = brandFolder('agent-named', `${GOOD}[agent]\nserver_name = "Acme Guide"\n`)
    expect(exported(run(['renderer', '--print', '--brand', dir]), 'SERVER_AGENT_NAME')).toBe("'Acme Guide'")
  })
})

describe('the Help explorer catalog and the widget kit manifest a brand\'s build reads', () => {
  it('our brands read the committed catalog; a brand that isn\'t ours needs its own, and gets it', async () => {
    const mod = await import(/* @vite-ignore */ SCRIPT)
    const k2 = mod.readBrand(join(ROOT, 'brand/k2'))
    const xy = mod.readBrand(join(ROOT, 'brand/xy'))
    expect(mod.catalogFor(k2, {})).toBeNull()
    expect(() => mod.catalogFor(xy, {})).toThrow(/brand xy isn't ours, so its Help explorer needs its own CLI catalog/)
    const own = join(scratch, 'xy-catalog.json')
    writeFileSync(own, '{}\n')
    expect(mod.catalogFor(xy, { K2_CLI_CATALOG: own })).toBe(own)
    expect(() => mod.catalogFor(xy, { K2_CLI_CATALOG: join(scratch, 'nope.json') })).toThrow(/is not a file/)
    const saved = process.env.K2_BRAND_DIR
    const savedCat = process.env.K2_CLI_CATALOG
    process.env.K2_BRAND_DIR = 'brand/xy'
    process.env.K2_CLI_CATALOG = own
    try {
      const plugin = mod.viteBrandCatalog()
      expect(plugin.enforce).toBe('pre')
      plugin.configResolved()
      expect(plugin.resolveId('@shared/cli-catalog.generated.json')).toBe(own)
      expect(plugin.resolveId(mod.CATALOG_SOURCE)).toBe(own)
      expect(plugin.resolveId(join(ROOT, 'src/shared/zen-lib.json'))).toBeNull()
    } finally {
      if (saved === undefined) delete process.env.K2_BRAND_DIR
      else process.env.K2_BRAND_DIR = saved
      if (savedCat === undefined) delete process.env.K2_CLI_CATALOG
      else process.env.K2_CLI_CATALOG = savedCat
    }
  })

  it('the widget kit\'s titles and notes name the brand\'s product; names a program reads and other fields stay', async () => {
    const mod = await import(/* @vite-ignore */ SCRIPT)
    const text = readFileSync(join(ROOT, 'src/shared/zen-lib.json'), 'utf8')
    expect(mod.brandZenLibJson(text, { product: 'K2' })).toBe(text)
    const before = JSON.parse(text)
    const after = JSON.parse(mod.brandZenLibJson(text, { product: 'Globex Desk' }))
    expect(after.libs.length).toBe(before.libs.length)
    let renamed = 0
    before.libs.forEach((lib: Record<string, unknown>, i: number) => {
      const got = after.libs[i] as Record<string, unknown>
      for (const [k, v] of Object.entries(lib)) {
        if (k === 'title' || k === 'notes') {
          const want = (v as string).replace(/(?<![A-Za-z0-9_.$/@-])K2(?![A-Za-z0-9_])/g, 'Globex Desk')
          expect(got[k], `${lib.id}.${k}`).toBe(want)
          if (want !== v) renamed++
          expect(got[k] as string).not.toMatch(/(?<![A-Za-z0-9_.$/@-])K2(?![A-Za-z0-9_])/)
        } else {
          expect(got[k], `${lib.id}.${k}`).toEqual(v)
        }
      }
    })
    expect(renamed).toBeGreaterThan(5)
    expect(JSON.stringify(after)).toContain('K2Diff.render(')
  })

  it('the live views\' samples lose their spec notes and name the brand\'s product; _view stays', async () => {
    const mod = await import(/* @vite-ignore */ SCRIPT)
    const files = readdirSync(mod.LIVE_VIEW_SAMPLES, { recursive: true }).map(String).filter((f: string) => f.endsWith('.json'))
    expect(files.length).toBeGreaterThan(10)
    const word = /(?<![A-Za-z0-9_.$/@-])K2(?![A-Za-z0-9_])/
    let views = 0
    for (const f of files) {
      const text = readFileSync(join(mod.LIVE_VIEW_SAMPLES, f), 'utf8')
      expect(mod.brandLiveSampleJson(text, { product: 'K2' })).toBe(text)
      const out = JSON.parse(mod.brandLiveSampleJson(text, { product: 'Globex Desk' }))
      const walk = (v: unknown): void => {
        if (typeof v === 'string') expect(v, f).not.toMatch(word)
        else if (Array.isArray(v)) v.forEach(walk)
        else if (v && typeof v === 'object') {
          for (const [k, x] of Object.entries(v)) {
            if (k.startsWith('_')) expect(k, f).toBe('_view')
            if (k === '_view') views++
            walk(x)
          }
        }
      }
      walk(out)
    }
    expect(views).toBeGreaterThan(0)
    const saves = JSON.parse(mod.brandLiveSampleJson(readFileSync(join(mod.LIVE_VIEW_SAMPLES, 'scene/samples/saves.json'), 'utf8'), { product: 'Globex Desk' }))
    const titles = JSON.stringify(saves)
    expect(titles).toContain("a save Globex Desk can't keep live: declined, edits pause")
    expect(titles).toContain('the file is moved or deleted outside Globex Desk: missing')
    expect(titles).toContain('The file was deleted or moved outside Globex Desk.')
    expect(mod.brandLiveSampleJson('{"form":"visible range (K2 Design ask 1)","_note":"x"}', { product: 'Globex Desk' })).toBe('{\n "form": "visible range"\n}\n')
  })

  it('the Styles\' descriptions name the brand\'s product (Settings → Theme)', async () => {
    const mod = await import(/* @vite-ignore */ SCRIPT)
    const text = readFileSync(mod.STYLES_SOURCE, 'utf8')
    expect(mod.brandModuleStrings(text, { product: 'K2' })).toBe(text)
    const out = mod.brandModuleStrings(text, { product: 'Globex Desk' })
    expect(out).toContain('Rounded and calm, like the Globex Desk phone app.')
    expect(out).not.toMatch(/(?<![A-Za-z0-9_.$/@-])K2(?![A-Za-z0-9_])/)
  })

  it('the widget capabilities\' words name the brand\'s product, in strings only', async () => {
    const mod = await import(/* @vite-ignore */ SCRIPT)
    const text = readFileSync(mod.CAPS_SOURCE, 'utf8')
    expect(mod.brandModuleStrings(text, { product: 'K2' })).toBe(text)
    const out = mod.brandModuleStrings(text, { product: 'Globex Desk' })
    expect(out).toContain("Globex Desk's own sheet outside the widget")
    expect(out).toContain('export interface K2CapInfo')
    expect(out).toContain('export const K2_CAPS = {')
    expect(out.split('\n').filter((l: string) => !/^\s*(\/\/|\*|\/\*)/.test(l)).join('\n')).not.toMatch(/['"][^'"\n]*(?<![A-Za-z0-9_.$/@-])K2(?![A-Za-z0-9_])[^'"\n]*['"]/)
    expect(mod.brandModuleStrings(`x = 'K2\\'s own' + "say \\"K2\\"" // K2`, { product: "A'B\"C" })).toBe(`x = 'A\\'B"C\\'s own' + "say \\"A'B\\"C\\"" // K2`)
  })
})
