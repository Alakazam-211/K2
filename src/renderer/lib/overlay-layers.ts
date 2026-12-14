// Shared z-index layers for full-window overlays that must stack in a
// known order.
//
// The Settings overlay is a full-viewport, opaque layer on top of the
// (still-mounted) workspace shell. Any app-level modal that Settings can
// open — e.g. the remote host file picker behind Settings → Agent →
// Identity → Upload when connected to a server — must sit ABOVE it, or it
// opens hidden behind Settings and only shows once you leave Settings
// ("opens on a different page").

/** The Settings full-viewport overlay (App.tsx). */
export const SETTINGS_OVERLAY_Z = 200

/** The remote host file/folder picker (RemoteFolderPicker). Opened from
 *  Settings, the Projects page and the workspace shell, so it sits above
 *  all of them — same modal layer as IconCropDialog, which follows it in
 *  the icon flow — and below toasts (9999). */
export const HOST_PICKER_Z = 1000

/** The Remove Workspace dialog (RemoveWorkspaceDialog): opened from the
 *  sidebar and from Settings → Workspaces (0.46.7), so above Settings and
 *  below toasts. */
export const REMOVE_WORKSPACE_Z = 1000

/** Add Workspace and Initialize git (AddWorkspaceDialog, GitInitDialog):
 *  opened after the folder picker (HOST_PICKER_Z) from Settings → Workspaces,
 *  Home (⌘O) and the sidebar, so above Settings (200) and Home (150). At 50
 *  they opened hidden under Settings/Home and a new folder seemed to do
 *  nothing. */
export const ADD_WORKSPACE_Z = 1000

/** The floating call tile (Voice/CallTile): over the room and over Zen
 *  (150), so a video call stays in view on every page; below Settings (200),
 *  where the top bar's slim call bar takes over, and below every modal, menu
 *  and toast. It steps aside while a menu or popover overlaps it. */
export const CALL_TILE_Z = 160

/** The call expanded over K2 (Voice/CallExpanded): its scrim, and its frame
 *  one above. Over everything in the window, Settings and modals included,
 *  since it is what the person is looking at while it's open; below toasts
 *  (9999), so a call notice still shows. */
export const CALL_EXPANDED_Z = 9000

/** A Home DM call's ring cards (HomeChat/HomeChatCallControls): someone is
 *  calling you, so over everything in the window (Settings, Zen, focus
 *  mode, modals, an expanded call); below toasts (9999). */
export const CALL_RING_Z = 9500

/** The app's dialog layer: every `DialogScrim` and `DialogFrame` without a
 *  z-index of its own (ui/Dialog.tsx), so a dialog opens over Settings
 *  (200), the profile panel (99997) and every page. Context menus and a few
 *  pickers also sit at the frame's layer. */
export const DIALOG_SCRIM_Z = 99998
export const DIALOG_FRAME_Z = 99999

/** A dialog at work that can't be closed (a clone, a merge): the pages' own
 *  layer, and drawn before them in App, so a page opened meanwhile covers it
 *  and nobody is kept out of the app. It stays there with its result, for when
 *  they come back. */
export const WORKING_DIALOG_Z = 50

/** A guided tour's dim, hole and ring (components/Tour/TourLayer): above
 *  everything else in the window but the "Confirm it's you" sheet, so a step can circle a control inside
 *  Help's dialog (99999), a ContextMenu (99998/99999) or the profile panel
 *  (99997). That puts it above toasts (9999) too. A press inside the hole
 *  reaches what is under it. */
export const TOUR_DIM_Z = 100000

/** A guided tour's callout, one above its dim. */
export const TOUR_CALLOUT_Z = 100001

/** The "Confirm it's you" sheet (PresenceConfirm/PresenceConfirmHost) for
 *  turning an agent's switches on. It is raised from inside other layers:
 *  Settings (200), Create an agent and every other DialogFrame (99999), the
 *  profile panel (99997). At 70 it opened hidden behind them, and the next
 *  click (on the scrim in front of it) cancelled it, so a remote owner could
 *  never turn a switch on (0.47.3). It answers the write waiting under it,
 *  so it goes above the whole dialog layer: above DIALOG_FRAME_Z, toasts
 *  (9999) and calls (9000/9500), and above a guided tour's dim and callout
 *  too (a tour step can circle a switch whose press raises it, and a sheet
 *  under the dim could not be answered). Only the file-drag ghost (999999,
 *  no pointer events, only during a drag) is higher. */
export const PRESENCE_CONFIRM_Z = TOUR_CALLOUT_Z + 1
