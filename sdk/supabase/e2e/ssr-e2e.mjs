// The real @supabase/ssr and supabase-js against K2's doors, end to end
// (gap: SSR cookie sessions). A test rig, never shipped. The Rust test
// crates/k2-daemon/src/apps/compat/ssr_e2e_real_pg.rs serves the doors on
// real Postgres and runs this with:
//
//   SSR_LINK_URL    the doors as server code on K2's App runtime sees them
//                   (the gateway link)
//   SSR_PUBLIC_URL  the App's public host with session-bearer-public on
//                   (server code on another host, Supabase's model)
//   SSR_OFF_URL     the public host with it off (the default)
//   SSR_KEY         the App's publishable key
//   SSR_EMAIL, SSR_PASSWORD   an App user (synthetic)
//   SSR_ROWS        the bodies of that user's notes, JSON (RLS decides)
//
// node --experimental-strip-types ssr-e2e.mjs  (it imports the shim's .ts)
//
// Prints one line per check and exits 1 if any failed. Never skips.

import { createServerClient } from '@supabase/ssr'

import { JWT_COOKIE, SESSION_COOKIE, k2Cookies } from '../src/index.ts'

const env = (k) => {
  const v = process.env[k]
  if (!v) {
    console.error(`missing ${k}`)
    process.exit(2)
  }
  return v
}
const LINK = env('SSR_LINK_URL')
const PUBLIC = env('SSR_PUBLIC_URL')
const OFF = env('SSR_OFF_URL')
const KEY = env('SSR_KEY')
const EMAIL = env('SSR_EMAIL')
const PASSWORD = env('SSR_PASSWORD')
const ROWS = JSON.parse(env('SSR_ROWS'))

let failed = 0
const check = (name, ok, seen) => {
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${name}${ok ? '' : `: ${JSON.stringify(seen)}`}`)
  if (!ok) failed++
}

/** What Next.js `cookies()` gives a server action: a jar per browser. */
function jar() {
  const m = new Map()
  return {
    m,
    getAll: () => [...m].map(([name, value]) => ({ name, value })),
    set(name, value) {
      if (value) m.set(name, value)
      else m.delete(name)
    },
  }
}

/** A plain @supabase/ssr cookie adapter, as an app outside K2 writes it. */
function plain(j) {
  return {
    getAll: () => j.getAll(),
    setAll: (list) => {
      for (const c of list) j.set(c.name, c.options?.maxAge === 0 ? '' : c.value)
    },
  }
}

const settle = () => new Promise((r) => setTimeout(r, 100))
const bodies = (data) => (Array.isArray(data) ? data.map((r) => r.body).sort() : data)

// ── 1. On K2's App runtime (the link), with the shim's cookie adapter ──
{
  const browser = jar()
  // One request: the sign-in form's server action.
  const s1 = createServerClient(LINK, KEY, { cookies: k2Cookies(browser, { supabaseUrl: LINK }) })
  const signIn = await s1.auth.signInWithPassword({ email: EMAIL, password: PASSWORD })
  check('link: signInWithPassword', !signIn.error && signIn.data.user?.email === EMAIL, signIn.error ?? signIn.data)
  await settle()
  check('link: the session is kept in K2 cookies only', browser.m.has(SESSION_COOKIE) && browser.m.has(JWT_COOKIE) && ![...browser.m.keys()].some((k) => k.startsWith('sb-')), [...browser.m.keys()])
  check('link: the pass cookie is the pass', String(browser.m.get(SESSION_COOKIE)).startsWith('k2skn_'), browser.m.get(SESSION_COOKIE))
  // The next request: a server component reading the person.
  const s2 = createServerClient(LINK, KEY, { cookies: k2Cookies(browser, { supabaseUrl: LINK }) })
  const user = await s2.auth.getUser()
  check('link: getUser on the next request', !user.error && user.data.user?.id === signIn.data.user?.id, user.error ?? user.data)
  const notes = await s2.from('notes').select('body')
  check('link: .from() runs as the person (RLS)', !notes.error && JSON.stringify(bodies(notes.data)) === JSON.stringify(ROWS), notes.error ?? notes.data)
  const out = await s2.auth.signOut()
  check('link: signOut', !out.error, out.error)
  await settle()
  check('link: signOut clears the K2 cookies', !browser.m.has(SESSION_COOKIE) && !browser.m.has(JWT_COOKIE), [...browser.m.keys()])
  const s3 = createServerClient(LINK, KEY, { cookies: k2Cookies(browser, { supabaseUrl: LINK }) })
  const after = await s3.auth.getUser()
  check('link: no user after signOut', after.data.user === null, after.data)
}

// ── 2. On another host, plain @supabase/ssr, session-bearer-public on ──
{
  const browser = jar()
  const s1 = createServerClient(PUBLIC, KEY, { cookies: plain(browser) })
  const signIn = await s1.auth.signInWithPassword({ email: EMAIL, password: PASSWORD })
  check('public+switch: signInWithPassword hands out a session', !signIn.error && !!signIn.data.session?.access_token, signIn.error ?? signIn.data)
  await settle()
  check("public+switch: @supabase/ssr keeps it in the app's own cookie", [...browser.m.keys()].some((k) => k.startsWith('sb-') && k.includes('-auth-token')), [...browser.m.keys()])
  const s2 = createServerClient(PUBLIC, KEY, { cookies: plain(browser) })
  const user = await s2.auth.getUser()
  check('public+switch: getUser on the next request', !user.error && user.data.user?.id === signIn.data.user?.id, user.error ?? user.data)
  const notes = await s2.from('notes').select('body')
  check('public+switch: .from() runs as the person (RLS)', !notes.error && JSON.stringify(bodies(notes.data)) === JSON.stringify(ROWS), notes.error ?? notes.data)
  const out = await s2.auth.signOut()
  check('public+switch: signOut', !out.error, out.error)
}

// ── 3. The same, with the switch off: no token leaves the door ──
{
  const browser = jar()
  const s1 = createServerClient(OFF, KEY, { cookies: plain(browser) })
  const signIn = await s1.auth.signInWithPassword({ email: EMAIL, password: PASSWORD })
  check('public, switch off: no token in the answer', !signIn.data.session?.access_token, signIn.data.session)
  await settle()
  const s2 = createServerClient(OFF, KEY, { cookies: plain(browser) })
  const user = await s2.auth.getUser()
  check('public, switch off: server code on another host gets no user', user.data.user === null, user.data)
}

console.log(failed === 0 ? 'ALL OK' : `${failed} FAILED`)
process.exit(failed === 0 ? 0 : 1)
