import './globals.css'
// Dev-only room-frame shim (Home P1.5 spike). Must stay the first JS import.
import './dev/room-frame-shim'
import ReactDOM from 'react-dom/client'
import { Suspense } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { bridgeBootStatus, K5BridgeScreenLazy } from './lib/k5-bridge/entry'
import { SWITCH_UNFINISHED_TEXT, switchUnfinished } from './lib/k5-k2-import-apply'
import { firstScreenWaiting, K5FirstScreenLazy } from './lib/k5-first/entry'
import { ConnectionGate } from './components/ConnectionGate'
import { installExternalLinkHandler } from './lib/external-link-handler'
import { installRandomUUIDPolyfill } from './lib/random-uuid'
import { desktopOsFromNavigator } from './lib/desktop-chrome'
import { installDocHiddenAttr } from './lib/doc-hidden'
import { installNativeContextMenuGuard } from './lib/native-context-menu'
import { bootWebHostIfNeeded } from './web/boot-host'
import { WebBundleBar } from './web/WebBundleBar'
import { isWebClient } from './lib/is-web'
import { installRendererHeartbeat } from './lib/renderer-heartbeat'
import { bootZenPausedStart, noteZenWidgetsHeartbeat, noteZenWidgetsVisibility } from './lib/zen/zen-widgets-running'
import { bootStores } from './boot-stores'
import { stampScrollBars } from './lib/scroll-bar-width'
import { followHoverTipsAcrossWindows } from './stores/hover-tips'

// The stores' first loads (boot-stores.ts). First on purpose: these ran
// while the imports above were evaluated, before anything below.
bootStores()

// Hosted web over plain HTTP (LAN IP / remote vite:dev:web) is not a
// secure context — crypto.randomUUID is missing and toast/tabs/transfer
// blow up on drop. Polyfill before any store runs.
installRandomUUIDPolyfill()

// `data-os` on <html>: lets globals.css theme native form controls off
// macOS (dark <select> on Linux/Windows) without touching macOS rendering.
document.documentElement.setAttribute('data-os', desktopOsFromNavigator(navigator))

// `data-bars-take-room`: where the system always shows scroll bars, globals.css
// gives them the theme's colours (lib/scroll-bar-width.ts).
stampScrollBars()

// `data-doc-hidden` on <html> while the window is hidden: globals.css
// pauses the always-on spinners under it (lib/doc-hidden.ts).
installDocHiddenAttr()

// Release builds: no webview menu (Inspect Element) on a right-click the app
// doesn't handle; text fields keep theirs (lib/native-context-menu.ts).
installNativeContextMenuGuard(window, import.meta.env.DEV)

// Dev-only frame-gap logger (lib/perf/frame-log.ts, window.__k2Frames). It
// starts only with `localStorage['k2.perf.frames'] = '1'`; a production
// bundle drops this branch and the module.
if (import.meta.env.DEV && window === window.top) {
  void import('./lib/perf/frame-log').then((m) => m.initFrameLog())
}

// 0.39.x (Issue #6): webview liveness HEARTBEAT.
// Beat once synchronously the instant the bundle executes (so the
// Rust-side watchdog in src-tauri/src/webview_watchdog.rs knows the
// renderer JS came alive at launch), then on a ~3s timer for the rest of
// the session. The watchdog reloads the webview from Rust (the programmatic
// equivalent of right-click → Reload) if these heartbeats go stale and an
// eval probe goes unanswered — covering BOTH the black-screen-after-update
// launch failure AND a mid-session content-process death (e.g. the
// renderer crashing after the laptop sleeps + wakes).
//
// Zen v2 (prd-zen-user-widgets-v2 UW32, UW56): the watchdog is per window
// (Tauri tells `renderer_heartbeat` which window called), and each beat
// also counts toward a Garden's "custom widgets started fine" marker. At
// boot this window asks whether the watchdog reloaded it, so a Garden whose
// widgets froze the window opens with them paused.
//
// 0.46.9: each beat says whether the page is visible, and a visibility
// change beats at once, so the shell doesn't take a hidden window's
// throttled timers for a freeze (lib/renderer-heartbeat.ts).
installRendererHeartbeat({
  invoke: (cmd, args) => invoke(cmd, args),
  onBeat: noteZenWidgetsHeartbeat,
  // A hidden window's timers are throttled: a watchdog reload then is not
  // a widget freeze, and the widgets relaunch (zen-widgets-running.ts).
  onVisibilityChange: () => noteZenWidgetsVisibility(),
})
void bootZenPausedStart(() => invoke<number | null>('watchdog_take_reload_note'))

// NOTE: do NOT statically import `./App` here. ConnectionGate uses
// `import('./App')` dynamically only AFTER the daemon is verified
// healthy. Statically importing it would defeat the gate: App's
// transitively-imported stores (projects, tabs, settings, focus-
// groups, timer, assistant, …) fire eager daemon fetches at
// module-init time, and those fetches would race the gate's daemon
// readiness check — the exact bug 0.39.2 left unsolved.

const root = document.getElementById('root')!

// "Show hover tips" flipped in another window of this install (stores/hover-tips.ts).
followHoverTipsAcrossWindows()

installExternalLinkHandler()

// Hosted web (VITE_WEB): force a single same-origin ConnectHost BEFORE
// ConnectionGate runs so the gate never polls the Tauri local path.
bootWebHostIfNeeded()

// Zen v2 S0 spike (prd-zen-user-widgets-v2 §15): a build with
// `VITE_K2_ZEN_SPIKE=s0` (a throwaway signed build on mac-q / laptop-a), or
// `?zenspike=s0` on the dev page, renders the sealed-frame capability spike
// instead of the app. A normal build never sets the variable, so this branch
// and the spike module drop out.
const zenSpikeS0 =
  window === window.top &&
  (import.meta.env.VITE_K2_ZEN_SPIKE === 's0' ||
    (import.meta.env.DEV && new URLSearchParams(window.location.search).get('zenspike') === 's0'))

// ConnectionGate (0.39.3): polls daemon's /ping until reachable,
// THEN dynamically imports + mounts App. The dynamic import is the
// key — App.tsx (and all its transitive imports) stays out of the
// JS context until the daemon is confirmed healthy, so no store
// fires a fetch against a down daemon. Closes the black-screen
// race + reusable for K2 Connect's remote-daemon scenario.
//
// Dev-only (Home P1.5 spike): `VITE_K2_ROOMFRAME_PROBE=1` or `?roomframe=1`
// renders the room-frame IPC probe instead of the app. `import.meta.env.DEV`
// is a build-time constant, so a production bundle drops this branch and the
// probe module.
const roomFrameProbe =
  import.meta.env.DEV &&
  (window === window.top
    ? Boolean(import.meta.env.VITE_K2_ROOMFRAME_PROBE) ||
      new URLSearchParams(window.location.search).has('roomframe')
    : window.location.hash === '#room=probe')

if (roomFrameProbe) {
  void import('./dev/room-frame-probe').then((m) => m.startRoomFrameProbe(root))
} else if (zenSpikeS0) {
  void import('./dev/zen-spike-s0').then((m) => m.startZenSpikeS0(root))
} else {
  const renderApp = (): void => {
    ReactDOM.createRoot(root).render(
      <>
        <ConnectionGate />
        {isWebClient() && <WebBundleBar />}
        {/* Always the last thing in #root: an empty box that draws nothing,
            takes no clicks and isn't read out. Without it, whatever opens
            after the app (a menu, the palette, a question) takes
            `:last-child` away from the app, and WebKit then works out every
            style in the app again, and once more when it closes: more than
            half of a right-click menu's time. Nothing may render after it. */}
        <div hidden aria-hidden="true" data-root-end="" />
      </>
    )
  }
  // The K5 bridge (brand k2 desktop only; null elsewhere, and the chunk is
  // folded out of other brands): a switch pending (5′) or a computer K5
  // owns (5). The app started no daemon then; this window shows that
  // state's screen instead of the gate.
  const Screen = K5BridgeScreenLazy
  const start = (): void => {
    if (Screen) {
      void bridgeBootStatus().then((status) => {
        if (!status) {
          renderApp()
          return
        }
        ReactDOM.createRoot(root).render(
          <Suspense fallback={null}>
            <Screen status={status} />
          </Suspense>
        )
      })
    } else {
      renderApp()
    }
  }
  // K5 (brand k5): beside an idle K2 home, nothing chosen yet, the app
  // started nothing; its first screen offers Switch from K2 or Start fresh.
  const First = K5FirstScreenLazy
  const startOrFirst = (): void => {
    if (!First) {
      start()
      return
    }
    void firstScreenWaiting().then((waiting) => {
      if (!waiting) {
        start()
        return
      }
      ReactDOM.createRoot(root).render(
        <Suspense fallback={null}>
          <First />
        </Suspense>
      )
    })
  }
  // K5 (brand k5): a switch from K2 this launch didn't finish. The app
  // holds its home and started nothing; the window says only that: the
  // first screen's k11-unfinished (K.11), with Restart, where that screen
  // is built, else the same words in one line.
  void switchUnfinished().then((unfinished) => {
    if (!unfinished) {
      startOrFirst()
      return
    }
    if (First) {
      ReactDOM.createRoot(root).render(
        <Suspense fallback={null}>
          <First unfinished />
        </Suspense>
      )
      return
    }
    ReactDOM.createRoot(root).render(
      <div role="status" style={{ display: 'flex', alignItems: 'center', justifyContent: 'center', height: 'var(--k2-vh)' }}>
        {SWITCH_UNFINISHED_TEXT}
      </div>
    )
  })
}
