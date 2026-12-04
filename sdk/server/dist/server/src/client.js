// The server SDK's client (runtime S23, §5.2): one door, two actors.
//
// - Every call carries one pass. **The default actor is the guest of the
//   request you are serving** (`withGuest`, `middleware`); a call with no
//   guest bound fails `guest_required`. Acting as the App is written out:
//   `k2.asApp()`. `k2.asGuest(pass)` names a guest explicitly. Three verbs
//   always go with the App pass, whoever the actor is: `guests.login`,
//   `auth.exchange` and `guests.refresh` (its refresh token is the
//   credential; the device's old pass has usually ended).
// - The App pass is a file K2 rotates; it is read again when it changes
//   and once more (with one retry of the call) when K2 answers
//   `pass_invalid`.
// - Answers are projected onto the catalog's closed shapes (`wire.ts`).
// - Users and rooms of this App go through the App key on
//   `/v1/apps/<K2_APP_ID>/…` (S45), not a pass.
// - RS-A15 (0.46.1): with the owner's `guests-rooms` grant, the App's own
//   pass reads and sets its guests' rooms through the catalog rows:
//   `k2.asApp().guests.rooms({username})` and
//   `k2.asApp().guests.setRooms({username, rooms})` (no App key, no owner
//   token).
import { AsyncLocalStorage } from 'node:async_hooks';
import { K2Error, fromResponse } from "./errors.js";
import { APP_VERBS } from "./generated/verbs.js";
import { beginSignIn, clearSignInCookie, verifierFromCookieHeader, SIGN_IN_COOKIE } from "./auth.js";
import { SecretFile } from "./pass.js";
import { watchAccess, watchGuestAccess } from "./access.js";
import { openSocket } from "./socket.js";
import { watchThreadActivity } from "./activity.js";
import { buildRequest, project } from "./wire.js";
/** The verbs a call needs no pass's identity for, beyond reaching the link. */
const LOGIN_VERB = 'guests.login';
/** The sign-in door's code swap (K2 0.46.9): the App's own pass, like a login. */
const EXCHANGE_VERB = 'auth.exchange';
/**
 * A device's refresh (K2 0.46.11): the refresh token in the body is the
 * credential; the link still wants a pass, and the device's old pass has
 * usually ended, so it goes with the App's own pass, like a login, whoever
 * the default actor is. It names this App (K2_APP_ID); on the link K2 uses
 * the link's App anyway.
 */
const REFRESH_VERB = 'guests.refresh';
/** Whether the sign-in door is on for this App (K2 0.46.11): the App's own pass. */
const DOOR_STATUS_VERB = 'auth.doorStatus';
/** The verbs that always present the App pass (or none, with no pass file). */
const APP_PASS_VERBS = new Set([LOGIN_VERB, EXCHANGE_VERB, REFRESH_VERB]);
/** The must-change answer inside a `password_change_required` refusal, or
 *  null for any other error. A malformed one is rethrown (never a login). */
function mustChangeOf(e) {
    if (!(e instanceof K2Error) || e.code !== 'password_change_required')
        return null;
    const b = e.body;
    if (typeof b !== 'object' || b === null)
        throw e;
    const v = b;
    const tok = v.changeToken;
    if (v.mustChangePassword !== true || typeof tok !== 'string' || !/^k2chg_[0-9a-f]+$/.test(tok))
        throw e;
    return {
        ok: false,
        mustChangePassword: true,
        changeToken: tok,
        changeUrl: typeof v.changeUrl === 'string' ? v.changeUrl : null,
        changePath: typeof v.changePath === 'string' && v.changePath !== '/cli/skin/password/set' ? v.changePath : '/cli/skin/password/reset',
        changeExpiresAt: typeof v.changeExpiresAt === 'number' ? v.changeExpiresAt : 0,
        username: typeof v.username === 'string' ? v.username : '',
        app: typeof v.app === 'string' ? v.app : '',
    };
}
function isGuestPass(p) {
    return /^k2skn_[A-Za-z0-9._-]+$/.test(p);
}
function header(req, name) {
    const h = req.headers;
    if (typeof h.get === 'function')
        return h.get(name);
    const v = h[name.toLowerCase()];
    return Array.isArray(v) ? (v[0] ?? null) : (v ?? null);
}
/**
 * K2's App session cookie names, in the order `guestFrom` reads them: the
 * host-only `__Host-` name K2 sets over https (0.47.0), then the name it
 * had before, read only until LEGACY_COOKIES_UNTIL (legacyCookiesOpen).
 */
export const GUEST_COOKIES = ['__Host-k2_skin_session', 'k2_skin_session'];
/**
 * When the pre-0.47.0 cookie name stops counting: K2's cookie window
 * (the daemon carries the same date). After it, only `__Host-` is read.
 */
export const LEGACY_COOKIES_UNTIL = '2027-02-01T00:00:00Z';
/** Whether the pre-0.47.0 cookie name still counts at `now` (ms). */
export function legacyCookiesOpen(now = Date.now()) {
    return now < Date.parse(LEGACY_COOKIES_UNTIL);
}
export class K2App {
    gatewayUrl;
    appId;
    appName;
    passFile;
    keyFile;
    fetchImpl;
    WebSocketImpl;
    guest = new AsyncLocalStorage();
    defaultActor;
    appActor;
    constructor(cfg) {
        const url = cfg.gatewayUrl.replace(/\/+$/, '');
        if (!/^https?:\/\/[^/]+$/.test(url)) {
            throw new K2Error({ code: 'usage', hint: `gatewayUrl must be http://host:port, got ${JSON.stringify(cfg.gatewayUrl)}` });
        }
        this.gatewayUrl = url;
        this.appId = cfg.appId ?? null;
        this.appName = cfg.appName ?? null;
        this.passFile = cfg.passFile ? new SecretFile(cfg.passFile) : null;
        this.keyFile = cfg.appKeyFile ? new SecretFile(cfg.appKeyFile) : null;
        this.fetchImpl = cfg.fetch ?? fetch;
        this.WebSocketImpl = cfg.WebSocket ?? globalThis.WebSocket ?? null;
        this.defaultActor = this.actor({ kind: 'default' });
        this.appActor = this.actor({ kind: 'app' });
        Object.assign(this, surfacesOf(this.defaultActor), { thread: this.defaultActor.thread, auth: this.authApi() });
    }
    // ── the sign-in door (K2 0.46.9) ───────────────────────────────────
    authApi() {
        return {
            begin: (opts) => beginSignIn(opts),
            verifierFrom: (req, cookie = SIGN_IN_COOKIE) => verifierFromCookieHeader(header(req, 'cookie'), cookie),
            clearCookie: (cookie = SIGN_IN_COOKIE) => clearSignInCookie(cookie),
            exchange: async (args) => {
                if (this.passFile && this.passFile.exists())
                    return (await this.callAs({ kind: 'app' }, EXCHANGE_VERB, args));
                const raw = await this.appKey('POST', 'auth/exchange', args);
                const row = this.row(EXCHANGE_VERB);
                return project(row.response, raw, row.responseNames);
            },
            doorStatus: async () => (await this.callAs({ kind: 'app' }, DOOR_STATUS_VERB, undefined)),
        };
    }
    // ── actors ─────────────────────────────────────────────────────────
    /** Calls as the App itself (its pass file). Written out on purpose. */
    asApp() {
        return this.appActor;
    }
    /** Calls as one guest (their session pass, from `login`). */
    asGuest(pass) {
        if (!isGuestPass(pass))
            throw new K2Error({ code: 'usage', hint: 'asGuest takes a guest session pass (k2skn_…)' });
        return this.actor({ kind: 'guest', pass });
    }
    /** Run `fn` with `pass` as the default actor for every call inside it. */
    withGuest(pass, fn) {
        if (!isGuestPass(pass))
            throw new K2Error({ code: 'usage', hint: 'withGuest takes a guest session pass (k2skn_…)' });
        return this.guest.run(pass, fn);
    }
    /** The guest bound to the current call chain, if any. */
    currentGuest() {
        return this.guest.getStore() ?? null;
    }
    /**
     * The guest pass a request carries: `Authorization: Bearer k2skn_…`, or
     * the `cookie` named. Default: K2's App session cookie,
     * `__Host-k2_skin_session` (host-only, set over https), else (until
     * LEGACY_COOKIES_UNTIL) its name before 0.47.0, `k2_skin_session`.
     * Null when none.
     */
    guestFrom(req, cookie) {
        const auth = header(req, 'authorization');
        const bearer = auth && /^bearer\s+(\S+)$/i.exec(auth.trim());
        if (bearer && isGuestPass(bearer[1]))
            return bearer[1];
        const raw = header(req, 'cookie');
        if (!raw)
            return null;
        const jar = new Map();
        for (const part of raw.split(';')) {
            const [k, ...rest] = part.trim().split('=');
            const v = decodeURIComponent(rest.join('='));
            if (k && !jar.has(k) && isGuestPass(v))
                jar.set(k, v);
        }
        const names = cookie !== undefined ? [cookie] : legacyCookiesOpen() ? GUEST_COOKIES : GUEST_COOKIES.slice(0, 1);
        for (const name of names) {
            const v = jar.get(name);
            if (v)
                return v;
        }
        return null;
    }
    /**
     * Connect/Express-style middleware: the request's guest (guestFrom) is
     * the default actor for everything the handler calls.
     */
    middleware(cookie) {
        return (req, _res, next) => {
            const pass = this.guestFrom(req, cookie);
            if (pass)
                this.withGuest(pass, () => next());
            else
                next();
        };
    }
    // ── login ──────────────────────────────────────────────────────────
    /**
     * Log a guest in through this App (`guests.login`; `app` is this App's
     * id). Through a wall's link the App pass opens the door; the answer's
     * `pass` is the guest's session pass.
     */
    //
    // Must-change (K2 0.46.6, catalog v38): when someone else set this
    // person's password (the owner, an admin, an agent, an App key, or K2
    // generated it), the right password gets NO pass. The answer is then
    // {ok: false, mustChangePassword: true, changeToken, changeUrl, ...}
    // (AppGuestMustChange): send the person's browser to changeUrl, where
    // they choose a new password; then they sign in with it. Check
    // `'mustChangePassword' in s` before using `s.pass`.
    //
    // `clientIp` (K2 0.46.8): the visitor this login came from, from the
    // X-K2-Client-IP header K2 put on the request to your server. Sent on the
    // link, so one visitor's failed logins limit that visitor and not all of
    // your guests. Omit it when the request has no such header.
    async login(args) {
        const { clientIp, ...body } = args;
        const extra = clientIp ? { 'x-k2-client-ip': clientIp } : {};
        try {
            return (await this.callAs({ kind: 'default' }, LOGIN_VERB, body, extra));
        }
        catch (e) {
            const changed = mustChangeOf(e);
            if (changed)
                return changed;
            throw e;
        }
    }
    // ── users and rooms (the App key) ──────────────────────────────────
    users = {
        list: () => this.appKey('GET', 'users'),
        create: (body) => this.appKey('POST', 'users', body),
        setRooms: (body) => this.appKey('POST', 'users/rooms', body),
        disable: (body) => this.appKey('POST', 'users/disable', body),
        enable: (body) => this.appKey('POST', 'users/enable', body),
        remove: (body) => this.appKey('POST', 'users/remove', body),
        unlock: (body) => this.appKey('POST', 'users/unlock', body),
        passwordReset: (body) => this.appKey('POST', 'users/password-reset', body),
    };
    rooms = {
        /** A user's rooms in this App ([] takes every room away). */
        set: (body) => this.appKey('POST', 'users/rooms', body),
    };
    /** The App key's own view: this App, its scopes and ceiling. */
    keyWhoami() {
        return this.appKey('GET', 'whoami');
    }
    async appKey(method, verb, body) {
        const where = `app key ${verb}`;
        if (!this.keyFile || !this.keyFile.exists()) {
            throw new K2Error({ code: 'no_app_key', hint: 'no App key: the owner runs k2 app key mint <app> --scopes users,rooms (it arrives as $K2_SECRETS_DIR/K2_APP_KEY)', verb: where });
        }
        if (!this.appId)
            throw new K2Error({ code: 'usage', hint: 'K2_APP_ID is not set: the App key opens /v1/apps/<K2_APP_ID>/… only', verb: where });
        const key = this.keyFile.read();
        const res = await this.fetchImpl(`${this.gatewayUrl}/v1/apps/${encodeURIComponent(this.appId)}/${verb}`, {
            method,
            headers: { authorization: `Bearer ${key}`, ...(method === 'POST' ? { 'content-type': 'application/json' } : {}) },
            body: method === 'POST' ? JSON.stringify(body ?? {}) : undefined,
        });
        const text = await res.text();
        if (!res.ok)
            throw fromResponse(where, res.status, text, res.headers.get('retry-after'));
        return JSON.parse(text);
    }
    // ── the transport ─────────────────────────────────────────────────
    actor(cred) {
        const a = {
            call: (verb, args) => this.callAs(cred, verb, args),
            subscribe: (verb, args, onFrame, onError, opts) => this.subscribeAs(cred, verb, args, onFrame, onError, opts),
        };
        const out = Object.assign(a, surfacesOf(a));
        // 0.46.5 activity SDK: the Thread turn, live and right (activity.ts).
        // A socket opened inside withGuest keeps that guest, like subscribe.
        const thread = out.thread;
        thread.watchActivity = (target, cb, opts) => {
            const bound = cred.kind === 'default' ? { kind: 'guest', pass: this.passFor(cred, 'thread.stream') } : cred;
            const b = this.actor(bound);
            return watchThreadActivity(b, target, cb, opts);
        };
        // 0.46.8 live access (access.ts). Same rule: a socket keeps its guest.
        const me = out.me;
        me.onAccessChanged = (cb, opts) => {
            const bound = cred.kind === 'default' ? { kind: 'guest', pass: this.passFor(cred, 'me.events') } : cred;
            return watchAccess(this.actor(bound), cb, opts);
        };
        me.onGuestAccessChanged = (cb, opts) => watchGuestAccess(a, cb, opts);
        return out;
    }
    row(verb) {
        const row = APP_VERBS[verb];
        if (!row)
            throw new K2Error({ code: 'unknown_verb', hint: `${verb} isn't an App verb (k2 study app-api lists them)`, verb });
        return row;
    }
    /** The pass a call presents, or null (a login on a --cmd service: no pass needed). */
    passFor(cred, verb) {
        if (APP_PASS_VERBS.has(verb)) {
            // A login (and a refresh) opens the link with the App's pass when it has one.
            return this.passFile && this.passFile.exists() ? this.passFile.read() : null;
        }
        if (cred.kind === 'guest')
            return cred.pass;
        if (cred.kind === 'default') {
            const g = this.guest.getStore();
            if (g)
                return g;
            throw new K2Error({
                code: 'guest_required',
                hint: `${verb}: no guest is bound to this call; serve the request inside k2.withGuest(pass, …) (or k2.middleware()), or write k2.asApp() to act as the App`,
                verb,
            });
        }
        if (!this.passFile || !this.passFile.exists()) {
            throw new K2Error({ code: 'no_app_pass', hint: `${verb}: this App has no pass file (K2_PASS_FILE); asApp works inside a wall`, verb });
        }
        return this.passFile.read();
    }
    async callAs(cred, verb, args, extraHeaders = {}) {
        const row = this.row(verb);
        if (!row.http)
            throw new K2Error({ code: 'usage', hint: `${verb} is a subscribe verb: use subscribe`, verb });
        if (row.door === 'helper')
            throw new K2Error({ code: 'not_on_link', hint: `${verb} is for a guest's own browser session, never a server`, verb });
        let callArgs = args;
        if ((verb === LOGIN_VERB || verb === REFRESH_VERB) && this.appId && (args?.app === undefined || args.app === ''))
            callArgs = { ...args, app: this.appId };
        const req = buildRequest(row.http, callArgs);
        const usesAppPass = APP_PASS_VERBS.has(verb) || cred.kind === 'app';
        for (let attempt = 0;; attempt++) {
            const pass = this.passFor(cred, verb);
            const headers = { ...extraHeaders };
            if (pass)
                headers.authorization = `Bearer ${pass}`;
            if (req.body !== null)
                headers['content-type'] = 'application/json';
            const res = await this.fetchImpl(`${this.gatewayUrl}${req.pathAndQuery}`, { method: req.method, headers, body: req.body ?? undefined });
            const text = await res.text();
            if (res.ok) {
                const v = text ? JSON.parse(text) : null;
                return project(row.response, v, row.responseNames);
            }
            const err = fromResponse(verb, res.status, text, res.headers.get('retry-after'));
            // The App pass rotated under us: read the file again, once.
            if (attempt === 0 && usesAppPass && err.code === 'pass_invalid' && this.passFile)
                continue;
            throw err;
        }
    }
    subscribeAs(cred, verb, args, onFrame, onError, opts) {
        const row = this.row(verb);
        const sock = row.socket;
        if (!sock)
            throw new K2Error({ code: 'usage', hint: `${verb} is a call verb: use call`, verb });
        const WS = this.WebSocketImpl;
        if (!WS)
            throw new K2Error({ code: 'verb_unavailable', hint: 'no WebSocket in this runtime (Node 22+ has one)', verb });
        const value = args?.[sock.param];
        if (typeof value !== 'string' || !value)
            throw new K2Error({ code: 'usage', hint: `${verb} needs args.${sock.param}`, verb });
        // Resolve the actor now: a socket opened inside withGuest keeps that guest.
        const bound = cred.kind === 'default' ? { kind: 'guest', pass: this.passFor(cred, verb) } : cred;
        return openSocket({
            verb,
            row,
            WebSocket: WS,
            url: () => {
                const pass = this.passFor(bound, verb);
                const q = new URLSearchParams({ [sock.param]: value });
                // Fixed opt-ins the row names (0.46.3: `ear=1`, the guest ear on
                // the Thread sockets).
                for (const [k, v] of Object.entries(sock.query ?? {}))
                    q.set(k, v);
                if (pass)
                    q.set('token', pass);
                return `${this.gatewayUrl.replace(/^http/, 'ws')}${sock.path}?${q.toString()}`;
            },
            onFrame,
            onOpen: opts?.onOpen,
            checkPass: () => this.callAs(bound, 'me.get', undefined),
            onError: onError ??
                ((e) => {
                    console.warn(`[k2] ${e.message}`);
                }),
        });
    }
}
/** One object per surface, each action calling `a.call` / `a.subscribe`. */
function surfacesOf(a) {
    const out = {};
    for (const [verb, row] of Object.entries(APP_VERBS)) {
        if (row.door === 'helper')
            continue;
        const [surface, action] = verb.split('.');
        const s = (out[surface] ??= {});
        s[action] =
            row.kind === 'subscribe'
                ? (args, onFrame, onError) => a.subscribe(verb, args, onFrame, onError)
                : (args) => a.call(verb, args);
    }
    return out;
}
