import { K2App, type K2Config } from './client.ts';
export { GUEST_COOKIES, K2App, LEGACY_COOKIES_UNTIL, legacyCookiesOpen, type AppGuestMustChange, type K2Actor, type K2Auth, type K2Config, type RequestLike, type SubscribeOptions } from './client.ts';
export type { AccessChange, OnAccessChangedOptions, OnGuestAccessChangedOptions } from './access.ts';
export type { ActivityState, Turn, WatchActivityOptions, WatchActivityTarget } from './activity.ts';
export { coerceTurn, describe as describeTurn, reduceTurn } from '../../activity/src/core.ts';
export type { AppKeyOk, AppKeyRoomsSet, AppKeyUser, AppKeyUserCreated, AppKeyUsers, AppKeyWhoami } from './client.ts';
export { K2Error, fromResponse } from './errors.ts';
export * from './generated/verbs.ts';
export { qrSvg, type QrSvgOptions } from './pairing.ts';
export { chatConversation, chatPushFrom, CHAT_ANDROID_CHANNEL, CHAT_CONVERSATION_PREFIX, type ChatPush, type ChatPushReason } from './push.ts';
export { backoffMs, downloadLink, missingParts, uploadToDoor, MAX_PART, TransferError, type DoorUploadDone, type DoorUploadStatus, type UploadToDoorOptions, } from './transfer.ts';
export { beginSignIn, clearSignInCookie, pkce, verifierFromCookieHeader, SIGN_IN_COOKIE, type BeginOptions, type Pkce, type SignInStart } from './auth.ts';
export { applyChannelOps, channelOp, setAllChannels, CHANNEL_OPS_PER_CALL, CHANNELS_PER_PERSON, MEMBER_CHANNELS_PER_CALL, type ChannelRef, type ChatChannelsActor, type ChatSpaceOptions, type EnsureOptions, } from './chat.ts';
/** Where a wall mounts the App pass (runtime §5.2). */
export declare const DEFAULT_PASS_FILE = "/run/k2/pass";
/** The App key's file name under K2_SECRETS_DIR (S45). */
export declare const APP_KEY_FILE = "K2_APP_KEY";
/**
 * A client from the App's environment:
 * - `K2_GATEWAY_URL` (else `http://$K2_HOST:$K2_PORT`): where K2 is;
 * - `K2_PASS_FILE` (else `/run/k2/pass` when it exists): the App pass,
 *   read again whenever K2 rotates it;
 * - `K2_APP_ID` (the service id logins name) and `K2_APP_NAME`;
 * - `$K2_SECRETS_DIR/K2_APP_KEY`, when granted: users and rooms.
 *
 * `extra` overrides any of them (and supplies fetch/WebSocket in tests).
 */
export declare function fromEnv(env?: Record<string, string | undefined>, extra?: Partial<K2Config>): K2App;
