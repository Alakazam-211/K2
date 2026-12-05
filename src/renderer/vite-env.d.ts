/// <reference types="vite/client" />

interface ImportMetaEnv {
  readonly VITE_WEB?: boolean | string
  readonly VITE_APP_VERSION?: string
  /** Dev-only room-frame IPC probe (Home P1.5 spike). */
  readonly VITE_K2_ROOMFRAME_PROBE?: string
  /** Dev-only: POST the room-frame probe results to this URL. */
  readonly VITE_K2_ROOMFRAME_SINK?: string
  /** Dev-only: ConnectHost JSON for a `#room=<id>` probe frame (temp daemons only). */
  readonly VITE_K2_ROOMFRAME_HOST?: string
  /** Throwaway spike builds only: `s0` renders the Zen v2 sealed-frame spike instead of the app. */
  readonly VITE_K2_ZEN_SPIKE?: string
  /** `1` in a build of the brand that serves the K2 → K5 handover (vite.config.ts). */
  readonly VITE_K2_BRIDGE_SERVE?: string
  /** `1` in a build of the brand that takes over from K2 (vite.config.ts). */
  readonly VITE_K2_BRIDGE_RECEIVE?: string
  /** Zones our relays serve for other brands' servers (comma or space
   *  separated), built into the app (lib/cross-brand-signin.ts). Private
   *  release config: never a server's answer. */
  readonly VITE_K2_SERVED_ZONES?: string
}

interface ImportMeta {
  readonly env: ImportMetaEnv
}
