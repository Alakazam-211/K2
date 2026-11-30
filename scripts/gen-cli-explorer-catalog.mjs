#!/usr/bin/env node
// Builds the Help explorer's CLI catalog from the CLIs themselves, so the
// renderer never hand-forks their text:
//
//   k2 --schema          every agent-facing verb (usage + description)
//   k2 study [--json]    the bounded teaching pages (ids, titles, summaries)
//   k2 study <id> --json each page's body
//   crates/k2-node/src/main_unix.rs  the k2-node USAGE text (no build needed)
//
// All of those print without a daemon. The CLI runs with a clean env and a
// throwaway HOME so it never reads a real ~/.k2 or talks to a daemon.
//
//   node scripts/gen-cli-explorer-catalog.mjs          write the file
//   node scripts/gen-cli-explorer-catalog.mjs --check  exit 1 if stale
//
// Output: src/shared/cli-catalog.generated.json (our brand's, committed).
//
// A brand that isn't ours prints its own catalog through its own command:
//
//   node scripts/gen-cli-explorer-catalog.mjs --cli <its k5 binary> \
//       --node <its k2-node binary> --out FILE
//
// runs that binary (crates/k5-cli built with K2_BRAND_DIR, which embeds
// the same cli/text pages and --schema, rewritten for the brand by
// crates/k5-cli/build.rs) in place of cli/k2, and takes k2-node's part
// from what that k2-node prints for --help. The web build reads FILE
// through K2_CLI_CATALOG (scripts/brand-values.mjs viteBrandValues), and
// a partner build without one stops.

import { execFile } from 'node:child_process'
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { promisify } from 'node:util'

const run = promisify(execFile)
const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const K2 = join(ROOT, 'cli/k2')
const NODE_MAIN = join(ROOT, 'crates/k2-node/src/main_unix.rs')
export const OUT = join(ROOT, 'src/shared/cli-catalog.generated.json')

/** Nouns `k2 --schema` does not list yet. Their `--help` is captured when it
 *  prints without a daemon; the rest fall back to `k2 help <noun>`. */
const HELP_ONLY_NOUNS = ['sidecar', 'hooks', 'onboarding', 'commit']

/** Leftover aliases `k2 study` keeps for old links; the explorer skips them. */
const STUDY_ALIASES = new Set(['skins', 'llm-accounts'])

/** `k2 <noun> --help` if it prints without a daemon, else null. */
async function nounHelp(home, noun) {
  try {
    const out = (await k2(home, [noun, '--help'])).trimEnd()
    return out ? out : null
  } catch {
    // Exits non-zero (needs a daemon): the explorer says `k2 help <noun>`.
    return null
  }
}

/** The bash that runs cli/k2. On Windows that is Git Bash, found the way the
 *  installed `k2.cmd` shim finds it (a bare `bash` there can be WSL's). */
function bashFor(platform, env, exists) {
  if (platform !== 'win32') return 'bash'
  const roots = [env.ProgramFiles, env['ProgramFiles(x86)']].filter(Boolean)
  const found = roots.map((r) => join(r, 'Git', 'bin', 'bash.exe')).find(exists)
  if (!found) throw new Error('Git Bash not found under Program Files: cli/k2 runs in Git for Windows bash')
  return found
}

/** The env cli/k2 runs under: a bare PATH, the temp HOME, UTF-8. Windows
 *  also keeps SystemRoot (Git Bash's runtime needs it) and Git Bash puts
 *  its own /usr/bin first. */
function k2Env(platform, env, home) {
  const base = { PATH: '/usr/bin:/bin:/usr/sbin:/sbin', HOME: home, LANG: 'C.UTF-8' }
  if (platform !== 'win32') return base
  return { ...base, PATH: env.PATH ?? env.Path ?? '', SystemRoot: env.SystemRoot }
}

/** The command the catalog is read from: cli/k2 under bash, or a brand's
 *  own built binary (--cli). */
let CLI_BIN = null

async function k2(home, args) {
  const [file, argv] = CLI_BIN ? [CLI_BIN, args] : [bashFor(process.platform, process.env, existsSync), [K2, ...args]]
  const { stdout, stderr } = await run(file, argv, {
    cwd: ROOT,
    env: k2Env(process.platform, process.env, home),
    maxBuffer: 16 * 1024 * 1024,
  })
  if (stderr.trim()) throw new Error(`k2 ${args.join(' ')} wrote to stderr:\n${stderr}`)
  return stdout
}

function parseStudySummaries(text) {
  const out = {}
  for (const line of text.split('\n')) {
    const m = /^ {2}([a-z][a-z0-9-]*) {2,}(\S.*)$/.exec(line)
    if (m) out[m[1]] = m[2].trim()
  }
  return out
}

/** k2-node's USAGE: one row per `k2-node …` line, continuation lines folded in.
 *  The literal in main_unix.rs is our brand's text byte for byte: k2-node
 *  prints it through k2_brand::brand_text::this_build, which leaves the
 *  default brand's text as it is. A brand that isn't ours prints its own
 *  (the product, the command, the hosts), read with --node from what its
 *  k2-node prints for --help (parseNodeUsageText). */
export function parseNodeUsage(src) {
  const m = /const USAGE: &str = r#"([\s\S]*?)"#;/.exec(src)
  if (!m) throw new Error(`no USAGE in ${NODE_MAIN}`)
  return parseNodeUsageText(m[1])
}

/** The same, from the USAGE text itself (what `k2-node --help` prints). */
export function parseNodeUsageText(usage) {
  const commands = []
  let section = 'Commands'
  for (const raw of usage.split('\n').slice(1)) {
    const line = raw.replace(/\s+$/, '')
    if (!line.trim()) {
      section = 'Run and manage'
      continue
    }
    const cmd = /^ {2}((?:sudo )?k2-node) (\S+)(.*)$/.exec(line)
    if (cmd) {
      const sub = cmd[2]
      const rest = cmd[3]
      // `usage   (note)` or `usage   description` after 3+ spaces.
      const split = /^(.*?\S) {3,}(\S.*)$/.exec(`${cmd[1]} ${sub}${rest}`)
      const full = split ? split[1] : `${cmd[1]} ${sub}${rest}`
      let note = split ? split[2] : ''
      note = note.replace(/^\((.*)\)$/, '$1')
      commands.push({ noun: sub, usage: full.trim(), note, section })
      continue
    }
    if (/^\S/.test(line)) {
      const head = line.replace(/:$/, '').replace(/ \(.*\)$/, '').replace(/:.*$/, '')
      if (/^Agents never run this/.test(line)) continue
      section = head
      continue
    }
    const prev = commands[commands.length - 1]
    if (!prev) continue
    const cont = line.trim()
    if (/^(Over SSH|ssh |\(the password)/.test(cont)) continue
    if (/^\(.*\)$/.test(cont)) prev.note = prev.note ? `${prev.note} ${cont.slice(1, -1)}` : cont.slice(1, -1)
    else prev.usage = `${prev.usage} ${cont}`
  }
  const tagline = usage.split('\n')[0].replace(/^k2-node — /, '')
  const footer = /Agents never run this[^\n]*/.exec(usage)?.[0] ?? ''
  return { tagline, footer, commands }
}

/** What a built k2-node prints for --help (its USAGE). */
async function nodeHelpText(bin, home) {
  const { stdout } = await run(bin, ['--help'], { env: k2Env(process.platform, process.env, home), maxBuffer: 4 * 1024 * 1024 })
  if (!stdout.trim()) throw new Error(`${bin} --help printed nothing`)
  return stdout.replace(/\n+$/, '')
}

export async function buildCatalog({ cli = null, node = null } = {}) {
  CLI_BIN = cli
  const home = mkdtempSync(join(tmpdir(), 'k2-explorer-gen-'))
  try {
    const [schemaText, studyJson, studyText] = await Promise.all([
      k2(home, ['--schema']),
      k2(home, ['study', '--json']),
      k2(home, ['study']),
    ])
    const schema = JSON.parse(schemaText)
    const commands = schema.commands.map((c) => ({
      name: c.name,
      usage: c.usage,
      description: c.description,
    }))
    const summaries = parseStudySummaries(studyText)
    const topics = JSON.parse(studyJson).topics.filter((t) => !STUDY_ALIASES.has(t.id))
    const pages = (await Promise.all(
      topics.map(async (t) => {
        let text
        try {
          text = await k2(home, ['study', t.id, '--json'])
        } catch (e) {
          // A brand's own binary with no shell CLI does not print the few
          // topics still written in bash (crates/k5-cli/src/pages.rs: app-api,
          // app-errors, live): its CLI has no such page, so neither does its
          // explorer. Any other failure stops.
          if (CLI_BIN && /is not built into this program/.test(String(e?.stderr ?? ''))) {
            console.error(`gen-cli-explorer-catalog: ${t.id}: not printed by this brand's command; left out`)
            return null
          }
          throw e
        }
        const page = JSON.parse(text)
        if (page.id !== t.id) throw new Error(`k2 study ${t.id} returned id ${page.id}`)
        const summary = summaries[t.id]
        if (!summary) throw new Error(`k2 study catalog has no summary line for ${t.id}`)
        return { id: t.id, title: t.title, summary, body: page.body }
      }),
    )).filter(Boolean)
    const help = {}
    for (const [noun, text] of await Promise.all(
      HELP_ONLY_NOUNS.map(async (n) => [n, await nounHelp(home, n)]),
    )) {
      if (text) help[noun] = text
    }
    const k2Node = node ? parseNodeUsageText(await nodeHelpText(node, home)) : parseNodeUsage(readFileSync(NODE_MAIN, 'utf8'))
    return {
      note: cli
        ? 'Generated by scripts/gen-cli-explorer-catalog.mjs from a brand\'s own k5 and k2-node binaries (--schema, study, --help). Do not edit.'
        : 'Generated by scripts/gen-cli-explorer-catalog.mjs from cli/k2 (--schema, study) and crates/k2-node/src/main_unix.rs. Do not edit.',
      k2: { description: schema.description, commands, help },
      study: pages,
      k2Node,
    }
  } finally {
    rmSync(home, { recursive: true, force: true })
    CLI_BIN = null
  }
}

export function serialize(catalog) {
  return `${JSON.stringify(catalog, null, 1)}\n`
}

/** `--name VALUE` from argv, or null. */
function flag(argv, name) {
  const i = argv.indexOf(name)
  if (i < 0) return null
  const v = argv[i + 1]
  if (!v || v.startsWith('--')) throw new Error(`${name} needs a value`)
  return resolve(v)
}

const isMain = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)
if (isMain) {
  const argv = process.argv.slice(2)
  const cli = flag(argv, '--cli')
  const node = flag(argv, '--node')
  const out = flag(argv, '--out')
  if ((cli || node) && !(cli && node && out)) throw new Error('--cli, --node and --out go together: a brand\'s catalog is written to its own file')
  if (cli && argv.includes('--check')) throw new Error('--check compares the committed file (our brand\'s); leave --cli out')
  const text = serialize(await buildCatalog({ cli, node }))
  if (out) {
    writeFileSync(out, text)
    console.log(`wrote ${out} (${text.length} bytes)`)
  } else if (argv.includes('--check')) {
    const current = readFileSync(OUT, 'utf8')
    if (current !== text) {
      console.error(`${OUT} is stale. Run: node scripts/gen-cli-explorer-catalog.mjs`)
      process.exit(1)
    }
    console.log('src/shared/cli-catalog.generated.json is current')
  } else {
    writeFileSync(OUT, text)
    console.log(`wrote ${OUT} (${text.length} bytes)`)
  }
}
