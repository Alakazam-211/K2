/**
 * Tiny edge loader for the hosted web client (PRD §2.2).
 *
 * 1. Optional ?v=<ver> override (same validation as boot-status).
 * 2. Else GET /boot-status → webClientVersion || version.
 * 3. Validate semver-ish (block path injection / "..").
 * 4. Optional support-floor check.
 * 5. HEAD /app/<ver>/index.html → navigate, or "build not found".
 * 6. Timeout/network fail → friendly "server unreachable" (no hung spinner).
 *
 * Browser: auto-boots on DOMContentLoaded.
 * Node/bun tests: module.exports the pure helpers.
 */
(function (root) {
  'use strict';

  /** Reject empty, path-ish, and non-semver-ish tokens. Allows pre/build (+ - .). */
  var VERSION_RE = /^\d+\.\d+\.\d+([a-zA-Z0-9.+-]*)?$/;

  /**
   * Oldest web bundle we will load. Daemons below this get
   * "update your server" rather than a known-vulnerable old SPA.
   * Keep in lockstep with ConnectionGate floor when that is published.
   */
  var MIN_SUPPORT_VERSION = '0.40.0';

  var BOOT_TIMEOUT_MS = 8000;
  var HEAD_TIMEOUT_MS = 5000;

  function isValidVersion(v) {
    if (typeof v !== 'string') return false;
    var s = v.trim();
    if (!s) return false;
    // Explicit path-injection guards (regex already blocks most).
    if (s.indexOf('..') !== -1) return false;
    if (s.indexOf('/') !== -1 || s.indexOf('\\') !== -1) return false;
    if (s.indexOf('%') !== -1) return false;
    return VERSION_RE.test(s);
  }

  /** Parse "1.2.3-pre.1+build" → { major, minor, patch, pre } or null. */
  function parseSemver(v) {
    if (!isValidVersion(v)) return null;
    var m = String(v).trim().match(/^(\d+)\.(\d+)\.(\d+)(.*)$/);
    if (!m) return null;
    return {
      major: +m[1],
      minor: +m[2],
      patch: +m[3],
      pre: m[4] || '',
    };
  }

  /**
   * Numeric core compare only (major.minor.patch).
   * Returns -1 / 0 / 1, or null if either side is invalid.
   * Prerelease suffix does not demote the core for the support floor
   * (0.40.0-rc.1 still clears a 0.40.0 floor numerically equal — floor
   * rejects only when core is strictly less).
   */
  function compareSemverCore(a, b) {
    var pa = parseSemver(a);
    var pb = parseSemver(b);
    if (!pa || !pb) return null;
    if (pa.major !== pb.major) return pa.major < pb.major ? -1 : 1;
    if (pa.minor !== pb.minor) return pa.minor < pb.minor ? -1 : 1;
    if (pa.patch !== pb.patch) return pa.patch < pb.patch ? -1 : 1;
    return 0;
  }

  function isAtLeast(version, floor) {
    var c = compareSemverCore(version, floor);
    return c !== null && c >= 0;
  }

  /** Prefer webClientVersion when present and non-empty; else version. */
  function pickVersionField(status) {
    if (!status || typeof status !== 'object') return null;
    var w = status.webClientVersion;
    if (typeof w === 'string' && w.trim()) return w.trim();
    var v = status.version;
    if (typeof v === 'string' && v.trim()) return v.trim();
    return null;
  }

  function setStatus(kind, title, detail, hint) {
    if (typeof document === 'undefined') return;
    var el = document.getElementById('status');
    var titleEl = document.getElementById('title');
    var detailEl = document.getElementById('detail');
    var hintEl = document.getElementById('hint');
    var spin = document.getElementById('spin');
    if (!el || !titleEl || !detailEl) return;
    el.className = 'status ' + (kind || '');
    titleEl.textContent = title || '';
    detailEl.textContent = detail || '';
    if (spin) {
      if (kind === 'loading') spin.classList.remove('hidden');
      else spin.classList.add('hidden');
    }
    if (hintEl) {
      if (hint) {
        hintEl.textContent = hint;
        hintEl.classList.remove('hidden');
      } else {
        hintEl.textContent = '';
        hintEl.classList.add('hidden');
      }
    }
  }

  function showUnreachable(reason) {
    setStatus(
      'error',
      'Server unreachable',
      reason ||
        'Could not reach this K2 server. It may be offline, asleep, or the tunnel may be down.',
      'Retry when the box is up, or check the tunnel / daemon.',
    );
  }

  /** The server (or the edge in front of it) answered, with an HTTP error. */
  function showServerError(msg, hint) {
    setStatus(
      'error',
      'Server error',
      msg || 'The server answered with an error.',
      hint || 'Try again in a minute.',
    );
  }

  var HTTP_LABELS = {
    400: 'Bad Request',
    401: 'Unauthorized',
    403: 'Forbidden',
    404: 'Not Found',
    429: 'Too Many Requests',
    500: 'Internal Server Error',
    502: 'Bad Gateway',
    503: 'Service Unavailable',
    504: 'Gateway Timeout',
  };

  /** A plain next step for an HTTP status from /boot-status. */
  function httpHint(status) {
    if (status === 502 || status === 503 || status === 504) {
      return 'The address answered, but the server behind it did not: it may be restarting, offline, or its tunnel may be down. Try again in a minute.';
    }
    if (status === 404) {
      return 'This address answered but has no server behind it. Check the address.';
    }
    if (status === 401 || status === 403) {
      return 'The server refused to say which client it needs. Reload; if it keeps happening, ask the server’s owner.';
    }
    if (status === 429) {
      return 'Too many requests from here just now. Wait a minute, then reload.';
    }
    if (status >= 500) {
      return 'The server had a problem answering. Try again in a minute; if it keeps happening, the server’s owner can check its log.';
    }
    return 'Reload the page; if it keeps happening, ask the server’s owner.';
  }

  /**
   * Turn a /boot-status fetch failure into the loader's error: an HTTP
   * error status is the server answering (`boot_http`, with the status and
   * a plain hint); a body that isn't JSON is `boot_parse`; a timeout or a
   * failed connection is `boot_network` (the only "Network error").
   */
  function bootFailure(e) {
    var err;
    if (e && e.code === 'http' && typeof e.status === 'number') {
      var label = HTTP_LABELS[e.status];
      err = new Error(
        'The server answered ' + e.status + (label ? ' ' + label : '') + ' for /boot-status.',
      );
      err.code = 'boot_http';
      err.status = e.status;
      err.hint = httpHint(e.status);
    } else if (e && e.name === 'SyntaxError') {
      err = new Error('The server answered /boot-status, but not with JSON.');
      err.code = 'boot_parse';
    } else if (e && (e.name === 'TimeoutError' || e.name === 'AbortError')) {
      err = new Error('Timed out waiting for /boot-status.');
      err.code = 'boot_network';
    } else {
      err = new Error('Network error reaching /boot-status.');
      err.code = 'boot_network';
    }
    err.cause = e;
    return err;
  }

  function showBadVersion(msg) {
    setStatus(
      'error',
      'Update your server',
      msg || 'This server advertised an unsupported or invalid client version.',
      'Upgrade the K2 daemon, then reload.',
    );
  }

  function showBuildMissing(ver) {
    setStatus(
      'error',
      'Build not found',
      'No web client bundle is available for version ' + ver + '.',
      'Publish app/' + ver + '/ to the edge, or update the daemon to a published version.',
    );
  }

  function showMalformed(msg) {
    setStatus(
      'error',
      'Invalid version',
      msg || 'The server returned an empty or malformed version string.',
      'Support can force a bundle with ?v=x.y.z on this URL.',
    );
  }

  function queryOverride() {
    if (typeof location === 'undefined') return null;
    try {
      var params = new URLSearchParams(location.search || '');
      var v = params.get('v');
      return v && v.trim() ? v.trim() : null;
    } catch (_) {
      return null;
    }
  }

  function fetchBootStatus(timeoutMs) {
    var ms = timeoutMs == null ? BOOT_TIMEOUT_MS : timeoutMs;
    return fetch('/boot-status', {
      method: 'GET',
      credentials: 'same-origin',
      cache: 'no-store',
      signal: AbortSignal.timeout(ms),
    }).then(function (res) {
      if (!res.ok) {
        var err = new Error('boot-status HTTP ' + res.status);
        err.code = 'http';
        err.status = res.status;
        throw err;
      }
      return res.json();
    });
  }

  /** The client↔daemon contract this web client speaks (boot_status PROTOCOL). */
  var CLIENT_PROTOCOL = 1;

  /** A 0.46.3+ daemon answering a stranger in ghost mode (no version). */
  function isPublicView(status) {
    return !!status && typeof status === 'object' && status.view === 'public';
  }

  /**
   * PRD boot-status-ghost §3.1: pick the sign-in shell's bundle from
   * `/app/current.json` ({version, protocol}) for a public-view server.
   * The bundle's protocol must be inside the server's
   * [protocolMin, protocol] range. Returns {ok, version} or
   * {ok:false, reason, message}.
   */
  function pickPointerVersion(status, pointer) {
    if (!pointer || typeof pointer !== 'object' || typeof pointer.version !== 'string') {
      return { ok: false, reason: 'boot_parse', message: 'No published web client to sign in with.' };
    }
    var max = typeof status.protocol === 'number' ? status.protocol : CLIENT_PROTOCOL;
    var min = typeof status.protocolMin === 'number' ? status.protocolMin : 1;
    var p = typeof pointer.protocol === 'number' ? pointer.protocol : CLIENT_PROTOCOL;
    if (p < min || p > max) {
      return {
        ok: false,
        reason: 'below_floor',
        message:
          'This server needs a ' + (p < min ? 'newer' : 'older') + ' K2 web client (server speaks ' +
          min + '–' + max + ', the published client speaks ' + p + ').',
      };
    }
    return { ok: true, version: pointer.version.trim() };
  }

  function fetchCurrentPointer(timeoutMs) {
    var ms = timeoutMs == null ? BOOT_TIMEOUT_MS : timeoutMs;
    return fetch('/app/current.json', {
      method: 'GET',
      cache: 'no-store',
      signal: AbortSignal.timeout(ms),
    }).then(function (res) {
      if (!res.ok) {
        var err = new Error('No published web client found (/app/current.json HTTP ' + res.status + ').');
        err.code = 'boot_parse';
        throw err;
      }
      return res.json();
    });
  }

  function headBundle(version, timeoutMs) {
    var ms = timeoutMs == null ? HEAD_TIMEOUT_MS : timeoutMs;
    var url = '/app/' + encodeURIComponent(version) + '/index.html';
    return fetch(url, {
      method: 'HEAD',
      credentials: 'same-origin',
      cache: 'no-store',
      signal: AbortSignal.timeout(ms),
    }).then(function (res) {
      // Some static servers omit HEAD; fall back to GET range-less if 405/501.
      if (res.status === 405 || res.status === 501) {
        return fetch(url, {
          method: 'GET',
          credentials: 'same-origin',
          cache: 'no-store',
          signal: AbortSignal.timeout(ms),
        });
      }
      return res;
    });
  }

  /**
   * The query (minus the launcher's own `v`) and hash to carry onto the
   * bundle, so a page sent here (a bundle moving itself onto the server's
   * version, or the edge's 302 for an old `/app/<ver>/` link) keeps its
   * route.
   */
  function carriedSuffix(search, hash) {
    var rest = '';
    try {
      var params = new URLSearchParams(search || '');
      params.delete('v');
      rest = params.toString();
    } catch (_) {
      rest = '';
    }
    return (rest ? '?' + rest : '') + (hash && hash !== '#' ? hash : '');
  }

  function navigateToApp(version) {
    // Land on index.html explicitly. Edge R2 is exact-key (no directory
    // index): `/app/<ver>/` 404s even when `/app/<ver>/index.html` exists.
    // Built assets use absolute `/app/<ver>/assets/...` paths (Vite base),
    // so index.html is safe and correct.
    var target = '/app/' + encodeURIComponent(version) + '/index.html';
    if (typeof location !== 'undefined') {
      target += carriedSuffix(location.search, location.hash);
      location.replace(target);
    }
    return target;
  }

  /**
   * Validate a candidate version string against regex + support floor.
   * @returns {{ ok: true, version: string } | { ok: false, reason: 'malformed'|'below_floor', message: string }}
   */
  function acceptVersion(raw) {
    if (raw == null || (typeof raw === 'string' && !raw.trim())) {
      return {
        ok: false,
        reason: 'malformed',
        message: 'Version is empty.',
      };
    }
    var v = String(raw).trim();
    if (!isValidVersion(v)) {
      return {
        ok: false,
        reason: 'malformed',
        message: 'Version "' + v + '" is not a valid client version.',
      };
    }
    if (!isAtLeast(v, MIN_SUPPORT_VERSION)) {
      return {
        ok: false,
        reason: 'below_floor',
        message:
          'Version ' +
          v +
          ' is below the minimum supported client (' +
          MIN_SUPPORT_VERSION +
          ').',
      };
    }
    return { ok: true, version: v };
  }

  /**
   * Resolve the SPA version: ?v= override wins; else boot-status.
   * Does not navigate — returns the accepted version string or throws
   * an Error with .code in: override_bad | boot_network | boot_http |
   * boot_parse | malformed | below_floor.
   */
  function resolveVersion(opts) {
    opts = opts || {};
    var override =
      opts.override !== undefined ? opts.override : queryOverride();

    if (override != null && override !== '') {
      var ov = acceptVersion(override);
      if (!ov.ok) {
        var oerr = new Error(ov.message);
        oerr.code = ov.reason === 'below_floor' ? 'below_floor' : 'override_bad';
        return Promise.reject(oerr);
      }
      return Promise.resolve(ov.version);
    }

    var timeout = opts.bootTimeoutMs != null ? opts.bootTimeoutMs : BOOT_TIMEOUT_MS;
    return fetchBootStatus(timeout)
      .catch(function (e) {
        throw bootFailure(e);
      })
      .then(function (status) {
        var picked = pickVersionField(status);
        if (picked == null && isPublicView(status)) {
          // PRD boot-status-ghost §3.1: the server hides its version from
          // a signed-out browser. Load the newest published bundle as the
          // sign-in shell; once signed in the SPA reloads onto the
          // server's own version (?v=).
          var fetchPointer = opts.fetchCurrentPointer || fetchCurrentPointer;
          return fetchPointer(timeout).then(function (pointer) {
            var fromPointer = pickPointerVersion(status, pointer);
            if (!fromPointer.ok) {
              var qerr = new Error(fromPointer.message);
              qerr.code = fromPointer.reason;
              throw qerr;
            }
            var pacc = acceptVersion(fromPointer.version);
            if (!pacc.ok) {
              var paerr = new Error(pacc.message);
              paerr.code = pacc.reason === 'below_floor' ? 'below_floor' : 'malformed';
              throw paerr;
            }
            return pacc.version;
          });
        }
        if (picked == null) {
          var perr = new Error(
            'boot-status had no usable version or webClientVersion field.',
          );
          perr.code = 'boot_parse';
          throw perr;
        }
        var acc = acceptVersion(picked);
        if (!acc.ok) {
          var aerr = new Error(acc.message);
          aerr.code = acc.reason === 'below_floor' ? 'below_floor' : 'malformed';
          throw aerr;
        }
        return acc.version;
      });
  }

  /**
   * Full boot path for the browser.
   */
  function applyPageTitle() {
    try {
      if (typeof document === 'undefined' || typeof location === 'undefined') return;
      var h = String(location.hostname || '').toLowerCase();
      if (!h || /^\d+\.\d+\.\d+\.\d+$/.test(h)) return;
      var sub = h.split('.')[0];
      if (sub) document.title = sub + ' | K2';
    } catch (_e) {
      /* ignore */
    }
  }

  function boot(opts) {
    opts = opts || {};
    applyPageTitle();
    setStatus('loading', 'Connecting…', 'Looking up your server version.');

    return resolveVersion(opts)
      .then(function (version) {
        setStatus(
          'loading',
          'Loading client…',
          'Starting web client ' + version + '.',
        );
        return headBundle(version, opts.headTimeoutMs)
          .then(function (res) {
            if (!res.ok) {
              var err = new Error('Bundle missing for ' + version);
              err.code = 'build_missing';
              err.version = version;
              err.status = res.status;
              throw err;
            }
            navigateToApp(version);
            return version;
          })
          .catch(function (e) {
            if (e && e.code === 'build_missing') throw e;
            // HEAD network failure is ambiguous (edge down vs missing).
            // Still try navigate — if the bundle is there, SPA loads;
            // if not, user sees edge 404. Prefer explicit missing when
            // we got an HTTP error above.
            if (e && (e.name === 'TimeoutError' || e.name === 'AbortError' || e.name === 'TypeError')) {
              // Soft-fail HEAD: proceed to navigate; SPA load will fail visibly if missing.
              navigateToApp(version);
              return version;
            }
            throw e;
          });
      })
      .catch(function (e) {
        var code = (e && e.code) || '';
        if (code === 'boot_http') {
          showServerError(e.message, e.hint);
        } else if (code === 'boot_network') {
          showUnreachable(e.message);
        } else if (code === 'below_floor') {
          showBadVersion(e.message);
        } else if (code === 'build_missing') {
          showBuildMissing(e.version || '?');
        } else if (
          code === 'malformed' ||
          code === 'override_bad' ||
          code === 'boot_parse'
        ) {
          showMalformed(e.message);
        } else {
          showUnreachable(
            (e && e.message) || 'Could not start the web client.',
          );
        }
        return null;
      });
  }

  var api = {
    VERSION_RE: VERSION_RE,
    MIN_SUPPORT_VERSION: MIN_SUPPORT_VERSION,
    isValidVersion: isValidVersion,
    parseSemver: parseSemver,
    compareSemverCore: compareSemverCore,
    isAtLeast: isAtLeast,
    pickVersionField: pickVersionField,
    acceptVersion: acceptVersion,
    isPublicView: isPublicView,
    pickPointerVersion: pickPointerVersion,
    resolveVersion: resolveVersion,
    bootFailure: bootFailure,
    navigateToApp: navigateToApp,
    carriedSuffix: carriedSuffix,
    boot: boot,
    setStatus: setStatus,
  };

  // CommonJS for node/bun unit tests.
  if (typeof module !== 'undefined' && module.exports) {
    module.exports = api;
  }

  // Browser global + auto-boot.
  if (typeof window !== 'undefined') {
    root.K2Loader = api;
    if (document.readyState === 'loading') {
      document.addEventListener('DOMContentLoaded', function () {
        api.boot();
      });
    } else {
      api.boot();
    }
  }
})(typeof globalThis !== 'undefined' ? globalThis : this);
