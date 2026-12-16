#!/usr/bin/env node
// The brand's values for the builds that are not cargo: the renderer and the
// packagers. Read from one brand file, `brand/<id>/brand.toml`, when building;
// nothing reads them at run time.
//
// The brand folder is --brand DIR, else K2_BRAND_DIR (the variable
// crates/k2-brand's build script reads), else brand/k2. A relative folder is
// read from the repo root.
//
//   node scripts/brand-values.mjs renderer [--check]
//       write src/renderer/lib/brand.generated.ts (the product's name, the
//       command's name, its aliases, the brand id, the company, the lockup,
//       the site, the support address and the contact address); --check
//       exits 1 when the file is
//       not what this brand makes. The committed file is brand/k2's. It
//       also writes (or checks) src/renderer/lib/hosts.generated.ts: the
//       box zone (zones.label) and the sign-in edge's zone (zones.app),
//       which src/renderer/lib/hosts.ts reads (`hosts --print` prints it).
//   node scripts/brand-values.mjs renderer --print
//       print that file instead of writing it.
//   node scripts/brand-values.mjs renderer --out FILE
//       write it to FILE instead (a test or a look at another brand's,
//       leaving the committed file alone).
//   node scripts/brand-values.mjs tauri [--out FILE]
//       print (or write) the Tauri config overlay: the app's name, the
//       bundle id, the update feed, the primary update key, and the
//       bundle's short and long descriptions (the company, the product) and homepage
//       (the site). A brand build passes the file to
//       `tauri build --config <file>`, which merges it over
//       src-tauri/tauri.conf.json. A brand with cli.no_bash true also gets
//       bundle.resources without the shell CLI (cli/k2, cli/k2so). Any
//       other brand but k2 gets bundle.resources with its own copy of the
//       shell CLI at the script's place (build-cli.sh --brand, which its
//       build commands run first). A brand with [look] icons gets
//       bundle.icon: the files tauri.conf.json's bundle.icon names (and
//       icon.ico, the Windows program's icon) from its icons folder, each
//       checked (brandAppIcons). For brand/k2 it changes nothing: that
//       file already holds the same values, and
//       src/renderer/lib/brand-values.test.ts fails when they drift.
//   node scripts/brand-values.mjs icns
//       print the .icns the Mac helper apps (K5 Daemon.app, K5 Screen.app)
//       carry: the brand's own ([look] icons, checked as tauri's are), else
//       src-tauri/icons/icon.icns; an absolute path.
//   node scripts/brand-values.mjs dmg-background
//       print the disk image's background (release.sh, release-mac.sh): a
//       brand with [look] icons has its own <icons>/dmg-background.png (a
//       660x400 PNG, made by scripts/brand/dmg-background.py: no words on
//       it but the maker's wordmark), else src-tauri/icons/dmg-background.png;
//       an absolute path. `tauri` puts the same file in the overlay's
//       bundle.macOS.dmg.background.
//   node scripts/brand-values.mjs web-loader --out DIR
//       write the web loader (web/loader/index.html and loader.js) to DIR
//       with the brand's product name in its title and messages
//       (brandWebText; the web bundle's index.html gets the same through
//       viteBrandValues). A brand with [look] favicons: their files beside
//       it and its icon links naming them (brandFavicons). For brand/k2 the
//       files as they are.
//   node scripts/brand-values.mjs shell
//       print the values as shell assignments (BRAND_ID, BRAND_PRODUCT,
//       BRAND_CLI, BRAND_CLI_ALIASES, BRAND_COMPANY, BRAND_LOCKUP,
//       BRAND_SITE, BRAND_SUPPORT_EMAIL, BRAND_BUNDLE_ID, BRAND_UPDATE_FEED,
//       BRAND_DESKTOP_ID, BRAND_GUI_BINARY, BRAND_UPDATE_PUBKEYS,
//       BRAND_NO_BASH 1 or 0, then the app's identity made from bundle_id:
//       BRAND_ID_PREFIX, one BRAND_HELPER_ID_<PART> per helper,
//       BRAND_LAUNCHD_<PART>, BRAND_KEYCHAIN_<PART>, BRAND_URL_SCHEME,
//       BRAND_HOME), for a packaging script to eval.
//   node scripts/brand-values.mjs info-plist [--out FILE]
//       print (or write) the app's Info.plist for the brand:
//       src-tauri/Info.plist with the product's name in its usage strings.
//       For brand/k2 it is that file byte for byte.
//   node scripts/brand-values.mjs update-keys
//       the ship check for [update]: our brands must carry exactly K2's own
//       update keys (the ceremony's, in crates/k2-release-keys); any other
//       brand must carry none of them (nor the retired U1), by key id or by
//       key. Exits 1 and says why when not. tauri and shell refuse the same
//       way. crates/k2-release-keys/build.rs refuses it at build time too.
//
// Ours is k2 or k5 read from this repo's own brand/<id> (isOurs: the rule
// of crates/k2-brand/src/ours.rs). A copy of brand/k2 in another folder is
// not ours.
//
// Two names, never made from each other: the product's
// ([names] product, for prose and screens) and the command's ([cli] name,
// for anything typed or copied). The app's shown name is the product's.
//
// The company, the lockup, the site, the support and contact addresses and
// the source repo resolve the way k2-brand resolves them
// (crates/k2-brand/src/brand_file.rs parse_fields): names.company,
// links.site, links.support_email, links.contact_email and links.repo are
// the file's own, else the default brand file's (brand/k2); names.lockup is
// the file's own, else "<product> by <company>". A brand that isn't ours
// must set those five, and not to the default brand's value, nor
// package.update_feed (when it has [package]), the way k2-brand refuses
// them (SETS_ITS_OWN), with the same words.
//
// The reader takes the brand file's own small shape (top-level keys,
// [tables], strings, integers, true and false, a list of inline tables)
// and refuses anything else, naming the file and the field, the way
// k2-brand does.

import { existsSync, lstatSync, readdirSync, readFileSync, realpathSync, writeFileSync, mkdirSync } from 'node:fs'
import { basename, dirname, isAbsolute, join, relative, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

export const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..')
export const RENDERER_OUT = join(ROOT, 'src/renderer/lib/brand.generated.ts')
export const HOSTS_OUT = join(ROOT, 'src/renderer/lib/hosts.generated.ts')
const DEFAULT_BRAND = 'brand/k2'
const COMMAND_NAME = /^[a-z][a-z0-9]{1,11}$/
const MODES = new Set(['silent', 'notice', 'tombstone'])
/** The keys [package] holds. All four are required when a build asks for
 *  packaging values; the renderer needs none of them. update_feed may be
 *  "": the build never updates itself. */
const PACKAGE_KEYS = ['bundle_id', 'update_feed', 'desktop_id', 'gui_binary']
/** The optional [package] keys: url_scheme ("" or left out: none). */
const PACKAGE_OPTIONAL = ['url_scheme']
/** The helpers nested in the app (`<bundle id>.<part>`), the launchd jobs
 *  and the keychain services (`<prefix>.<part>`): crates/k2-brand's
 *  HELPER_PARTS, LAUNCHD_PARTS and KEYCHAIN_PARTS, in the same order. */
export const HELPER_PARTS = ['daemon', 'screen', 'ptyd', 'export', 'deckrender', 'scenerender', 'cli']
export const LAUNCHD_PARTS = ['daemon', 'menubar', 'heartbeat', 'deskd', 'claude-auth']
export const KEYCHAIN_PARTS = ['vault', 'connect.account', 'connect.host-token', 'connect.host-password', 'voice.device']
export const INFO_PLIST = join(ROOT, 'src-tauri/Info.plist')
/** The keys one [update] key holds. */
const UPDATE_KEY_KEYS = ['role', 'key_id', 'pubkey']
/** The ids of our brands, which ship K2's own update keys (the update-key
 *  ceremony's) when read from this repo's own brand/<id>
 *  (crates/k2-brand/src/ours.rs OUR_IDS). */
export const OWN_KEY_BRANDS = ['k2', 'k5', 'k5-preview']

/** The brand `id`, read from the folder `dir`, is ours: `id` is one of
 *  OWN_KEY_BRANDS and `dir` is this repo's own brand/<id>, the two compared
 *  once made canonical (crates/k2-brand/src/ours.rs is_ours). `root` is the
 *  repo's root. */
export function isOurs(id, dir, root = ROOT) {
  const mine = join(root, 'brand', id)
  if (!OWN_KEY_BRANDS.includes(id) || !existsSync(dir) || !existsSync(mine)) return false
  return realpathSync(dir) === realpathSync(mine)
}
/** Where the ceremony writes K2's own keys, and the retired key U1. */
export const RELEASE_KEYS_RS = join(ROOT, 'crates/k2-release-keys/src/lib.rs')

/** The brand folder: the argument, else K2_BRAND_DIR, else brand/k2. */
export function brandDir(arg, env = process.env) {
  const d = arg || env.K2_BRAND_DIR || DEFAULT_BRAND
  return isAbsolute(d) ? d : join(ROOT, d)
}

/** A path as people read it: from the repo root, or whole when outside it. */
function shown(file) {
  const r = relative(ROOT, file)
  return r && !r.startsWith('..') ? r : file
}

function fail(file, msg) {
  throw new Error(`brand file ${shown(file)}: ${msg}`)
}

/** One value: a "string", an integer, true or false, a list of "strings",
 *  or a list of { k = "v", ... } tables (the list may span lines; the
 *  caller joined them). */
function parseValue(file, field, text) {
  const t = text.trim()
  let m = t.match(/^"([^"\\]*)"$/)
  if (m) return m[1]
  if (/^-?[0-9]+$/.test(t)) return Number(t)
  if (t === 'true' || t === 'false') return t === 'true'
  if (t.startsWith('[') && t.endsWith(']')) {
    const body = t.slice(1, -1).trim().replace(/,$/, '').trim()
    if (!body) return []
    if (!body.startsWith('{')) {
      const strings = body.split(',').map((s) => s.trim())
      if (!strings.every((s) => /^"[^"\\]*"$/.test(s))) fail(file, `${field} must be a list of "..." strings`)
      return strings.map((s) => s.slice(1, -1))
    }
    const items = []
    const re = /\{([^{}]*)\}\s*(,|$)/gy
    let pos = 0
    re.lastIndex = 0
    while (pos < body.length) {
      re.lastIndex = pos
      const it = re.exec(body)
      if (!it) fail(file, `${field} must be a list of { key = "...", ... } tables`)
      const obj = {}
      for (const pair of it[1].split(',').map((s) => s.trim()).filter(Boolean)) {
        const kv = pair.match(/^([a-z_]+)\s*=\s*"([^"\\]*)"$/)
        if (!kv) fail(file, `${field}[${items.length}] holds something this reader does not know: ${pair}`)
        obj[kv[1]] = kv[2]
      }
      items.push(obj)
      pos = re.lastIndex
      while (pos < body.length && /\s/.test(body[pos])) pos++
    }
    return items
  }
  fail(file, `${field} is not a string, an integer, true or false, or a list of tables: ${t}`)
}

/** The brand file as { top: {...}, tables: { name: {...} } }. */
function parseToml(file, text) {
  const doc = { top: {}, tables: {} }
  let cur = doc.top
  let curName = ''
  const lines = text.split('\n')
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i].replace(/(^|\s)#.*$/, '').trim()
    if (!line) continue
    const tm = line.match(/^\[([a-z_]+)\]$/)
    if (tm) {
      if (doc.tables[tm[1]]) fail(file, `[${tm[1]}] appears twice`)
      cur = doc.tables[tm[1]] = {}
      curName = tm[1]
      continue
    }
    const kv = line.match(/^([a-z_]+)\s*=\s*(.*)$/)
    if (!kv) fail(file, `line ${i + 1} is not key = value: ${line}`)
    let value = kv[2]
    if (value.startsWith('[') && !value.endsWith(']')) {
      while (++i < lines.length) {
        value += ' ' + lines[i].replace(/(^|\s)#.*$/, '').trim()
        if (value.trim().endsWith(']')) break
      }
    }
    const field = curName ? `${curName}.${kv[1]}` : kv[1]
    if (kv[1] in cur) fail(file, `${field} appears twice`)
    cur[kv[1]] = parseValue(file, field, value)
  }
  return doc
}

function text(file, obj, key, field) {
  const v = obj?.[key]
  if (typeof v !== 'string') fail(file, `${field} is missing or not a string`)
  if (!v) fail(file, `${field} is empty`)
  return v
}

/** `[table] key` when the file sets it, checked by `check`; else null. */
function own(file, doc, table, key, check) {
  const t = doc.tables[table]
  if (!t || !(key in t)) return null
  const v = text(file, t, key, `${table}.${key}`)
  check(file, `${table}.${key}`, v)
  return v
}

/** The file's own value, else the default brand's; reading the default
 *  brand itself (no base), a missing one is refused. */
function inherit(file, ownValue, base, key, field) {
  if (ownValue !== null) return ownValue
  if (base) return base[key]
  fail(file, `${field} is missing; the default brand file spells every field`)
}

function checkName(file, field, v) {
  if ([...v].length > 40 || v.trim() !== v || /[\u0000-\u001f\u007f]/.test(v)) {
    fail(file, `${field} "${v}" must be one line of 1 to 40 characters with no space at either end`)
  }
}

function checkHttps(file, field, v) {
  if (!/^https:\/\/[a-z0-9.-]+\.[a-z]+(\/\S*)?$/.test(v)) fail(file, `${field} "${v}" must be an https URL: https://<domain>[/<path>]`)
}

const DOMAIN = /^[a-z0-9-]+(\.[a-z0-9-]+)*\.[a-z]+$/

function checkDomain(file, field, v) {
  if (!DOMAIN.test(v)) fail(file, `${field} "${v}" must be a domain name in lower case`)
}

/** [zones] app, nameservers and edge_keys and [feeds] app_updates, each the
 *  file's own or the default brand's, checked for their shapes (crates/k2-brand
 *  and scripts/brand/lint.py hold a brand that isn't ours to its own). */
function hostFields(file, doc, base) {
  const zones = doc.tables.zones ?? {}
  const labelZone = inherit(file, own(file, doc, 'zones', 'label', checkDomain), base, 'labelZone', 'zones.label')
  const appZone = inherit(file, own(file, doc, 'zones', 'app', checkDomain), base, 'appZone', 'zones.app')
  if (appZone === labelZone) fail(file, `zones.app "${appZone}" is zones.label: the sign-in edge's zone is a zone of its own, beside the box zone`)
  let nameservers = null
  if ('nameservers' in zones) {
    nameservers = zones.nameservers
    const ok = Array.isArray(nameservers) && nameservers.length >= 2 && nameservers.every((n) => typeof n === 'string' && DOMAIN.test(n))
    if (!ok || new Set(nameservers).size !== nameservers.length) fail(file, 'zones.nameservers must be a list of two or more domain names in lower case, none twice')
  }
  nameservers = inherit(file, nameservers, base, 'nameservers', 'zones.nameservers')
  let edgeKeys = null
  if ('edge_keys' in zones) {
    edgeKeys = zones.edge_keys
    if (!Array.isArray(edgeKeys) || edgeKeys.length === 0) fail(file, 'zones.edge_keys must be a list of { kid, pubkey } tables, at least one')
    edgeKeys = edgeKeys.map((k, i) => {
      const f = `zones.edge_keys[${i}]`
      const bad = typeof k === 'object' ? Object.keys(k).find((x) => x !== 'kid' && x !== 'pubkey') : 'it'
      if (bad) fail(file, `${f} holds a key it does not know: ${bad} (it knows kid and pubkey)`)
      const kid = text(file, k, 'kid', `${f}.kid`)
      const pubkey = text(file, k, 'pubkey', `${f}.pubkey`)
      if (!/^[A-Za-z0-9._-]{1,64}$/.test(kid)) fail(file, `${f}.kid "${kid}" must be 1 to 64 letters, digits, dots, dashes and underscores`)
      if (!/^[A-Za-z0-9+/]{43}=$/.test(pubkey) || Buffer.from(pubkey, 'base64').length !== 32) fail(file, `${f}.pubkey is not an Ed25519 public key: standard base64 of 32 bytes`)
      return { kid, pubkey }
    })
  }
  edgeKeys = inherit(file, edgeKeys, base, 'edgeKeys', 'zones.edge_keys')
  const feeds = doc.tables.feeds ?? {}
  let appUpdates = null
  if ('app_updates' in feeds) {
    appUpdates = feeds.app_updates
    if (typeof appUpdates !== 'string') fail(file, 'feeds.app_updates must be a string ("" for none)')
    if (appUpdates) checkHttps(file, 'feeds.app_updates', appUpdates)
  }
  appUpdates = inherit(file, appUpdates, base, 'appUpdates', 'feeds.app_updates')
  return { labelZone, appZone, nameservers, edgeKeys, appUpdates }
}

/** The web renderer's logo and browser-tab icons ([look] mark and
 *  favicons): the same rules as scripts/brand/lint.py (MARK_MAX,
 *  FAVICON_MAX, FAVICON_FILES, SVG_REFUSED). */
export const BRAND_ICON_RULES = {
  markMax: 64 * 1024,
  faviconMax: 128 * 1024,
  /** Each favicon file: [kind, PNG size or null, required]. */
  favicons: {
    'favicon.ico': ['ico', null, true],
    'favicon-16.png': ['png', 16, true],
    'favicon-32.png': ['png', 32, true],
    'apple-touch-icon.png': ['png', 180, true],
    'icon-192.png': ['png', 192, true],
    'icon-512.png': ['png', 512, true],
    'favicon.svg': ['svg', null, false],
  },
}
const SVG_REFUSED = [
  [/<script/i, 'a <script>'],
  [/<foreignObject/i, 'a <foreignObject>'],
  [/\son[a-z]+\s*=/i, 'an event handler (on...=)'],
  [/href\s*=\s*["'](?!#)/i, 'a link out of itself (href not #...)'],
  [/url\(\s*["']?(?!#)/i, 'a url() out of itself'],
  [/<!ENTITY|<!DOCTYPE/i, 'a DOCTYPE or ENTITY'],
]

/** Why `data` (a Buffer) is not a `kind` image (png, svg, ico) of `size`,
 *  or null. */
export function imageProblem(data, kind, size = null) {
  if (kind === 'png') {
    const magic = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])
    if (data.length < 24 || !data.subarray(0, 8).equals(magic) || data.subarray(12, 16).toString('latin1') !== 'IHDR') return 'is not a PNG'
    const w = data.readUInt32BE(16)
    const h = data.readUInt32BE(20)
    if (size !== null && (w !== size || h !== size)) return `is ${w}x${h}, not ${size}x${size}`
    return null
  }
  if (kind === 'ico') {
    if (data.length < 6 || data.readUInt32BE(0) !== 0x00000100 || data.readUInt16LE(4) === 0) return 'is not an ICO file'
    return null
  }
  if (kind === 'svg') {
    let text
    try {
      text = new TextDecoder('utf-8', { fatal: true }).decode(data)
    } catch {
      return 'is not UTF-8 text'
    }
    if (!text.includes('<svg')) return 'is not an SVG (no <svg>)'
    for (const [rx, what] of SVG_REFUSED) if (rx.test(text)) return `holds ${what}`
    return null
  }
  throw new Error(`imageProblem: ${kind}`)
}

/** A path inside the brand folder: relative, parts split by /, no . or ..
 *  part. */
function checkInside(file, field, v) {
  const parts = v.split('/')
  const ok = !v.startsWith('/') && !v.includes('\\') && parts.every(Boolean) && !/[\u0000-\u001f]/.test(v)
  if (!ok || parts.includes('.') || parts.includes('..')) fail(file, `${field} "${v}" must be a path inside the brand folder: relative, parts split by /, no . or ..`)
}

/** A regular file (not a link) at `path`, or false. */
function isPlainFile(path) {
  try {
    return lstatSync(path).isFile()
  } catch {
    return false
  }
}

/** [look] mark: { path, mime, data } or null. */
function markField(file, dir, doc) {
  const v = own(file, doc, 'look', 'mark', checkInside)
  if (v === null) return null
  if (!v.endsWith('.svg') && !v.endsWith('.png')) fail(file, `look.mark "${v}" must be an .svg or a .png file`)
  const path = join(dir, v)
  if (!isPlainFile(path)) fail(file, `look.mark "${v}" is not a file in the brand folder`)
  const data = readFileSync(path)
  if (data.length > BRAND_ICON_RULES.markMax) fail(file, `look.mark "${v}" is ${data.length} bytes, more than ${BRAND_ICON_RULES.markMax}`)
  const kind = v.endsWith('.svg') ? 'svg' : 'png'
  const why = imageProblem(data, kind)
  if (why) fail(file, `look.mark "${v}" ${why}`)
  return { path: v, mime: kind === 'svg' ? 'image/svg+xml' : 'image/png', data }
}

/** [look] favicons: { path, files: { name: Buffer } } or null. */
function faviconsField(file, dir, doc) {
  const v = own(file, doc, 'look', 'favicons', checkInside)
  if (v === null) return null
  const folder = join(dir, v)
  let names
  try {
    if (!lstatSync(folder).isDirectory()) throw new Error('not a folder')
    names = readdirSync(folder).sort()
  } catch {
    fail(file, `look.favicons "${v}" is not a folder in the brand folder`)
  }
  const known = BRAND_ICON_RULES.favicons
  const extra = names.filter((n) => !(n in known))
  if (extra.length) fail(file, `look.favicons "${v}" holds ${extra.join(', ')}, which it does not know (it knows ${Object.keys(known).join(', ')})`)
  const missing = Object.entries(known).filter(([n, [, , req]]) => req && !names.includes(n)).map(([n]) => n)
  if (missing.length) fail(file, `look.favicons "${v}" has no ${missing.join(', ')}`)
  const files = {}
  for (const n of names) {
    const [kind, size] = known[n]
    const path = join(folder, n)
    if (!isPlainFile(path)) fail(file, `look.favicons ${v}/${n} is not a file`)
    const data = readFileSync(path)
    if (data.length > BRAND_ICON_RULES.faviconMax) fail(file, `look.favicons ${v}/${n} is ${data.length} bytes, more than ${BRAND_ICON_RULES.faviconMax}`)
    const why = imageProblem(data, kind, size)
    if (why) fail(file, `look.favicons ${v}/${n} ${why}`)
    files[n] = data
  }
  return { path: v, files }
}

/** [look] icons: the folder of the app's icons, from the brand folder
 *  (crates/k2-brand look.icons; scripts/brand/lint.py's rule: no . or ..
 *  part), or null: the app's own (src-tauri/icons). Only the path is read
 *  here: the files are checked where a build takes them (brandAppIcons),
 *  so a brand file that names its folder ahead of the art still reads. */
function iconsField(file, dir, doc) {
  const v = own(file, doc, 'look', 'icons', checkInside)
  return v === null ? null : { path: v, dir: join(dir, v) }
}

function checkEmail(file, field, v) {
  if (!/^[A-Za-z0-9._+-]+@[a-z0-9-]+(\.[a-z0-9-]+)*\.[a-z]+$/.test(v)) fail(file, `${field} "${v}" must be an email address: <name>@<domain>`)
}

/** Read and check one brand folder's brand.toml. `pkg` is null when the
 *  file has no [package] table; `packageValues` refuses that. A field the
 *  file leaves out is the default brand's (brand/k2), read the same way. */
export function readBrand(dir) {
  const file = join(dir, 'brand.toml')
  const defaultFile = join(ROOT, DEFAULT_BRAND, 'brand.toml')
  const base = resolve(file) === resolve(defaultFile) ? null : readBrand(join(ROOT, DEFAULT_BRAND))
  let raw
  try {
    raw = readFileSync(file, 'utf8')
  } catch (e) {
    fail(file, `can't read it (${e.code ?? e.message}); K2_BRAND_DIR names the folder that holds brand.toml`)
  }
  const doc = parseToml(file, raw)
  if (doc.top.schema !== 1) fail(file, `schema must be 1, not ${doc.top.schema}`)
  const id = text(file, doc.top, 'id', 'id')
  if (!doc.tables.names) fail(file, '[names] is missing')
  if (!doc.tables.cli) fail(file, '[cli] is missing')
  const product = text(file, doc.tables.names, 'product', 'names.product')
  const cli = text(file, doc.tables.cli, 'name', 'cli.name')
  if (!COMMAND_NAME.test(cli)) fail(file, `cli.name "${cli}" must match ${COMMAND_NAME.source}`)
  const list = doc.tables.cli.aliases ?? []
  if (!Array.isArray(list)) fail(file, 'cli.aliases must be a list of { name, mode } tables')
  const aliases = list.map((a, i) => {
    const name = text(file, a, 'name', `cli.aliases[${i}].name`)
    const mode = text(file, a, 'mode', `cli.aliases[${i}].mode`)
    if (!COMMAND_NAME.test(name)) fail(file, `cli.aliases[${i}].name "${name}" must match ${COMMAND_NAME.source}`)
    if (!MODES.has(mode)) fail(file, `cli.aliases[${i}].mode "${mode}" must be silent, notice or tombstone`)
    if (name === cli) fail(file, `cli.aliases[${i}].name "${name}" is cli.name itself`)
    return { name, mode }
  })
  // cli.no_bash: the build carries no shell CLI (cli/k2). Not taken from
  // the default brand: left out it is true, so only a brand that says
  // false ships the shell (brand/k2 and brand/k5 do), as k2-brand reads it.
  const noBash = doc.tables.cli.no_bash ?? true
  if (typeof noBash !== 'boolean') fail(file, 'cli.no_bash must be true or false')
  let pkg = null
  if (doc.tables.package) {
    const p = doc.tables.package
    const known = [...PACKAGE_KEYS, ...PACKAGE_OPTIONAL]
    const extra = Object.keys(p).find((k) => !known.includes(k))
    if (extra) fail(file, `[package] holds a key it does not know: ${extra} (it knows ${known.join(', ')})`)
    pkg = Object.fromEntries(PACKAGE_KEYS.map((k) => [k, k === 'update_feed' && p[k] === '' ? '' : text(file, p, k, `package.${k}`)]))
    pkg.url_scheme = p.url_scheme ?? ''
    if (typeof pkg.url_scheme !== 'string') fail(file, 'package.url_scheme must be a string ("" for none)')
    if (pkg.url_scheme && !/^[a-z][a-z0-9]{1,31}$/.test(pkg.url_scheme)) fail(file, `package.url_scheme "${pkg.url_scheme}" must be a URL scheme: ^[a-z][a-z0-9]{1,31}$`)
    if (!/^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$/.test(pkg.bundle_id)) fail(file, `package.bundle_id "${pkg.bundle_id}" must be a reverse-DNS id`)
    if (pkg.update_feed && !pkg.update_feed.startsWith('https://')) fail(file, `package.update_feed must be an https URL ("" for none)`)
    // A plain name (k2) or a reverse-DNS one (dev.k5.app), as the .desktop
    // file and its icon are named on Linux.
    if (!/^[a-z][a-z0-9-]*(\.[a-z0-9][a-z0-9-]*)*$/.test(pkg.desktop_id)) fail(file, `package.desktop_id "${pkg.desktop_id}" must be a plain file name`)
    if (!/^[a-z][a-z0-9-]*$/.test(pkg.gui_binary)) fail(file, `package.gui_binary "${pkg.gui_binary}" must be a plain file name`)
  }
  let update = null
  if (doc.tables.update) {
    const u = doc.tables.update
    const extra = Object.keys(u).find((k) => k !== 'keys')
    if (extra) fail(file, `[update] holds a key it does not know: ${extra} (it knows keys)`)
    if (!Array.isArray(u.keys) || u.keys.length === 0) fail(file, 'update.keys must be a list of { role, key_id, pubkey } tables, at least one')
    const keys = u.keys.map((k, i) => {
      const f = `update.keys[${i}]`
      const bad = Object.keys(k).find((x) => !UPDATE_KEY_KEYS.includes(x))
      if (bad) fail(file, `${f} holds a key it does not know: ${bad} (it knows ${UPDATE_KEY_KEYS.join(', ')})`)
      const role = text(file, k, 'role', `${f}.role`)
      const key_id = text(file, k, 'key_id', `${f}.key_id`)
      const pubkey = text(file, k, 'pubkey', `${f}.pubkey`)
      if (role !== 'primary' && role !== 'backup') fail(file, `${f}.role "${role}" must be primary or backup`)
      const id = minisignKeyId(pubkey)
      if (!id) fail(file, `${f}.pubkey is not a minisign public key line`)
      if (id !== key_id) fail(file, `${f}.key_id "${key_id}" is not the pubkey's key id (${id})`)
      return { role, key_id, pubkey }
    })
    if (keys[0].role !== 'primary') fail(file, 'update.keys must start with a primary key')
    const seen = new Set()
    for (const k of keys) {
      if (seen.has(k.key_id)) fail(file, `update.keys lists ${k.key_id} twice`)
      seen.add(k.key_id)
    }
    update = { keys }
  }
  const ours = isOurs(id, dir)
  /** A field of SETS_ITS_OWN: a brand that isn't ours sets it, and not to
   *  the default brand's value. */
  const itsOwn = (field, value, theirs) => {
    if (!base || ours) return
    if (value === null || value === undefined) fail(file, `${field} is missing: a brand that isn't ours sets its own (the default brand's would show ours)`)
    if (value === theirs) fail(file, `${field} is the default brand's own value ${JSON.stringify(value)}: a brand that isn't ours sets its own`)
  }
  const ownCompany = own(file, doc, 'names', 'company', checkName)
  itsOwn('names.company', ownCompany, base?.company)
  const company = inherit(file, ownCompany, base, 'company', 'names.company')
  const lockup = own(file, doc, 'names', 'lockup', checkName) ?? `${product} by ${company}`
  // names.login: the account people sign in with ("K2 Connect" in ours).
  const ownLogin = own(file, doc, 'names', 'login', checkName)
  itsOwn('names.login', ownLogin, base?.login)
  const login = inherit(file, ownLogin, base, 'login', 'names.login')
  const ownSite = own(file, doc, 'links', 'site', checkHttps)
  itsOwn('links.site', ownSite, base?.site)
  const site = inherit(file, ownSite, base, 'site', 'links.site')
  const ownSupport = own(file, doc, 'links', 'support_email', checkEmail)
  itsOwn('links.support_email', ownSupport, base?.supportEmail)
  const supportEmail = inherit(file, ownSupport, base, 'supportEmail', 'links.support_email')
  const ownContact = own(file, doc, 'links', 'contact_email', checkEmail)
  itsOwn('links.contact_email', ownContact, base?.contactEmail)
  const contactEmail = inherit(file, ownContact, base, 'contactEmail', 'links.contact_email')
  const ownRepo = own(file, doc, 'links', 'repo', checkHttps)
  itsOwn('links.repo', ownRepo, base?.repo)
  const repo = inherit(file, ownRepo, base, 'repo', 'links.repo')
  if (pkg) itsOwn('package.update_feed', pkg.update_feed, base?.pkg?.update_feed)
  const home = doc.tables.machine?.home ?? null
  if (home !== null && typeof home !== 'string') fail(file, 'machine.home must be a string')
  const { labelZone, appZone, nameservers, edgeKeys, appUpdates } = hostFields(file, doc, base)
  const accountDb = accountDbField(file, doc, base, ours)
  const accountDbAnonKey = anonKeyField(file, doc, base, ours)
  // The logo and the tab icons are the brand's own: never inherited (left
  // out, the renderer shows its own).
  const mark = markField(file, dir, doc)
  const favicons = faviconsField(file, dir, doc)
  const icons = iconsField(file, dir, doc)
  const { dashboard, connect, relay, serverAgentName, terms, privacy } = rendererHostFields(file, doc, base, ours)
  return { file, id, ours, product, cli, aliases, noBash, company, lockup, login, site, supportEmail, contactEmail, repo, pkg, update, home, labelZone, appZone, nameservers, edgeKeys, appUpdates, accountDb, accountDbAnonKey, mark, favicons, icons, dashboard, connect, relay, serverAgentName, terms, privacy }
}

/** What a brand that isn't ours calls the server's own agent when its file
 *  leaves agent.server_name out (crates/k2-brand brand_file_agent.rs
 *  NEUTRAL_SERVER_AGENT): never ours (Kessel). */
export const NEUTRAL_SERVER_AGENT = 'Server Assistant'

/** The renderer's other host and name fields, each the file's own or the
 *  default brand's: links.dashboard ("" none), control.connect and
 *  control.relay ([control] is all six or none: crates/k2-brand and the
 *  lint hold that), links.terms and links.privacy ("" none), and agent.server_name (a brand that
 *  isn't ours and leaves it out gets NEUTRAL_SERVER_AGENT). */
function rendererHostFields(file, doc, base, ours) {
  const links = doc.tables.links ?? {}
  let dashboard = null
  if ('dashboard' in links) {
    dashboard = links.dashboard
    if (typeof dashboard !== 'string') fail(file, 'links.dashboard must be a string ("" for none)')
    if (dashboard) checkHttps(file, 'links.dashboard', dashboard)
  }
  dashboard = inherit(file, dashboard, base, 'dashboard', 'links.dashboard')
  const connect = inherit(file, own(file, doc, 'control', 'connect', checkHttps), base, 'connect', 'control.connect')
  const relay = inherit(file, own(file, doc, 'control', 'relay', checkDomain), base, 'relay', 'control.relay')
  let serverAgentName = own(file, doc, 'agent', 'server_name', checkName)
  if (serverAgentName === null && base) serverAgentName = ours ? base.serverAgentName : NEUTRAL_SERVER_AGENT
  if (serverAgentName === null) fail(file, 'agent.server_name is missing; the default brand file spells every field')
  const optionalLink = (key) => {
    let v = null
    if (key in links) {
      v = links[key]
      if (typeof v !== 'string') fail(file, `links.${key} must be a string ("" for none)`)
      if (v) checkHttps(file, `links.${key}`, v)
    }
    return inherit(file, v, base, key, `links.${key}`)
  }
  const terms = optionalLink('terms')
  const privacy = optionalLink('privacy')
  return { dashboard, connect, relay, serverAgentName, terms, privacy }
}

/** control.account_db_anon_key: the account server's public anon key, or
 *  null. Our brands take the default brand's when they leave it out; a brand
 *  that isn't ours names its own or none, never inherited. That such a key
 *  is not ours is crates/k2-brand's and scripts/brand/lint.py's rule (a
 *  build refuses it), as for its account databases and edge keys; this
 *  reader checks the shape. */
function anonKeyField(file, doc, base, ours) {
  const control = doc.tables.control ?? {}
  if (!('account_db_anon_key' in control)) {
    if (!base) fail(file, 'control.account_db_anon_key is missing; the default brand file spells every field')
    return ours ? base.accountDbAnonKey : null
  }
  const v = control.account_db_anon_key
  if (typeof v !== 'string' || v.length > 4096 || !/^[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+$/.test(v)) {
    fail(file, 'control.account_db_anon_key must be an anon key: a JWT, three base64url parts joined by dots (leave it out for none)')
  }
  return v
}

/** An https origin: https://<domain>[:<port>], nothing after it. */
const ORIGIN = /^https:\/\/[a-z0-9-]+(\.[a-z0-9-]+)*\.[a-z]+(:[1-9][0-9]{0,4})?$/

/** control.account_db: the account database bases, the first the default
 *  account server. Our brands take the default brand's when they leave it
 *  out; a brand that isn't ours lists its own or none (none: no account
 *  server), never the default brand's. crates/k2-brand and
 *  scripts/brand/lint.py hold what a brand that isn't ours may list. */
function accountDbField(file, doc, base, ours) {
  const control = doc.tables.control ?? {}
  if (!('account_db' in control)) {
    if (!base) fail(file, 'control.account_db is missing; the default brand file spells every field')
    return ours ? base.accountDb : []
  }
  const v = control.account_db
  if (!Array.isArray(v) || !v.every((x) => typeof x === 'string' && ORIGIN.test(x)) || new Set(v).size !== v.length) {
    fail(file, 'control.account_db must be a list of https origins (https://<domain>[:<port>]), none twice; [] is none')
  }
  return v
}

/** The app's identity made from one bundle id, as crates/k2-brand's
 *  Ids::from_bundle makes it: the prefix is the bundle id without a last
 *  `.app`, else the whole id. */
export function brandIds(bundleId) {
  const prefix = bundleId.endsWith('.app') ? bundleId.slice(0, -'.app'.length) : bundleId
  return {
    app: bundleId,
    prefix,
    helpers: Object.fromEntries(HELPER_PARTS.map((p) => [p, p === 'cli' ? cliId(bundleId) : `${bundleId}.${p}`])),
    launchd: Object.fromEntries(LAUNCHD_PARTS.map((p) => [p, `${prefix}.${p}`])),
    keychain: Object.fromEntries(KEYCHAIN_PARTS.map((p) => [p, `${prefix}.${p}`])),
  }
}

/** The command's program's code identifier: `<bundle id>.cli`, except
 *  dev.k2.app.k5-cli under K2's own bundle id (crates/k2-brand cli_id,
 *  scripts/lib/release-names.sh K2RN_ID_CLI). */
export function cliId(bundleId) {
  return bundleId === 'dev.k2.app' ? 'dev.k2.app.k5-cli' : `${bundleId}.cli`
}

/** A part as a shell name: `claude-auth` is CLAUDE_AUTH. */
const shellPart = (p) => p.replace(/[-.]/g, '_').toUpperCase()

/** The brand's home folder's name: its own, else the default brand's. */
export function brandHome(brand) {
  return brand.home ?? readBrand(join(ROOT, DEFAULT_BRAND)).home
}

/** The app's Info.plist for the brand: src-tauri/Info.plist with the
 *  product's name for the default's in the usage strings (`<string>K2 `).
 *  For brand/k2 it is that file byte for byte. */
export function infoPlist(brand, source = INFO_PLIST) {
  const text = readFileSync(source, 'utf8')
  const ours = readBrand(join(ROOT, DEFAULT_BRAND)).product
  return text.split(`<string>${ours} `).join(`<string>${brand.product} `)
}

/** minisign's key id of a public key line ("Ed", 8 id bytes, 32 key bytes):
 *  the id bytes as a little-endian u64, 16 upper hex. Null when the line is
 *  not one. */
export function minisignKeyId(line) {
  if (!/^[A-Za-z0-9+/]+={0,2}$/.test(line)) return null
  const raw = Buffer.from(line, 'base64')
  if (raw.length !== 42 || raw[0] !== 0x45 || raw[1] !== 0x64) return null
  return raw.readBigUInt64LE(2).toString(16).toUpperCase().padStart(16, '0')
}

/** Tauri's wrapped form of a key line (plugins.updater.pubkey). */
export function tauriPubkey(line) {
  return Buffer.from(`untrusted comment: minisign public key: ${minisignKeyId(line)}\n${line}\n`).toString('base64')
}

/** K2's own update keys, as the ceremony wrote them in k2-release-keys
 *  (UPDATER_KEYS, in order, with roles), and the retired key U1. */
export function ownUpdateKeys(file = RELEASE_KEYS_RS) {
  const src = readFileSync(file, 'utf8')
  const a = src.indexOf('// BEGIN UPDATER_KEYS')
  const b = src.indexOf('// END UPDATER_KEYS')
  if (a < 0 || b < a) throw new Error(`${relative(ROOT, file)}: no UPDATER_KEYS block`)
  const keys = [...src.slice(a, b).matchAll(/role: "([a-z]+)",\s*key_id: "([0-9A-F]{16})",\s*public_key_b64: "([^"]+)"/g)].map((m) => ({
    role: m[1],
    key_id: m[2],
    pubkey: m[3],
  }))
  const legacy = src.match(/^pub const LEGACY_UPDATER_KEY_B64: &str = "([^"]+)";$/m)
  const legacyId = src.match(/^pub const LEGACY_UPDATER_KEY_ID: &str = "([0-9A-F]{16})";$/m)
  if (!legacy || !legacyId) throw new Error(`${relative(ROOT, file)}: no LEGACY_UPDATER_KEY_B64 / _ID`)
  return { keys, retired: { key_id: legacyId[1], pubkey: legacy[1] } }
}

/** What is wrong with a brand's update keys, as lines (empty: nothing).
 *  Our brands (brand.ours: isOurs) must carry exactly K2's own keys; any
 *  other brand must carry none of them, nor the retired one, by key id or
 *  by key. */
export function updateKeyProblems(brand, own = ownUpdateKeys()) {
  if (!brand.update) return [`${shown(brand.file)}: [update] is missing; a build needs its own update keys`]
  const mine = brand.update.keys
  if (brand.ours) {
    const want = own.keys.map((k) => `${k.role} ${k.key_id} ${k.pubkey}`).join('\n')
    const have = mine.map((k) => `${k.role} ${k.key_id} ${k.pubkey}`).join('\n')
    return want === have ? [] : [`${shown(brand.file)}: brand ${brand.id} must carry exactly the ceremony's update keys (crates/k2-release-keys UPDATER_KEYS), in order`]
  }
  const ours = [...own.keys, own.retired]
  const out = []
  for (const k of mine) {
    for (const o of ours) {
      if (k.key_id === o.key_id || k.pubkey === o.pubkey) {
        out.push(`${shown(brand.file)}: brand ${brand.id} carries the ceremony's update key ${o.key_id}; only ${OWN_KEY_BRANDS.slice(0, -1).join(', ')} and ${OWN_KEY_BRANDS.at(-1)} may ship it`)
      }
    }
  }
  return out
}

/** The brand's update keys, refused when updateKeyProblems finds any. */
export function updateKeys(brand) {
  const problems = updateKeyProblems(brand)
  if (problems.length) throw new Error(problems.join('\n'))
  return brand.update.keys
}

/** The packaging values; a brand file with no [package] is refused. */
export function packageValues(brand) {
  if (!brand.pkg) fail(brand.file, `[package] is missing; a packaging build needs ${PACKAGE_KEYS.join(', ')}`)
  return brand.pkg
}

const q = (s) => `'${s.replace(/\\/g, '\\\\').replace(/'/g, "\\'")}'`

/** The renderer's generated module, as text. */
export function rendererModule(brand) {
  const from = relative(ROOT, brand.file)
  return [
    `// Generated by scripts/brand-values.mjs from ${from}. Do not edit:`,
    '// change the brand file and run `node scripts/brand-values.mjs renderer`.',
    '// lib/brand.ts re-exports these; import them from there.',
    '',
    '// Typed as string, not as the literal, so code type-checks the same for',
    '// every brand.',
    '',
    '/** The brand this build was made for. */',
    `export const BRAND_ID: string = ${q(brand.id)}`,
    '',
    '/** The product\'s name, as people read it: prose and screens. */',
    `export const PRODUCT_NAME: string = ${q(brand.product)}`,
    '',
    '/** The command people and agents type: anything typed or copied. */',
    `export const CLI_NAME: string = ${q(brand.cli)}`,
    '',
    '/** Other names the command answers to. */',
    `export const CLI_ALIASES: readonly string[] = [${brand.aliases.map((a) => q(a.name)).join(', ')}]`,
    '',
    '/** The company that makes it. */',
    `export const COMPANY_NAME: string = ${q(brand.company)}`,
    '',
    '/** The product with its maker. */',
    `export const PRODUCT_LOCKUP: string = ${q(brand.lockup)}`,
    '',
    '/** The account people sign in with (names.login): "K2 Connect" in ours,',
    ' *  the brand\'s own name otherwise. Never built from the product\'s name. */',
    `export const LOGIN_NAME: string = ${q(brand.login)}`,
    '',
    '/** The public website. */',
    `export const PUBLIC_SITE: string = ${q(brand.site)}`,
    '',
    '/** Where people write for help. */',
    `export const SUPPORT_EMAIL: string = ${q(brand.supportEmail)}`,
    '',
    '/** Where people write when their server can\'t send feedback. */',
    `export const CONTACT_EMAIL: string = ${q(brand.contactEmail)}`,
    '',
    '/** The account database bases: the first is the default account server.',
    ' *  Empty: this build has none. */',
    `export const ACCOUNT_DB: readonly string[] = [${brand.accountDb.map(q).join(', ')}]`,
    '',
    '/** Their public anon key, sent as apikey. null: no apikey is sent. */',
    `export const ACCOUNT_DB_ANON_KEY: string | null = ${brand.accountDbAnonKey === null ? 'null' : q(brand.accountDbAnonKey)}`,
    '',
    '/** The brand\'s logo ([look] mark) as a data URL. null: the app\'s own. */',
    `export const BRAND_MARK: string | null = ${brand.mark === null ? 'null' : q(`data:${brand.mark.mime};base64,${brand.mark.data.toString('base64')}`)}`,
    '',
    '/** The server\'s own agent\'s default name (agent.server_name): the lead',
    ' *  agent a server sets up first. */',
    `export const SERVER_AGENT_NAME: string = ${q(brand.serverAgentName)}`,
    '',
    '/** The public source repo\'s page (links.repo). */',
    `export const REPO_URL: string = ${q(brand.repo)}`,
    '',
    '/** The terminal engine\'s name in its own messages: Kessel (our crate',
    ' *  family\'s name) in our brands, plain Terminal otherwise. */',
    `export const TERMINAL_ENGINE_NAME: string = ${q(brand.ours ? 'Kessel' : 'Terminal')}`,
    '',
    '/** The brand\'s terms of service page (links.terms). "": none. */',
    `export const TERMS_URL: string = ${q(brand.terms)}`,
    '',
    '/** The brand\'s privacy policy page (links.privacy). "": none. */',
    `export const PRIVACY_URL: string = ${q(brand.privacy)}`,
    '',
  ].join('\n')
}

/** The zones that are ours in every brand, as crates/k2-client/src/hosts.rs
 *  OUR_ZONES spells them (src/renderer/lib/hosts.test.ts checks the two
 *  match). */
export const OUR_ZONES = ['k2.dev', 'k5.dev']

/** {@link OUR_ZONES} as a brand's renderer lists them: all of them in ours;
 *  without the first (k2.dev) in a brand that isn't ours, which names
 *  nothing under k2.dev. */
export function ourZonesFor(brand) {
  return brand.ours ? OUR_ZONES : OUR_ZONES.slice(1)
}

/** The renderer's generated host module, as text: the box zone and the
 *  sign-in edge's zone, which lib/hosts.ts builds its names from (a module
 *  of its own, so the brand module's text stays as it was). */
export function hostsModule(brand) {
  const from = relative(ROOT, brand.file)
  return [
    `// Generated by scripts/brand-values.mjs from ${from}. Do not edit:`,
    '// change the brand file and run `node scripts/brand-values.mjs renderer`.',
    '// lib/hosts.ts re-exports these; import them from there.',
    '',
    '/** The zone boxes are named under (zones.label): `<label>.<zone>`. */',
    `export const BOX_ZONE: string = ${q(brand.labelZone)}`,
    '',
    '/** The sign-in edge\'s zone (zones.app): `<label>.<app zone>`, where a',
    ' *  password is typed. */',
    `export const APP_ZONE: string = ${q(brand.appZone)}`,
    '',
    '/** Whether the brand is ours (k2, k5): only ours sign in through the',
    ' *  sign-in edge (lib/login-url.ts). */',
    `export const BRAND_IS_OURS: boolean = ${brand.ours ? 'true' : 'false'}`,
    '',
    '/** Where a person manages their plan (links.dashboard). "": none. */',
    `export const DASHBOARD_URL: string = ${q(brand.dashboard)}`,
    '',
    '/** The default relay a tunnel dials (control.relay). */',
    `export const RELAY_HOST: string = ${q(brand.relay)}`,
    '',
    '/** The Connect control plane (control.connect). */',
    `export const CONNECT_BASE: string = ${q(brand.connect)}`,
    '',
    '/** Our zones (crates/k2-client hosts.rs OUR_ZONES): servers on our',
    ' *  service are named under them. A brand that isn\'t ours names nothing',
    ' *  under the first (k2.dev), so its list leaves it out. */',
    `export const OUR_ZONES: readonly string[] = [${ourZonesFor(brand).map(q).join(', ')}]`,
    '',
  ].join('\n')
}

/** Write a generated module when it differs. Returns true when it wrote. */
function writeIfChanged(want, out) {
  let have = null
  try {
    have = readFileSync(out, 'utf8')
  } catch {
    have = null
  }
  if (have === want) return false
  writeFileSync(out, want)
  return true
}

/** Write the host module when it differs. Returns true when it wrote. */
export function writeHostsModule(brand, out = HOSTS_OUT) {
  return writeIfChanged(hostsModule(brand), out)
}

/** The one line that says what the app is and who makes it: the bundle's
 *  short description, the Linux package's and the .desktop file's. */
export function shortDescription(brand) {
  return `AI workspace orchestration by ${brand.company}`
}

/** The bundle's long description: the deb's Description body and the rpm's
 *  %description. brand/k2's is tauri.conf.json's text exactly; another
 *  brand's names its own product, and the remote access without K2
 *  Connect's name (K2's service). */
export function longDescription(brand) {
  const remote = brand.id === 'k2' ? 'K2 Connect remote access' : 'remote access'
  return (
    `${brand.product} is an AI workspace orchestration tool: run and supervise coding agents across workspaces, ` +
    `terminals, and machines from one cockpit. Ships with the ${brand.product} daemon front-ends connect to, ` +
    `terminal multiplexing, and ${remote}.`
  )
}

/** The shell CLI's files in the app's resources: the script and its alias
 *  shim. A build with cli.no_bash ships neither. */
export const SHELL_CLI_RESOURCES = ['../cli/k2', '../cli/k2so']
export const TAURI_CONF = join(ROOT, 'src-tauri/tauri.conf.json')

/** The app's resources without the shell CLI's files, from `conf` (the
 *  base tauri.conf.json). Each must be there: a rename stops the build
 *  rather than ship a script by accident. */
export function resourcesWithoutShell(conf) {
  const list = conf?.bundle?.resources
  if (!Array.isArray(list)) throw new Error(`${shown(TAURI_CONF)}: bundle.resources is not a list`)
  for (const r of SHELL_CLI_RESOURCES) {
    if (!list.includes(r)) throw new Error(`${shown(TAURI_CONF)}: bundle.resources has no ${r}; update SHELL_CLI_RESOURCES`)
  }
  return list.filter((r) => !SHELL_CLI_RESOURCES.includes(r))
}

/** The brand that serves the handover from K2 to K5, whose shell CLI is
 *  `cli/k2` byte for byte: k2_brand::bridge::SERVE_BRAND, which a test
 *  holds this to. */
export const BRIDGE_SERVE_BRAND = 'k2'

/** Where a brand other than k2 writes its own copy of the shell CLI for
 *  the bundle (from the repo root), and the command that writes it:
 *  `scripts/build-cli.sh --brand <id>`, the k5-bridge section swapped for
 *  its stand-in, so the bundle never carries K2's home guard or the
 *  shell's install and update from K2's feeds. */
export function brandShellFile(brand) {
  if (!/^[a-z][a-z0-9-]*$/.test(brand.id)) throw new Error(`brand id "${brand.id}" can't name a file`)
  return `target/brand-shell/${brand.id}/k2`
}
export function brandShellCommand(brand) {
  return `bash scripts/build-cli.sh --brand ${brand.id} --out ${brandShellFile(brand)}`
}

/** Where tauri puts a resource the list form names (tauri-utils'
 *  resource_relpath): `..` becomes `_up_`, `.` drops out. */
export function bundlePath(entry) {
  if (entry.startsWith('/')) throw new Error(`${shown(TAURI_CONF)}: resource ${entry} is an absolute path`)
  return entry.split('/').filter((p) => p !== '' && p !== '.').map((p) => (p === '..' ? '_up_' : p)).join('/')
}

/** The app's resources for a brand that ships the shell CLI but isn't
 *  k2: the same files at the same places in the bundle, except that
 *  `_up_/cli/k2` comes from the brand's own copy ([brandShellFile]). A
 *  list names the source and the place together, so this is tauri's map
 *  form (source to place): a file maps to its list-form place, and a glob
 *  (wildcards in its last part only, tauri's `*` test) maps to its folder,
 *  where tauri puts each match under its own name, as the list form does.
 *  Any other glob stops the build. */
export function resourcesWithBrandShell(conf, brand) {
  const list = conf?.bundle?.resources
  if (!Array.isArray(list)) throw new Error(`${shown(TAURI_CONF)}: bundle.resources is not a list`)
  const script = SHELL_CLI_RESOURCES[0]
  if (!list.includes(script)) throw new Error(`${shown(TAURI_CONF)}: bundle.resources has no ${script}; update SHELL_CLI_RESOURCES`)
  const map = {}
  for (const r of list) {
    if (r === script) {
      map[`../${brandShellFile(brand)}`] = bundlePath(r)
    } else if (r.includes('*')) {
      const parts = r.split('/')
      const last = parts.pop()
      if (parts.some((p) => p.includes('*')) || last.includes('**') || parts.length === 0) {
        throw new Error(`${shown(TAURI_CONF)}: resource ${r}: only a glob in a folder's last part can move to the map form`)
      }
      map[r] = bundlePath(parts.join('/'))
    } else {
      map[r] = bundlePath(r)
    }
  }
  return map
}

/** `conf`'s app.windows with each title `<product> | <rest>` for this
 *  brand's product, or null when every title already is (brand/k2). Each
 *  title must have that form: another stops the build rather than ship a
 *  window named for K2. */
export function windowsWithTitles(conf, product) {
  const list = conf?.app?.windows
  if (!Array.isArray(list)) throw new Error(`${shown(TAURI_CONF)}: app.windows is not a list`)
  let changed = false
  const out = list.map((w) => {
    const at = typeof w.title === 'string' ? w.title.indexOf(' | ') : -1
    if (at < 1) throw new Error(`${shown(TAURI_CONF)}: window ${w.label} has no "<product> | <name>" title`)
    const title = `${product}${w.title.slice(at)}`
    if (title === w.title) return w
    changed = true
    return { ...w, title }
  })
  return changed ? out : null
}

export const SRC_TAURI = join(ROOT, 'src-tauri')

/** The app icon files a brand's icons folder holds: the names
 *  tauri.conf.json's bundle.icon lists (each `icons/<name>`), and icon.ico
 *  when that list has no .ico: the Windows program's icon and window icon,
 *  which tauri-build takes from the first .ico in bundle.icon, else
 *  icons/icon.ico (K2's). A rename in the base stops the build. */
export function appIconNames(conf) {
  const list = conf?.bundle?.icon
  if (!Array.isArray(list) || list.length === 0) throw new Error(`${shown(TAURI_CONF)}: bundle.icon is not a list of files`)
  const names = list.map((e) => {
    const m = typeof e === 'string' ? /^icons\/([A-Za-z0-9@._-]+)$/.exec(e) : null
    if (!m) throw new Error(`${shown(TAURI_CONF)}: bundle.icon entry ${JSON.stringify(e)} is not a file in icons/`)
    return m[1]
  })
  if (!names.some((n) => n.endsWith('.ico'))) names.push('icon.ico')
  return names
}

/** Why one app icon file is not what its name says, or null: a PNG of the
 *  name's size (32x32.png is 32 px, 128x128@2x.png 256 px; icon.png any
 *  square), an .icns or an .ico. */
export function appIconProblem(data, name) {
  if (name.endsWith('.png')) {
    const m = /^(\d+)x(\d+)(@2x)?\.png$/.exec(name)
    if (m && m[1] !== m[2]) return `is named for a ${m[1]}x${m[2]} icon, not a square`
    const size = m ? Number(m[1]) * (m[3] ? 2 : 1) : null
    const why = imageProblem(data, 'png', size)
    if (why) return why
    if (data.readUInt32BE(16) !== data.readUInt32BE(20)) return `is ${data.readUInt32BE(16)}x${data.readUInt32BE(20)}, not a square`
    return null
  }
  if (name.endsWith('.icns')) {
    if (data.length < 8 || data.subarray(0, 4).toString('latin1') !== 'icns' || data.readUInt32BE(4) !== data.length) return 'is not an .icns file'
    return null
  }
  if (name.endsWith('.ico')) return imageProblem(data, 'ico')
  return 'is not a .png, .icns or .ico file'
}

/** A brand's app icons ([look] icons): the files appIconNames lists, from
 *  its icons folder, each checked, as paths from src-tauri (where
 *  tauri.conf.json's own bundle.icon paths start), or null for a brand
 *  without the field (the app's own, src-tauri/icons). A folder or a file
 *  that isn't there stops the build: never K2's icon under another name. */
export function brandAppIcons(brand, conf = null) {
  if (!brand.icons) return null
  const { path: v, dir } = brand.icons
  let isDir = false
  try {
    isDir = lstatSync(dir).isDirectory()
  } catch {
    isDir = false
  }
  if (!isDir) fail(brand.file, `look.icons "${v}" is not a folder in the brand folder; the app's icons (tauri's bundle.icon) come from it`)
  const base = conf ?? JSON.parse(readFileSync(TAURI_CONF, 'utf8'))
  return appIconNames(base).map((n) => {
    const file = join(dir, n)
    if (!isPlainFile(file)) fail(brand.file, `look.icons ${v}/${n} is not a file; the app's icons are the files tauri.conf.json's bundle.icon names, and icon.ico (Windows)`)
    const why = appIconProblem(readFileSync(file), n)
    if (why) fail(brand.file, `look.icons ${v}/${n} ${why}`)
    return relative(SRC_TAURI, file).split('\\').join('/')
  })
}

/** The .icns the Mac helper apps carry (K2 Daemon.app, K2 Screen.app): the
 *  brand's own ([look] icons, brandAppIcons), else src-tauri/icons/icon.icns.
 *  An absolute path. */
export function helperIcns(brand, conf = null) {
  const icons = brandAppIcons(brand, conf)
  if (!icons) return join(SRC_TAURI, 'icons/icon.icns')
  const icns = icons.find((p) => p.endsWith('.icns'))
  if (!icns) throw new Error(`${shown(TAURI_CONF)}: bundle.icon names no .icns, so the helpers have no icon`)
  return resolve(SRC_TAURI, icns)
}

/** The disk image window's size (tauri.conf.json bundle.macOS.dmg,
 *  release.sh's --window-size): its background is this many pixels. */
export const DMG_BACKGROUND_SIZE = [660, 400]

/** The disk image's background: a brand with [look] icons has its own,
 *  <icons>/dmg-background.png (a PNG of DMG_BACKGROUND_SIZE), else the
 *  app's own src-tauri/icons/dmg-background.png (K2's, which says "Drag K2
 *  onto the Applications folder"). An absolute path. */
export function dmgBackground(brand) {
  if (!brand.icons) return join(SRC_TAURI, 'icons/dmg-background.png')
  const { path: v, dir } = brand.icons
  const file = join(dir, 'dmg-background.png')
  if (!isPlainFile(file)) fail(brand.file, `look.icons ${v}/dmg-background.png is not a file; the disk image's background comes from it (scripts/brand/dmg-background.py makes it)`)
  const data = readFileSync(file)
  const why = imageProblem(data, 'png', null)
  if (why) fail(brand.file, `look.icons ${v}/dmg-background.png ${why}`)
  const [w, h] = [data.readUInt32BE(16), data.readUInt32BE(20)]
  if (w !== DMG_BACKGROUND_SIZE[0] || h !== DMG_BACKGROUND_SIZE[1]) {
    fail(brand.file, `look.icons ${v}/dmg-background.png is ${w}x${h}, not ${DMG_BACKGROUND_SIZE.join('x')} (the disk image window)`)
  }
  return file
}

/** The Tauri config overlay (a JSON merge patch onto tauri.conf.json). A
 *  merge patch replaces a list whole, so a no-bash brand's overlay restates
 *  the base's resources less the shell CLI's files, beside the bundle's
 *  other keys; a brand with a shell other than k2 restates them in the
 *  map form with its own copy of the script, and its build commands
 *  write that copy first. */
export function tauriOverlay(brand, conf = null) {
  const keys = updateKeys(brand)
  const p = packageValues(brand)
  const plugins = { updater: { endpoints: p.update_feed ? [p.update_feed] : [], pubkey: tauriPubkey(keys[0].pubkey) } }
  // The deep-link plugin registers the scheme (CFBundleURLTypes on macOS,
  // the .desktop MimeType on Linux, the registry on Windows). brand/k2
  // registers none, as tauri.conf.json does today.
  if (p.url_scheme) plugins['deep-link'] = { desktop: { schemes: [p.url_scheme] } }
  const overlay = {
    productName: brand.product,
    identifier: p.bundle_id,
    bundle: { shortDescription: shortDescription(brand), longDescription: longDescription(brand), homepage: brand.site },
    plugins,
  }
  const base = conf ?? JSON.parse(readFileSync(TAURI_CONF, 'utf8'))
  // The brand's app icons (a merge patch replaces the list whole). A brand
  // without [look] icons, brand/k2 among them, has no bundle.icon key.
  const icon = brandAppIcons(brand, base)
  if (icon) {
    overlay.bundle.icon = icon
    // ...and its disk image background (dmgBackground), for tauri build's
    // own DMG too: it set none, so that DMG showed K2's ("Drag K2 onto the
    // Applications folder"). release.sh Step 6 makes the shipped DMG with
    // the same file (k2_dmg_background) through the bundle_dmg.sh tauri's
    // dmg target leaves behind, so the target stays. A merge patch: the
    // window size and positions stay tauri.conf.json's.
    overlay.bundle.macOS = { dmg: { background: relative(SRC_TAURI, dmgBackground(brand)).split('\\').join('/') } }
  }
  if (brand.noBash) {
    overlay.bundle.resources = resourcesWithoutShell(base)
  } else if (brand.id !== BRIDGE_SERVE_BRAND) {
    // The brand's own copy of the shell CLI at the script's place, written
    // first by each build (and dev run), so it is never older than cli/k2.
    overlay.bundle.resources = resourcesWithBrandShell(base, brand)
    const build = base?.build ?? {}
    overlay.build = {}
    for (const key of ['beforeBuildCommand', 'beforeDevCommand']) {
      if (typeof build[key] !== 'string' || build[key] === '') throw new Error(`${shown(TAURI_CONF)}: build.${key} is not a command`)
      overlay.build[key] = `${brandShellCommand(brand)} && ${build[key]}`
    }
  }
  // The windows' titles (`<product> | local`). A merge patch replaces the
  // list whole, so a brand whose title differs restates it; brand/k2's is
  // the file's, and its overlay has no windows key.
  const windows = windowsWithTitles(base, brand.product)
  if (windows) overlay.app = { windows }
  return overlay
}

const sh = (s) => `'${s.replace(/'/g, `'\\''`)}'`

/** The values as shell assignments. */
export function shellValues(brand) {
  const keys = updateKeys(brand)
  const p = packageValues(brand)
  return [
    `BRAND_ID=${sh(brand.id)}`,
    `BRAND_PRODUCT=${sh(brand.product)}`,
    `BRAND_CLI=${sh(brand.cli)}`,
    `BRAND_CLI_ALIASES=${sh(brand.aliases.map((a) => a.name).join(' '))}`,
    `BRAND_COMPANY=${sh(brand.company)}`,
    `BRAND_LOCKUP=${sh(brand.lockup)}`,
    `BRAND_SITE=${sh(brand.site)}`,
    `BRAND_SUPPORT_EMAIL=${sh(brand.supportEmail)}`,
    `BRAND_BUNDLE_ID=${sh(p.bundle_id)}`,
    `BRAND_UPDATE_FEED=${sh(p.update_feed)}`,
    `BRAND_DESKTOP_ID=${sh(p.desktop_id)}`,
    `BRAND_GUI_BINARY=${sh(p.gui_binary)}`,
    `BRAND_UPDATE_PUBKEYS=${sh(keys.map((k) => k.pubkey).join(' '))}`,
    `BRAND_NO_BASH=${sh(brand.noBash ? '1' : '0')}`,
    ...identityShell(brand),
    '',
  ].join('\n')
}

/** The identity lines of `shell`: what the macOS helper scripts sign the
 *  helpers as, the launchd labels, the keychain services, the scheme and
 *  the home. */
function identityShell(brand) {
  const ids = brandIds(packageValues(brand).bundle_id)
  return [
    `BRAND_ID_PREFIX=${sh(ids.prefix)}`,
    ...HELPER_PARTS.map((p) => `BRAND_HELPER_ID_${shellPart(p)}=${sh(ids.helpers[p])}`),
    ...LAUNCHD_PARTS.map((p) => `BRAND_LAUNCHD_${shellPart(p)}=${sh(ids.launchd[p])}`),
    ...KEYCHAIN_PARTS.map((p) => `BRAND_KEYCHAIN_${shellPart(p)}=${sh(ids.keychain[p])}`),
    `BRAND_URL_SCHEME=${sh(packageValues(brand).url_scheme)}`,
    `BRAND_HOME=${sh(brandHome(brand))}`,
  ]
}

/** Write the renderer module when it differs. Returns true when it wrote. */
export function writeRendererModule(brand, out = RENDERER_OUT) {
  return writeIfChanged(rendererModule(brand), out)
}

/** The Vite hook: before a build or a dev server starts, write the
 *  renderer module for this build's brand (K2_BRAND_DIR, else brand/k2).
 *  vite.config.ts and vite.config.web.ts use it. */
// The product's name the web pages spell (the default brand's).
export const SOURCE_PRODUCT = 'K2'

// The web loader's files (the page the relay's sign-in edge serves first;
// scripts/publish-web-bundles.sh inlines the script into the page).
export const WEB_LOADER_FILES = ['index.html', 'loader.js']

/**
 * A web page's or a script's text with our product's name as the brand's:
 * in the page's <title> and in every single-quoted script string (the tab
 * titles, `<sub> | K2`, and the loader's messages). Names a program reads
 * stay (`K2Loader`, `K2_...`, `.k2`, `/K2/`). For brand/k2 the text itself.
 */
export function brandWebText(text, brand) {
  if (brand.product === SOURCE_PRODUCT) return text
  const word = /(?<![A-Za-z0-9_.$/@-])K2(?![A-Za-z0-9_])/g
  const inHtml = brand.product.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
  const inJs = brand.product.replace(/\\/g, '\\\\').replace(/'/g, "\\'").replace(/</g, '\\x3c')
  // The strings first: a name put into the title may hold a quote.
  return text
    .replace(/'(?:[^'\\\n]|\\.)*'/g, (s) => s.replace(word, () => inJs))
    .replace(/<title>([^<]*)<\/title>/g, (_, t) => `<title>${t.replace(word, () => inHtml)}</title>`)
}

/** Where a build puts the brand's tab icons, under the bundle's base. */
export const BRAND_ICONS_DIR = 'brand-icons'

/** The <link> lines for a brand's tab icons ([look] favicons), each file at
 *  `prefix` + its name; [] when the brand has none. */
export function faviconLinks(brand, prefix) {
  if (!brand.favicons) return []
  const has = (n) => n in brand.favicons.files
  return [
    `<link rel="icon" href="${prefix}favicon.ico" sizes="any" />`,
    ...(has('favicon.svg') ? [`<link rel="icon" type="image/svg+xml" href="${prefix}favicon.svg" />`] : []),
    `<link rel="icon" type="image/png" href="${prefix}favicon-32.png" sizes="32x32" />`,
    `<link rel="icon" type="image/png" href="${prefix}favicon-16.png" sizes="16x16" />`,
    `<link rel="apple-touch-icon" href="${prefix}apple-touch-icon.png" sizes="180x180" />`,
  ]
}

/** A page's text with its tab icon links (the run of <link rel="icon">
 *  lines, and the comment line just above them, if any) as the brand's:
 *  faviconLinks at `prefix`. A brand with no favicons: the text itself. A
 *  page without exactly one such run is refused (a brand's icons are never
 *  dropped quietly). */
export function brandFavicons(text, brand, prefix) {
  if (!brand.favicons) return text
  const run = /^([ \t]*)(?:<!--[^\n]*-->\n[ \t]*)?<link rel="icon"[^\n]*\n(?:[ \t]*<link rel="icon"[^\n]*\n)*/gm
  const found = text.match(run) ?? []
  if (found.length !== 1) throw new Error(`brand-values: the page has ${found.length} runs of <link rel="icon"> lines, not one; the brand's tab icons have nowhere to go`)
  return text.replace(run, (_, indent) => faviconLinks(brand, prefix).map((l) => `${indent}${l}\n`).join(''))
}

export function viteBrandValues() {
  let base = '/'
  let building = false
  return {
    name: 'k2-brand-values',
    configResolved(config) {
      base = config.base || '/'
      building = config.command === 'build'
    },
    buildStart() {
      const brand = readBrand(brandDir(''))
      if (writeRendererModule(brand)) {
        console.log(`brand-values: wrote ${relative(ROOT, RENDERER_OUT)} for ${brand.id}`)
      }
      if (writeHostsModule(brand)) {
        console.log(`brand-values: wrote ${relative(ROOT, HOSTS_OUT)} for ${brand.id}`)
      }
    },
    // The bundle's index.html: its title and its pre-boot tab title, and a
    // brand's tab icons, from the bundle itself (a dev server keeps the
    // page's own links: it serves no brand icons).
    transformIndexHtml(html) {
      const brand = readBrand(brandDir(''))
      const text = brandWebText(html, brand)
      if (!building) return text
      const prefix = `${base.endsWith('/') ? base : `${base}/`}${BRAND_ICONS_DIR}/`
      return brandFavicons(text, brand, prefix)
    },
    // A brand's tab icons, into the bundle under BRAND_ICONS_DIR.
    generateBundle() {
      const brand = readBrand(brandDir(''))
      if (!brand.favicons) return
      for (const [name, source] of Object.entries(brand.favicons.files)) {
        this.emitFile({ type: 'asset', fileName: `${BRAND_ICONS_DIR}/${name}`, source })
      }
    },
  }
}

/** The Help explorer's CLI catalog our brands use (committed). */
export const CATALOG_SOURCE = join(ROOT, 'src/shared/cli-catalog.generated.json')

/** The catalog file this build's Help explorer reads: K2_CLI_CATALOG when
 *  set (a brand's own, from scripts/gen-cli-explorer-catalog.mjs --cli),
 *  else null (the committed one) in our brands. A brand that isn't ours
 *  with none is refused: its explorer shows its own CLI's pages, never
 *  ours. */
export function catalogFor(brand, env = process.env) {
  const own = env.K2_CLI_CATALOG
  if (own) {
    const file = isAbsolute(own) ? own : join(ROOT, own)
    if (!existsSync(file)) throw new Error(`brand-values: K2_CLI_CATALOG ${own} is not a file`)
    return file
  }
  if (brand.ours) return null
  throw new Error(
    `brand-values: brand ${brand.id} isn't ours, so its Help explorer needs its own CLI catalog. Build its k5 and k2-node ` +
      `(K2_BRAND_DIR=${shown(dirname(brand.file))} cargo build -p k5-cli -p k2-node), run ` +
      '`node scripts/gen-cli-explorer-catalog.mjs --cli <k5-cli> --node <k2-node> --out FILE` and build with K2_CLI_CATALOG=FILE ' +
      '(scripts/brand/partner-web-build.sh does all of it)',
  )
}

/** The widget kit's library manifest (src/shared/zen-lib.json). */
export const ZEN_LIB_SOURCE = join(ROOT, 'src/shared/zen-lib.json')

/** The manifest's fields a person reads in the widget kit's library list. */
export const ZEN_LIB_PROSE_FIELDS = ['title', 'notes']

/** The widget kit manifest's text for a brand: in each library's title and
 *  notes, our product's name as a word (K2, K2's) is the brand's product;
 *  names a program reads (K2Diff, K2Help, k2.asset) stay, and so does every
 *  other field (ids, globals, licences, files). For brand/k2 the text
 *  itself. */
export function brandZenLibJson(text, brand) {
  if (brand.product === SOURCE_PRODUCT) return text
  const doc = JSON.parse(text)
  const word = /(?<![A-Za-z0-9_.$/@-])K2(?![A-Za-z0-9_])/g
  for (const lib of doc.libs ?? []) {
    for (const f of ZEN_LIB_PROSE_FIELDS) {
      if (typeof lib[f] === 'string') lib[f] = lib[f].replace(word, () => brand.product)
    }
  }
  return `${JSON.stringify(doc, null, 2)}\n`
}

/** The live views' sample files (JSON under this folder). */
export const LIVE_VIEW_SAMPLES = join(ROOT, 'src/renderer/lib/live-view')

/** The sample keys a program reads though they start with _ (the goldens
 *  read each frame's _view). */
export const LIVE_SAMPLE_KEPT_NOTES = ['_view']

/** A live-view sample's text for a brand that isn't ours: its spec notes
 *  (every key starting with _, less LIVE_SAMPLE_KEPT_NOTES) are left out,
 *  a note naming one of our teams in brackets ("(K2 Design ask 1)") is
 *  taken out of the text it sits in, and our product's name as a word in
 *  what is left is the brand's (the save panel's lines). For brand/k2 the
 *  text itself. */
export function brandLiveSampleJson(text, brand) {
  if (brand.product === SOURCE_PRODUCT) return text
  const word = /(?<![A-Za-z0-9_.$/@-])K2(?![A-Za-z0-9_])/g
  const teamNote = /\s*\([^()]*(?<![A-Za-z0-9_])K2 (?:Design|Cores|Render)(?![A-Za-z0-9_])[^()]*\)/g
  const fix = (v) => {
    if (typeof v === 'string') return v.replace(teamNote, '').replace(word, () => brand.product)
    if (Array.isArray(v)) return v.map(fix)
    if (v && typeof v === 'object') {
      return Object.fromEntries(
        Object.entries(v)
          .filter(([k]) => !k.startsWith('_') || LIVE_SAMPLE_KEPT_NOTES.includes(k))
          .map(([k, x]) => [k, fix(x)]),
      )
    }
    return v
  }
  return `${JSON.stringify(fix(JSON.parse(text)), null, 1)}\n`
}

/** The widget capabilities' words (contract-gen's output, read by the
 *  widget permission sheets). */
export const CAPS_SOURCE = join(ROOT, 'src/renderer/lib/k2-caps.generated.ts')

/** The Styles' names and descriptions (scripts/build-styles.mjs's output,
 *  shown under Settings → Theme). */
export const STYLES_SOURCE = join(ROOT, 'src/renderer/styles.generated.ts')

/** A module's text with our product's name as a word in its string
 *  literals ('...' and "...", comment lines left alone) as the brand's,
 *  as brandWebText does for a page's scripts; names a program reads
 *  (K2CapInfo, K2_CAPS) are not in a string and stay. For brand/k2 the
 *  text itself. */
export function brandModuleStrings(text, brand) {
  if (brand.product === SOURCE_PRODUCT) return text
  const word = /(?<![A-Za-z0-9_.$/@-])K2(?![A-Za-z0-9_])/g
  const literal = /'(?:[^'\\\n]|\\.)*'|"(?:[^"\\\n]|\\.)*"/g
  const escaped = (q) => brand.product.replace(/\\/g, '\\\\').split(q).join(`\\${q}`)
  return text
    .split('\n')
    .map((line) => (/^\s*(\/\/|\*|\/\*)/.test(line) ? line : line.replace(literal, (s) => s.replace(word, () => escaped(s[0])))))
    .join('\n')
}

/** The Vite hook for the sources a brand's build reads in its own form,
 *  run before Vite's resolver and its JSON plugin (enforce: 'pre'):
 *  the Help explorer's catalog import points at this build's catalog
 *  (catalogFor), the widget kit manifest's prose names the brand's
 *  product (brandZenLibJson), and so do the widget capabilities' words
 *  (brandModuleStrings on k2-caps.generated.ts) and the Styles'
 *  descriptions (styles.generated.ts); the live views' sample
 *  files lose their spec notes (brandLiveSampleJson). vite.config.ts and vite.config.web.ts use it
 *  beside viteBrandValues. */
export function viteBrandCatalog() {
  let catalog = null
  let brand = null
  return {
    name: 'k2-brand-catalog',
    enforce: 'pre',
    configResolved() {
      brand = readBrand(brandDir(''))
      catalog = catalogFor(brand)
    },
    resolveId(id) {
      if (!catalog) return null
      if (id === '@shared/cli-catalog.generated.json' || resolve(id) === CATALOG_SOURCE) return catalog
      return null
    },
    transform(code, id) {
      if (!brand) return null
      const file = resolve(id.split('?')[0])
      const liveSample = file.endsWith('.json') && file.startsWith(`${LIVE_VIEW_SAMPLES}/`)
      const out = file === ZEN_LIB_SOURCE
        ? brandZenLibJson(code, brand)
        : file === CAPS_SOURCE || file === STYLES_SOURCE
          ? brandModuleStrings(code, brand)
          : liveSample
            ? brandLiveSampleJson(code, brand)
            : code
      return out === code ? null : { code: out, map: null }
    },
  }
}

function main(argv) {
  const args = argv.slice(2)
  const cmd = args.shift()
  let dirArg = ''
  let check = false
  let print = false
  let out = ''
  while (args.length) {
    const a = args.shift()
    if (a === '--brand') dirArg = args.shift() ?? ''
    else if (a === '--check') check = true
    else if (a === '--print') print = true
    else if (a === '--out') out = args.shift() ?? ''
    else throw new Error(`brand-values: unknown argument ${a}`)
  }
  const brand = readBrand(brandDir(dirArg))
  if (cmd === 'renderer') {
    const rel = relative(ROOT, RENDERER_OUT)
    if (print) return void process.stdout.write(rendererModule(brand))
    if (out) {
      if (check) throw new Error('brand-values: --check reads the committed file; leave --out out')
      const file = isAbsolute(out) ? out : join(ROOT, out)
      mkdirSync(dirname(file), { recursive: true })
      writeRendererModule(brand, file)
      console.log(`brand-values: wrote ${shown(file)} for ${brand.id}`)
      return
    }
    const hostsRel = relative(ROOT, HOSTS_OUT)
    if (check) {
      for (const [file, want, name] of [[RENDERER_OUT, rendererModule(brand), rel], [HOSTS_OUT, hostsModule(brand), hostsRel]]) {
        let have = ''
        try {
          have = readFileSync(file, 'utf8')
        } catch {
          have = ''
        }
        if (have !== want) {
          console.error(`brand-values: ${name} is not what ${shown(brand.file)} makes; run node scripts/brand-values.mjs renderer`)
          process.exit(1)
        }
        console.log(`brand-values: ${name} is current for ${brand.id}`)
      }
      return
    }
    const wrote = writeRendererModule(brand)
    console.log(`brand-values: ${rel} ${wrote ? 'written' : 'already current'} for ${brand.id}`)
    const wroteHosts = writeHostsModule(brand)
    console.log(`brand-values: ${hostsRel} ${wroteHosts ? 'written' : 'already current'} for ${brand.id}`)
    return
  }
  if (cmd === 'hosts') {
    if (print) return void process.stdout.write(hostsModule(brand))
    const file = out ? (isAbsolute(out) ? out : join(ROOT, out)) : HOSTS_OUT
    if (out) mkdirSync(dirname(file), { recursive: true })
    writeHostsModule(brand, file)
    console.log(`brand-values: wrote ${shown(file)} for ${brand.id}`)
    return
  }
  if (cmd === 'tauri') {
    const json = JSON.stringify(tauriOverlay(brand), null, 2) + '\n'
    if (out) {
      const file = isAbsolute(out) ? out : join(ROOT, out)
      mkdirSync(dirname(file), { recursive: true })
      writeFileSync(file, json)
      console.log(`brand-values: wrote ${relative(ROOT, file)} for ${brand.id}`)
    } else {
      process.stdout.write(json)
    }
    return
  }
  if (cmd === 'web-loader') {
    if (!out) throw new Error('brand-values: web-loader needs --out DIR')
    const dir = isAbsolute(out) ? out : join(ROOT, out)
    mkdirSync(dir, { recursive: true })
    for (const name of WEB_LOADER_FILES) {
      const text = readFileSync(join(ROOT, 'web/loader', name), 'utf8')
      const branded = brandWebText(text, brand)
      // A brand's tab icons sit beside the loader at the origin's root,
      // where the edge serves the loader's files.
      writeFileSync(join(dir, name), name.endsWith('.html') ? brandFavicons(branded, brand, '/') : branded)
    }
    for (const [name, data] of Object.entries(brand.favicons?.files ?? {})) writeFileSync(join(dir, name), data)
    console.log(`brand-values: wrote the web loader to ${shown(dir)} for ${brand.id}`)
    return
  }
  if (cmd === 'shell') return void process.stdout.write(shellValues(brand))
  if (cmd === 'icns') return void process.stdout.write(`${helperIcns(brand)}\n`)
  if (cmd === 'dmg-background') return void process.stdout.write(`${dmgBackground(brand)}\n`)
  if (cmd === 'info-plist') {
    const plist = infoPlist(brand)
    if (out) {
      const file = isAbsolute(out) ? out : join(ROOT, out)
      mkdirSync(dirname(file), { recursive: true })
      writeFileSync(file, plist)
      console.log(`brand-values: wrote ${relative(ROOT, file)} for ${brand.id}`)
    } else {
      process.stdout.write(plist)
    }
    return
  }
  if (cmd === 'update-keys') {
    const problems = updateKeyProblems(brand)
    if (problems.length) {
      for (const line of problems) console.error(`brand-values: REFUSED ${line}`)
      process.exit(1)
    }
    for (const k of brand.update.keys) console.log(`${k.role} ${k.key_id} ${k.pubkey}`)
    console.log(`brand-values: ${brand.id}'s update keys are its own`)
    return
  }
  console.error('usage: brand-values.mjs renderer [--check|--print|--out FILE] | hosts [--print|--out FILE] | tauri [--out FILE] | shell | icns | dmg-background | info-plist [--out FILE] | web-loader --out DIR | update-keys   [--brand DIR]')
  process.exit(2)
}

// Run as a program, not imported. Both paths are resolved through any
// symlink (a macOS temp folder under /var is one), so a run through a linked
// path still runs. A run that names this file but isn't it fails loudly: a
// brand build must never quietly skip writing its values.
function realOrSelf(p) {
  try {
    return realpathSync(p)
  } catch {
    return resolve(p)
  }
}
const SELF = realOrSelf(fileURLToPath(import.meta.url))
const ARGV1 = process.argv[1] ? realOrSelf(resolve(process.argv[1])) : ''
if (ARGV1 && ARGV1 !== SELF && basename(ARGV1) === basename(SELF)) {
  console.error(`brand-values.mjs: started as ${process.argv[1]}, which is not this file (${SELF}); refusing to do nothing`)
  process.exit(2)
}
if (ARGV1 === SELF) {
  try {
    main(process.argv)
  } catch (e) {
    console.error(e.message)
    process.exit(1)
  }
}
