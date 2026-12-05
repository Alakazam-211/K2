import { defineConfig } from 'vitest/config'
import { resolve } from 'path'

// Vitest runs alongside the Vite dev server but has its own config
// file so test runs don't inherit Tauri-specific build settings
// (asset paths, envPrefix gates, etc.). Re-uses the `@` / `@shared`
// path aliases so tests can import modules the same way production
// code does.
//
// Convention: colocate tests with source using a `.test.ts` suffix —
// `terminalGrid.ts` gets `terminalGrid.test.ts` in the same folder.
// The default `include` glob below picks them up everywhere under
// `src/`, no per-folder wiring required.
export default defineConfig({
  // The handover's renderer half, as in a brand-k2 build (vite.config.ts).
  define: {
    'import.meta.env.VITE_K2_BRIDGE_SERVE': JSON.stringify('1'),
    // K5's first screen, as in a brand-k5 build (its entry still checks the
    // brand at run time).
    'import.meta.env.VITE_K2_BRIDGE_RECEIVE': JSON.stringify('1'),
  },
  resolve: {
    alias: {
      '@': resolve(__dirname, 'src/renderer'),
      '@shared': resolve(__dirname, 'src/shared'),
      // 0.46.5 activity SDK: @k2/activity's core (one copy of the turn words).
      '@k2/activity': resolve(__dirname, 'sdk/activity/src/core.ts'),
      // OA4 (prd-ocmail-admin-in-k2-v1): the mail reader views (MIT, NOTICE in the package).
      '@k2/mail-reader': resolve(__dirname, 'sdk/mail-reader/src/index.ts'),
      // Live docs: the vendored k2-mpc-base client library (as vite.config.ts).
      '@k2/mpc-client': resolve(__dirname, 'vendor/k2-mpc-base/client/src/index.ts'),
    },
    dedupe: ['@codemirror/state', '@codemirror/view', '@codemirror/language', '@codemirror/commands', '@codemirror/lang-markdown'],
  },
  test: {
    // sdk/server: the App server SDK's unit tests (runtime S23).
    // sdk/supabase: @k2/supabase, the supabase-js shim (prd-app-supabase-compat-v1 §8.2).
    // sdk/activity: @k2/activity, the activity SDK's core (0.46.5).
    // sdk/mail-reader: @k2/mail-reader, the mail reader views (OA4).
    include: ['src/**/*.test.ts', 'src/**/*.test.tsx', 'sdk/server/test/**/*.test.ts', 'sdk/supabase/test/**/*.test.ts', 'sdk/activity/test/**/*.test.ts', 'sdk/mail-reader/test/**/*.test.ts', 'sdk/mail-reader/test/**/*.test.tsx'],
    environment: 'node',
  },
})
