/**
 * Hosted web client Vite build variant (Stage A).
 *
 * Produces a static SPA under out/web/app/<version>/ with Tauri API packages
 * aliased to browser shims. Does not alter vite.config.ts (desktop/Tauri).
 */
import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'
import { resolve, dirname } from 'path'
import { readFileSync } from 'fs'
import { fileURLToPath } from 'url'
// The brand's names for the renderer (src/renderer/lib/brand.generated.ts),
// written from the brand file before the build.
import { brandDir, readBrand, viteBrandCatalog, viteBrandValues } from './scripts/brand-values.mjs'
import { shikiLeftOutPlugin } from './src/renderer/lib/shiki-vite-plugin'
// Licence notices (the kept shiki grammars' texts and THIRD-PARTY-NOTICES.md)
// into out/web/app/<version>/notices/ (scripts/notices/web-notices-plugin.mjs).
import { webNoticesPlugin } from './scripts/notices/web-notices-plugin.mjs'

const __dirname = dirname(fileURLToPath(import.meta.url))

const pkg = JSON.parse(
  readFileSync(resolve(__dirname, 'package.json'), 'utf-8'),
) as { version: string }

const version: string = pkg.version || 'dev'
const shim = (name: string) => resolve(__dirname, `src/renderer/shims/${name}`)

/** The switch's renderer parts are built only for the brand that takes
 *  over, as in vite.config.ts: the flag folds at build time, so a partner's
 *  web bundle never carries them (tests/garden/renderer-partner-leaks.sh). */
const BRIDGE_RECEIVE_BRAND = 'k5'
const bridgeReceive = readBrand(brandDir('')).id === BRIDGE_RECEIVE_BRAND

export default defineConfig({
  // The code viewer's shiki grammars and themes: left-out ones never reach a
  // chunk (src/renderer/lib/shiki-vite-plugin.ts).
  plugins: [viteBrandValues(), viteBrandCatalog(), react(), tailwindcss(), shikiLeftOutPlugin(__dirname), webNoticesPlugin(__dirname)],
  resolve: {
    alias: {
      '@': resolve(__dirname, 'src/renderer'),
      '@shared': resolve(__dirname, 'src/shared'),
      // 0.46.5 activity SDK: @k2/activity's core (one copy of the turn words).
      '@k2/activity': resolve(__dirname, 'sdk/activity/src/core.ts'),
      // OA4 (prd-ocmail-admin-in-k2-v1): the mail reader views (MIT, NOTICE in the package).
      '@k2/mail-reader': resolve(__dirname, 'sdk/mail-reader/src/index.ts'),
      // Tauri API → browser shims (exact import paths used by the renderer)
      '@tauri-apps/api/core': shim('tauri-core.ts'),
      '@tauri-apps/api/event': shim('tauri-event.ts'),
      '@tauri-apps/api/window': shim('tauri-window.ts'),
      '@tauri-apps/api/webview': shim('tauri-webview.ts'),
      '@tauri-apps/api/webviewWindow': shim('tauri-webview-window.ts'),
      '@tauri-apps/api/app': shim('tauri-app.ts'),
      '@tauri-apps/plugin-opener': shim('plugin-opener.ts'),
      '@tauri-apps/plugin-clipboard-manager': shim('plugin-clipboard-manager.ts'),
      '@tauri-apps/plugin-notification': shim('plugin-notification.ts'),
      '@tauri-apps/plugin-updater': shim('plugin-updater.ts'),
      '@tauri-apps/plugin-process': shim('plugin-process.ts'),
      '@crabnebula/tauri-plugin-drag': shim('plugin-drag.ts'),
      // Wiki 3D: three-render-objects statically imports the (unused)
      // WebGPU renderer; stub it out of the lazy chunk (prd-wiki-3d-view-v1 §6.5).
      'three/webgpu': resolve(__dirname, 'src/renderer/lib/three-webgpu-stub.ts'),
      // Live docs: the vendored k2-mpc-base client library (as vite.config.ts).
      '@k2/mpc-client': resolve(__dirname, 'vendor/k2-mpc-base/client/src/index.ts'),
    },
    dedupe: ['@codemirror/state', '@codemirror/view', '@codemirror/language', '@codemirror/commands', '@codemirror/lang-markdown'],
  },
  root: 'src/renderer',
  base: `/app/${version}/`,
  define: {
    'import.meta.env.VITE_WEB': JSON.stringify(true),
    'import.meta.env.VITE_APP_VERSION': JSON.stringify(version),
    'import.meta.env.VITE_K2_BRIDGE_RECEIVE': JSON.stringify(bridgeReceive ? '1' : '0'),
  },
  build: {
    outDir: `../../out/web/app/${version}`,
    emptyOutDir: true,
  },
  server: {
    port: 5174,
    strictPort: false,
    // Same-origin data plane during `vite:dev:web` — point at a local
    // daemon (K2_DAEMON_PORT or default 0 so proxy is inert until set).
    proxy: process.env.K2_DAEMON_PORT
      ? {
          '/boot-status': {
            target: `http://127.0.0.1:${process.env.K2_DAEMON_PORT}`,
            changeOrigin: true,
          },
          '/cli': {
            target: `http://127.0.0.1:${process.env.K2_DAEMON_PORT}`,
            changeOrigin: true,
            ws: true,
          },
          '/events': {
            target: `http://127.0.0.1:${process.env.K2_DAEMON_PORT}`,
            changeOrigin: true,
            ws: true,
          },
        }
      : undefined,
  },
  clearScreen: false,
  envPrefix: ['VITE_', 'TAURI_'],
})
