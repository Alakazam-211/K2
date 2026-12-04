import { K2Error } from './errors.ts';
import { type AppAuthDoorStatus, type AppAuthSession, type AppCallVerb, type AppSubscribeVerb, type AppSurfaces, type AppVerbs, type AppGuestLogin } from './generated/verbs.ts';
import { type BeginOptions, type SignInStart } from './auth.ts';
import { type AccessChange, type OnAccessChangedOptions, type OnGuestAccessChangedOptions } from './access.ts';
import { type WebSocketCtor } from './socket.ts';
import { type ActivityState, type WatchActivityOptions, type WatchActivityTarget } from './activity.ts';
export interface K2Config {
    /** Where K2 is: K2_GATEWAY_URL (in a wall http://127.0.0.1:8730). */
    gatewayUrl: string;
    /** The App pass file (K2_PASS_FILE); null when this App has none. */
    passFile?: string | null;
    /** This App's service id (K2_APP_ID): logins name it. */
    appId?: string | null;
    /** This App's slug (K2_APP_NAME). */
    appName?: string | null;
    /** The App key file ($K2_SECRETS_DIR/K2_APP_KEY); null when not granted. */
    appKeyFile?: string | null;
    fetch?: typeof fetch;
    WebSocket?: WebSocketCtor;
}
/** `k2.auth`: the sign-in door's server half (K2 0.46.9; see auth.ts). */
export interface K2Auth {
    /** One sign-in attempt: a fresh PKCE pair, and a Set-Cookie value keeping the verifier. Give the page only `challenge`. */
    begin(opts?: BeginOptions): SignInStart;
    /** The verifier `begin`'s cookie holds on this request, or null. */
    verifierFrom(req: RequestLike, cookie?: string): string | null;
    /** A Set-Cookie value that removes `begin`'s cookie. */
    clearCookie(cookie?: string): string;
    /**
     * Swap the door's one-time code for the person's pass: through your link
     * with the App pass, else with the App key (`/v1/apps/<id>/auth/exchange`,
     * scope signin or users). `device` asks for a device sign-in (a refresh
     * token too, when the App's "Stay signed in" is on). Fails `bad_code` for
     * a code that is used, expired, another App's, or whose verifier differs.
     */
    exchange(args: {
        code: string;
        verifier: string;
        device?: {
            id: string;
            name?: string;
        };
    }): Promise<AppAuthSession>;
    /**
     * Whether K2 answers `/.k2/auth/*` for this App now (`on`), and on which of
     * its public hosts (`hosts[].door`): read it before your page posts a
     * password to the door (K2 0.46.11; the App pass on your link). Your own
     * App only, never a guest's call.
     */
    doorStatus(): Promise<AppAuthDoorStatus>;
}
/**
 * A login whose password someone else set (K2 0.46.6: the owner, an
 * admin, an agent, an App key, or K2 generated it): no pass and no
 * session. Send the person's browser to `changeUrl` (from a fetch-based
 * login, hand it to your page and set `location.href`). With no
 * `changeUrl`, your own form posts `{token: changeToken, password}` to
 * `POST /cli/skin/password/reset` through your link. They choose a new
 * password (it must differ from the temporary one: else 400
 * `password_unchanged`, and the token still works), then sign in with it.
 * The change token works once, for 15 minutes; signing in again with the
 * temporary password gets a new one. Never log it. A person's own
 * password (a reset link, password.change) never asks for this.
 */
export interface AppGuestMustChange {
    ok: false;
    mustChangePassword: true;
    /** One-time token (`k2chg_…`) for `POST /cli/skin/password/reset` `{token, password}`. */
    changeToken: string;
    /** The App's own set-password page (`k2 app login settings <app> --set-password-url`), else K2's on the box's front door (the box login, or an App with a URL of its own), with the token in the `#fragment`; null when there is neither. */
    changeUrl: string | null;
    /** Where your own form posts `{token: changeToken, password}` (`/cli/skin/password/reset`; K2 0.46.15 and older sent the set-password page path here). */
    changePath: string;
    /** When the change token ends, seconds since the epoch. */
    changeExpiresAt: number;
    username: string;
    app: string;
}
/** `subscribe`'s options (0.46.5). */
export interface SubscribeOptions {
    /** The socket is open (first time and after every reconnect): catch up
     *  here, after the gap, never on the close-time `resync` error. */
    onOpen?: () => void;
}
/** The surfaces plus `call` / `subscribe` by name, bound to one actor. */
export interface K2Actor extends Omit<AppSurfaces, 'thread' | 'me'> {
    /** Who this pass is, plus `onAccessChanged` (0.46.8): what this person may do,
     *  kept right with no sign-out and no refresh. `cb` runs after every open, the
     *  first included, and after each change, always with a fresh `me.get`. `ended`
     *  means the pass is dead: sign the person in again. */
    readonly me: AppSurfaces['me'] & {
        onAccessChanged(cb: (change: AccessChange) => void, opts?: OnAccessChangedOptions): () => void;
        /** `k2.asApp()` only: one socket for all of this App's guests. `cb` names a
         *  guest whose access changed or whose session ended: read `me.get` with that
         *  guest's pass. Read again for everyone you show in `opts.onOpen`. */
        onGuestAccessChanged(cb: (guest: {
            principalId: string;
        }) => void, opts?: OnGuestAccessChangedOptions): () => void;
    };
    /** Every Thread verb, plus `watchActivity` (0.46.5): the live Thread
     *  turn of one agent (`{addr}`) or of rooms (`{rooms}`), kept right
     *  (snapshot on every open, frames, resets, a 60 s self-check). */
    readonly thread: AppSurfaces['thread'] & {
        watchActivity(target: WatchActivityTarget, cb: (states: Map<string, ActivityState>) => void, opts?: WatchActivityOptions): () => void;
    };
    call<V extends AppCallVerb>(verb: V, args?: AppVerbs[V]['args']): Promise<AppVerbs[V]['value']>;
    subscribe<V extends AppSubscribeVerb>(verb: V, args: AppVerbs[V]['args'], onFrame: (frame: AppVerbs[V]['value']) => void, onError?: (error: K2Error) => void, opts?: SubscribeOptions): () => void;
}
/** Something with request headers (Node's IncomingMessage, a Fetch Request). */
export interface RequestLike {
    headers: Record<string, string | string[] | undefined> | {
        get(name: string): string | null;
    };
}
/**
 * K2's App session cookie names, in the order `guestFrom` reads them: the
 * host-only `__Host-` name K2 sets over https (0.47.0), then the name it
 * had before, read only until LEGACY_COOKIES_UNTIL (legacyCookiesOpen).
 */
export declare const GUEST_COOKIES: readonly string[];
/**
 * When the pre-0.47.0 cookie name stops counting: K2's cookie window
 * (the daemon carries the same date). After it, only `__Host-` is read.
 */
export declare const LEGACY_COOKIES_UNTIL = "2027-02-01T00:00:00Z";
/** Whether the pre-0.47.0 cookie name still counts at `now` (ms). */
export declare function legacyCookiesOpen(now?: number): boolean;
export declare class K2App {
    readonly gatewayUrl: string;
    readonly appId: string | null;
    readonly appName: string | null;
    private readonly passFile;
    private readonly keyFile;
    private readonly fetchImpl;
    private readonly WebSocketImpl;
    private readonly guest;
    private readonly defaultActor;
    private readonly appActor;
    constructor(cfg: K2Config);
    private authApi;
    /** Calls as the App itself (its pass file). Written out on purpose. */
    asApp(): K2Actor;
    /** Calls as one guest (their session pass, from `login`). */
    asGuest(pass: string): K2Actor;
    /** Run `fn` with `pass` as the default actor for every call inside it. */
    withGuest<T>(pass: string, fn: () => T): T;
    /** The guest bound to the current call chain, if any. */
    currentGuest(): string | null;
    /**
     * The guest pass a request carries: `Authorization: Bearer k2skn_…`, or
     * the `cookie` named. Default: K2's App session cookie,
     * `__Host-k2_skin_session` (host-only, set over https), else (until
     * LEGACY_COOKIES_UNTIL) its name before 0.47.0, `k2_skin_session`.
     * Null when none.
     */
    guestFrom(req: RequestLike, cookie?: string): string | null;
    /**
     * Connect/Express-style middleware: the request's guest (guestFrom) is
     * the default actor for everything the handler calls.
     */
    middleware(cookie?: string): (req: RequestLike, res: unknown, next: (err?: unknown) => void) => void;
    /**
     * Log a guest in through this App (`guests.login`; `app` is this App's
     * id). Through a wall's link the App pass opens the door; the answer's
     * `pass` is the guest's session pass.
     */
    login(args: {
        username: string;
        password: string;
        clientIp?: string;
    }): Promise<AppGuestLogin | AppGuestMustChange>;
    readonly users: {
        list: () => Promise<AppKeyUsers>;
        create: (body: {
            username: string;
            email?: string;
            password?: string;
            rooms?: string[];
            role?: string;
        }) => Promise<AppKeyUserCreated>;
        setRooms: (body: {
            username: string;
            rooms: string[]; /** @deprecated Does nothing: a signed-in person gets the change at their next request. */
            applyTokens?: boolean;
        }) => Promise<AppKeyRoomsSet>;
        disable: (body: {
            username: string;
        }) => Promise<AppKeyOk>;
        enable: (body: {
            username: string;
        }) => Promise<AppKeyOk>;
        remove: (body: {
            username: string;
        }) => Promise<AppKeyOk>;
        unlock: (body: {
            username: string;
        }) => Promise<AppKeyOk>;
        passwordReset: (body: {
            username: string;
        }) => Promise<AppKeyOk>;
    };
    readonly rooms: {
        /** A user's rooms in this App ([] takes every room away). */
        set: (body: {
            username: string;
            rooms: string[]; /** @deprecated Does nothing: a signed-in person gets the change at their next request. */
            applyTokens?: boolean;
        }) => Promise<AppKeyRoomsSet>;
    };
    /** The App key's own view: this App, its scopes and ceiling. */
    keyWhoami(): Promise<AppKeyWhoami>;
    private appKey;
    private actor;
    private row;
    /** The pass a call presents, or null (a login on a --cmd service: no pass needed). */
    private passFor;
    private callAs;
    private subscribeAs;
}
export interface AppKeyUser {
    readonly username: string;
    readonly email: string | null;
    readonly fullName: string | null;
    readonly hasPassword: boolean;
    readonly enabled: boolean;
    readonly roleId: string | null;
    readonly rooms: string[];
    readonly roomHandles: string[];
    readonly app: string;
}
export interface AppKeyUsers {
    readonly app: string;
    readonly users: AppKeyUser[];
}
export interface AppKeyUserCreated {
    readonly ok: boolean;
    readonly user: AppKeyUser;
}
export interface AppKeyRoomsSet {
    readonly ok: boolean;
    readonly username: string;
    readonly app: string;
    readonly rooms: string[];
    readonly roomHandles: string[];
}
export interface AppKeyOk {
    readonly ok: boolean;
    readonly username: string;
    readonly [key: string]: unknown;
}
export interface AppKeyWhoami {
    readonly app: string;
    readonly keyId: string;
    readonly scopes: string[];
    readonly rooms: string[];
    readonly roomHandles: string[];
    readonly roleIds: string[];
}
export interface K2App extends Omit<AppSurfaces, 'thread' | 'auth'> {
    readonly thread: K2Actor['thread'];
    /** The sign-in door's server half: begin, verifierFrom, clearCookie, exchange (K2 0.46.9). */
    readonly auth: K2Auth;
}
