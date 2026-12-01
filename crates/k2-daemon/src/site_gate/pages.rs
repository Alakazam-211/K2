//! K2's own answers on a gated site (`/_k2/site/…` and the refusals). They
//! load nothing from the site or anywhere else, and end the connection, so
//! the next request starts over at the gate.
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::cli_name;

/// One K2 answer. `dev` marks a dev site's answers (DM-4); `head` drops the
/// body of a `HEAD`.
pub struct Page<'a> {
    pub status: &'a str,
    pub dev: bool,
    pub head: bool,
    /// Complete `\r\n` header lines of this answer (cookies, `Location`, …).
    pub extra: String,
    pub html: String,
    /// The `Referrer-Policy` of this answer: [`NO_REFERRER`] except on the
    /// PIN form ([`FORM_REFERRER`]).
    pub referrer: &'static str,
}

/// Every K2 answer sends no `Referer` anywhere: a one-time link's code is in
/// the URL of the page it lands on.
pub const NO_REFERRER: &str = "no-referrer";
/// The PIN page's policy. Under `no-referrer` a browser POSTs the form with
/// `Origin: null`, which the PIN handler (rightly) refuses, so the PIN could
/// never be entered. `same-origin` keeps the real `Origin` on the form's
/// same-origin POST and still sends no `Referer` to any other origin; the
/// `303` after a right PIN is `no-referrer` again, so the site itself gets none.
pub const FORM_REFERRER: &str = "same-origin";

impl Page<'_> {
    pub fn bytes(&self) -> Vec<u8> {
        answer_bytes(self.status, "text/html; charset=utf-8", self.referrer, self.dev, &self.extra, &self.html, self.head)
    }
}

/// One answer's bytes: K2's headers with `content_type`, then `body`
/// (dropped for a `HEAD`).
fn answer_bytes(status: &str, content_type: &str, referrer: &str, dev: bool, extra: &str, body: &str, head: bool) -> Vec<u8> {
    let dev = if dev { "X-K2-Mode: dev\r\n" } else { "" };
    let mut out = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nCache-Control: no-store\r\n\
         X-Robots-Tag: noindex\r\nReferrer-Policy: {referrer}\r\nX-Content-Type-Options: nosniff\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; base-uri 'none'\r\n\
         {dev}{extra}Content-Length: {len}\r\n{frame}Connection: close\r\n\r\n",
        len = body.len(),
        frame = k2_core::frame_policy::CONNECT_HEADER_LINES,
    )
    .into_bytes();
    if !head {
        out.extend_from_slice(body.as_bytes());
    }
    out
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

const STYLE: &str = "body{font:16px/1.5 system-ui,sans-serif;margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#111;color:#eee;padding:16px;box-sizing:border-box}main{max-width:26rem}h1{font-size:1.25rem;margin:0 0 .5rem}p{margin:.5rem 0}code{background:#222;padding:.1rem .3rem;border-radius:3px}input{font:inherit;padding:.5rem;width:100%;box-sizing:border-box;margin:.5rem 0;background:#222;color:#eee;border:1px solid #555;border-radius:4px}button,a.b{font:inherit;padding:.5rem 1rem;background:#eee;color:#111;border:0;border-radius:4px;text-decoration:none;display:inline-block}.e{color:#f99}";

fn doc(title: &str, dev: bool, body: &str) -> String {
    let title = if dev { format!("Dev server: {title}") } else { title.to_string() };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>{STYLE}</style></head><body><main>{body}</main></body></html>\n",
        esc(&title)
    )
}

/// How a refusal is written: a page for a browser's page view, JSON for a
/// client that asks for JSON, plain text for anything else (curl, an
/// agent's fetch).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Html,
    Json,
    Text,
}

/// PV-6: what a private site says to a visitor it doesn't let in, one
/// paragraph each, code in backticks. `server` is the server's host as the
/// site's own address names it (`<label>.<server>`), when it does. Nothing
/// the address doesn't already show: no owner, no port.
fn private_paragraphs(label: &str, server: Option<&str>) -> Vec<String> {
    vec![
        match server {
            Some(s) => format!("It's private on {s}: only its owner and Admins can open it."),
            None => "Only its owner and Admins can open it.".to_string(),
        },
        format!("If that's you, open it from {PRODUCT_NAME}: Published → Open, or run `{CLI_NAME} publish open {label}`."),
        format!(
            "If you're an agent, test it on the server at its local address (`{CLI_NAME} publish run` prints it), or ask your person to open it for you."
        ),
        format!("To let people in without signing in, its owner can give it a PIN instead (`{CLI_NAME} publish visibility {label} pin`)."),
    ]
}

/// `text` escaped, each backtick span in `<code>`.
fn with_code(text: &str) -> String {
    esc(text)
        .split('`')
        .enumerate()
        .map(|(i, part)| if i % 2 == 1 { format!("<code>{part}</code>") } else { part.to_string() })
        .collect()
}

/// PV-6: the "private" answer, 401 in every form. The page's bytes are
/// pinned by a test. `sign_in` (0.46.20) is this server's web client
/// sign-in carrying `?open=<label>` (`routes::sign_in_root::private_site_sign_in`,
/// built from config): signed in as the owner or an Admin, the web client
/// offers to open the site. Without it, no sign-in is offered.
pub fn private_page(label: &str, server: Option<&str>, sign_in: Option<&str>, answer: Answer, dev: bool, head: bool) -> Vec<u8> {
    const TITLE: &str = "This site is private.";
    let mut paragraphs = private_paragraphs(label, server);
    if answer == Answer::Html {
        let mut ps: Vec<String> = paragraphs.iter().map(|p| format!("<p>{}</p>", with_code(p))).collect();
        if let Some(url) = sign_in {
            let to = server.unwrap_or("this server");
            ps.insert(1, format!("<p><a class=\"b\" href=\"{}\">Sign in to {}</a></p>", esc(url), esc(to)));
        }
        let html = doc("Private site", dev, &format!("<h1>{TITLE}</h1>{}", ps.concat()));
        return Page { referrer: NO_REFERRER, status: "401 Unauthorized", dev, head, extra: String::new(), html }.bytes();
    }
    if let Some(url) = sign_in {
        paragraphs.insert(1, format!("If that's you, sign in here and it opens: {url}"));
    }
    let (content_type, body) = if answer == Answer::Json {
        let message = format!("{TITLE} {}", paragraphs.join(" "));
        ("application/json", format!("{}\n", serde_json::json!({ "error": "site_private", "message": message })))
    } else {
        ("text/plain; charset=utf-8", format!("{TITLE}\n{}\n", paragraphs.join("\n")))
    };
    answer_bytes("401 Unauthorized", content_type, NO_REFERRER, dev, "", &body, head)
}

/// A one-time link that was used, expired, or is another site's.
pub fn link_dead_page(label: &str, dev: bool, head: bool) -> Vec<u8> {
    let l = esc(label);
    let body = format!(
        "<h1>This link has expired or was already used.</h1><p>A link works once, for a minute. Get a new one from {PRODUCT_NAME}: Published → Open, or <code>{CLI_NAME} publish open {l}</code>. If someone shared it with you, ask them.</p>"
    );
    Page { referrer: NO_REFERRER, status: "401 Unauthorized", dev, head, extra: String::new(), html: doc("Private site", dev, &body) }.bytes()
}

/// PV-8: the PIN page. `next` is where a right PIN goes (already checked).
pub fn pin_page(next: &str, error: Option<&str>, dev: bool, head: bool) -> Vec<u8> {
    let err = error.map(|e| format!("<p class=\"e\">{}</p>", esc(e))).unwrap_or_default();
    let body = format!(
        "<h1>This site needs a PIN.</h1>{err}<form method=\"post\" action=\"/_k2/site/pin\"><input type=\"hidden\" name=\"next\" value=\"{}\"><input name=\"pin\" type=\"password\" autocomplete=\"off\" autofocus aria-label=\"PIN\" required><button type=\"submit\">Continue</button></form>",
        esc(next)
    );
    Page { referrer: FORM_REFERRER, status: "401 Unauthorized", dev, head, extra: String::new(), html: doc("PIN", dev, &body) }.bytes()
}

/// PV-8: too many wrong tries.
pub fn pin_locked_page(retry_after: i64, dev: bool) -> Vec<u8> {
    let mins = (retry_after + 59) / 60;
    let body = format!("<h1>Too many wrong PINs.</h1><p>Try again in about {mins} minute{}.</p>", if mins == 1 { "" } else { "s" });
    Page {
        referrer: NO_REFERRER,
        status: "429 Too Many Requests",
        dev,
        head: false,
        extra: format!("Retry-After: {retry_after}\r\n"),
        html: doc("PIN", dev, &body),
    }
    .bytes()
}

/// DM-4: the one-screen notice, once per PIN session of a dev site.
pub fn dev_notice_page(label: &str, next: &str, head: bool) -> Vec<u8> {
    let body = format!(
        "<h1>This is a dev server for {}.</h1><p>It may show code and errors.</p><p><a class=\"b\" href=\"/_k2/site/continue?next={}\">Continue</a></p>",
        esc(label),
        esc(&urlencode(next))
    );
    Page { referrer: NO_REFERRER, status: "200 OK", dev: true, head, extra: String::new(), html: doc("Notice", true, &body) }.bytes()
}

/// DM-6: the dev server is on its way. The page reloads itself.
pub fn starting_page(head: bool) -> Vec<u8> {
    let body = "<h1>Starting the dev server…</h1><p>This page reloads when it's ready.</p>";
    Page {
        referrer: NO_REFERRER,
        status: "503 Service Unavailable",
        dev: true,
        head,
        extra: "Retry-After: 2\r\nRefresh: 2\r\n".to_string(),
        html: doc("Starting", true, body),
    }
    .bytes()
}

/// A dev server that couldn't start. Why stays in the log and `k2 publish ps`.
pub fn dev_failed_page(head: bool) -> Vec<u8> {
    let body = concat!("<h1>The dev server didn't start.</h1><p>Ask the site's owner to check <code>", cli_name!(), " publish logs</code> on the server.</p>");
    Page { referrer: NO_REFERRER, status: "502 Bad Gateway", dev: true, head, extra: String::new(), html: doc("Starting", true, body) }.bytes()
}

/// A redirect that sets (or doesn't set) K2's session cookie.
pub fn redirect(location: &str, cookie: Option<(&str, &str, i64)>, dev: bool) -> Vec<u8> {
    let mut extra = format!("Location: {location}\r\n");
    if let Some((name, value, max_age)) = cookie {
        extra.push_str(&format!("Set-Cookie: {name}={value}; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age={max_age}\r\n"));
    }
    Page { referrer: NO_REFERRER, status: "303 See Other", dev, head: false, extra, html: String::new() }.bytes()
}

/// Send a `POST` to K2's page again on a new connection (it arrived on one
/// that already passed the gate, with a body K2 doesn't read there). A
/// browser takes the redirect's `Referrer-Policy` for the re-sent POST, so it
/// is the form's: `no-referrer` here would turn its `Origin` into `null`.
pub fn reconnect(path: &str, dev: bool) -> Vec<u8> {
    Page { referrer: FORM_REFERRER, status: "307 Temporary Redirect", dev, head: false, extra: format!("Location: {path}\r\n"), html: String::new() }.bytes()
}

/// K2's refusal of a request (a plain line, no form).
pub fn plain(status: &str, text: &str, dev: bool, head: bool) -> Vec<u8> {
    Page { referrer: NO_REFERRER, status, dev, head, extra: String::new(), html: doc("K2", dev, &format!("<p>{}</p>", esc(text))) }.bytes()
}

/// Percent-encode for a query value (only what is safe stays).
pub fn urlencode(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}
