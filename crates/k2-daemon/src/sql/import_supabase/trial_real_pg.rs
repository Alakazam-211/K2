//! The reference app's trial, end to end, on real Postgres 17
//! (gap-supabase-compat-reference-app-v1: T1 to T8 and the policy drill).
//! Synthetic data only: a project shaped like the reference app (field
//! work: orgs, members, sites, jobs, notes, inspections with a search
//! column, photos, invoices, a phone's offline queue, an audit log), never
//! its data.
//!
//! `#[ignore]`: runs only with REALPG_TRIAL=1 and Postgres 17 binaries in
//! `REALPG_BIN` (lane B's rig: two throwaway servers, the source acting as
//! the Supabase project, the target as the box's named cluster 17/k2supa).
//!
//! Run: `REALPG_TRIAL=1 REALPG_BIN=… cargo test -p k2-daemon --lib trial_real_pg -- --ignored --nocapture --test-threads=1`
//! with every K2_* variable cleared (scripts/test/supa-compat-drills.sh).
//!
//! The steps, as the trial box's runbook (scripts/trial/reference-app-trial.sh)
//! runs them with the CLI, here through the daemon's own functions:
//! 1. `k2 db import supabase` (dry run, then the import, with nothing
//!    unresolved), T4's ledger kept;
//! 2. `k2 app user import` (ids kept, the old bcrypt passwords work);
//! 3. `k2 app compat on` over the imported `auth`;
//! 4. `k2 app identity issuer add` (a Firebase-shaped issuer);
//! 5. `k2 app storage import` from a stand-in of the project's Storage API;
//! 6. the policy drill: the HTTP pass (every table and view as anon, three
//!    people, the service role and a phone's third-party token; the source
//!    and the copy must answer the same) and the SQL pass (helpers,
//!    writes, refusals, the service-only function, the same on both);
//! 7. the doors as the App calls them: one write per main table as a
//!    person, the offline queue's duplicate (409 23505), textSearch, a
//!    write RLS refuses;
//! 8. T2 (generateLink hands the link back), T3 (no App cron), T5 (a CI
//!    migration in both ledgers; CREATE ROLE and a failing one change
//!    nothing), and `revoke_user_sessions()` signing a person out.
//!
//! Every check prints PASS/FAIL; the test fails if any failed.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value as J};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

use super::real_pg::{bin, run, Box2, Checks, Stop, DST_PORT, SRC_PORT};
use super::{import, Opts};
use crate::apps::compat::{door, drill_http, issuers, pool, sessions_sync, storage_bind, storage_bytes, storage_import, storage_ops};
use crate::compute_routes::Who;
use crate::sql::cluster::{self, Cluster};
use crate::sql::ops;
use crate::sql::secrets::FileSecretStore;
use crate::sql::sysops::{RealSystemOps, SystemOps};

const APP: &str = "fieldtrial";
const DB: &str = "trial_app";
const SRC_DB: &str = "trial_src";
const SRC_AUTH_PW: &str = "src-auth-pass";
const ADA: &str = "a0000000-0000-4000-8000-0000000000a1";
const BO: &str = "b0000000-0000-4000-8000-0000000000b2";
const CY: &str = "c0000000-0000-4000-8000-0000000000c3";
const ORG_A: &str = "0a000000-0000-4000-8000-00000000000a";
const ORG_B: &str = "0b000000-0000-4000-8000-00000000000b";
const QUEUE_ID: &str = "dddddddd-0000-4000-8000-0000000000d1";

/// Turn on once nothing else is pending for `revoke_user_sessions()`.
/// It is on: the admin work (auth.sessions as the live session list, its
/// DELETE draining into sign-outs) is on this branch.
const CHECK_REVOKE_USER_SESSIONS: bool = true;

// A Firebase-shaped issuer (synthetic test keys, ES256; the same pair as
// the issuer tests).
const KEY_A: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgGyVxU83C6HE3EjUm
TXjVN4yUpFKKa1em76DnHRN5W/GhRANCAATkQNPibhjrf+JGkcc2k+XhEGqcjOCJ
Dj1AwfbRmTwo4u/b/ySUsmhxOAuzKvuRsvxE7u5SMeF3H38raCsVcxDR
-----END PRIVATE KEY-----
";
const JWKS: &str = r#"{"keys":[{"kty":"EC","crv":"P-256","kid":"ka","alg":"ES256","use":"sig",
  "x":"5EDT4m4Y63_iRpHHNpPl4RBqnIzgiQ49QMH20Zk8KOI","y":"79v_JJSyaHE4C7Mq-5Gy_ETu7lIx4XcffytoKxVzENE"}]}"#;
const ISS: &str = "https://securetoken.example/trial-project";
const AUD: &str = "trial-project";

fn fake_fetch(_url: &str) -> issuers::Fetched {
    Ok((JWKS.to_string(), Some(3600)))
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

/// Supabase's roles, with the authenticator PostgREST logs in as.
fn src_roles() -> String {
    format!(
        "CREATE ROLE supabase_admin; CREATE ROLE supabase_auth_admin NOINHERIT; CREATE ROLE supabase_storage_admin NOINHERIT;
CREATE ROLE anon NOLOGIN NOINHERIT; CREATE ROLE authenticated NOLOGIN NOINHERIT; CREATE ROLE service_role NOLOGIN NOINHERIT BYPASSRLS;
CREATE ROLE authenticator NOINHERIT LOGIN PASSWORD '{SRC_AUTH_PW}';
GRANT anon, authenticated, service_role TO authenticator;
CREATE DATABASE {SRC_DB};
"
    )
}

/// The synthetic project: Supabase's own schemas as it has them, then an
/// App shaped like the reference app's.
fn src_sql() -> String {
    format!(
        r#"
CREATE SCHEMA extensions;
CREATE EXTENSION pgcrypto WITH SCHEMA extensions;
CREATE EXTENSION "uuid-ossp" WITH SCHEMA extensions;
CREATE EXTENSION pg_trgm WITH SCHEMA extensions;
GRANT USAGE ON SCHEMA extensions TO anon, authenticated, service_role;
CREATE SCHEMA auth AUTHORIZATION supabase_auth_admin;
CREATE SCHEMA storage AUTHORIZATION supabase_storage_admin;
CREATE SCHEMA realtime; CREATE SCHEMA supabase_migrations;

CREATE TABLE auth.users (instance_id uuid, id uuid PRIMARY KEY, aud varchar(255), role varchar(255), email varchar(255),
  encrypted_password varchar(255), email_confirmed_at timestamptz, last_sign_in_at timestamptz, raw_app_meta_data jsonb,
  raw_user_meta_data jsonb, created_at timestamptz, updated_at timestamptz, phone text, banned_until timestamptz,
  is_sso_user boolean NOT NULL DEFAULT false, deleted_at timestamptz, is_anonymous boolean NOT NULL DEFAULT false);
CREATE TABLE auth.sessions (id uuid PRIMARY KEY, user_id uuid NOT NULL REFERENCES auth.users(id) ON DELETE CASCADE, created_at timestamptz,
  updated_at timestamptz, factor_id uuid, aal text, not_after timestamptz, refreshed_at timestamp, user_agent text, ip inet, tag text);
CREATE TABLE auth.refresh_tokens (instance_id uuid, id bigserial PRIMARY KEY, token varchar(255), user_id varchar(255), revoked boolean,
  created_at timestamptz, updated_at timestamptz, parent varchar(255), session_id uuid REFERENCES auth.sessions(id) ON DELETE CASCADE);
CREATE FUNCTION auth.uid() RETURNS uuid LANGUAGE sql STABLE AS $$
  SELECT nullif(coalesce(current_setting('request.jwt.claim.sub', true), (current_setting('request.jwt.claims', true)::jsonb ->> 'sub')), '')::uuid $$;
CREATE FUNCTION auth.role() RETURNS text LANGUAGE sql STABLE AS $$
  SELECT nullif(coalesce(current_setting('request.jwt.claim.role', true), (current_setting('request.jwt.claims', true)::jsonb ->> 'role')), '')::text $$;
CREATE FUNCTION auth.email() RETURNS text LANGUAGE sql STABLE AS $$
  SELECT nullif(coalesce(current_setting('request.jwt.claim.email', true), (current_setting('request.jwt.claims', true)::jsonb ->> 'email')), '')::text $$;
CREATE FUNCTION auth.jwt() RETURNS jsonb LANGUAGE sql STABLE AS $$
  SELECT coalesce(nullif(current_setting('request.jwt.claim', true), ''), nullif(current_setting('request.jwt.claims', true), ''))::jsonb $$;
ALTER TABLE auth.users OWNER TO supabase_auth_admin; ALTER TABLE auth.sessions OWNER TO supabase_auth_admin; ALTER TABLE auth.refresh_tokens OWNER TO supabase_auth_admin;
GRANT USAGE ON SCHEMA auth TO anon, authenticated, service_role;
GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA auth TO PUBLIC;

CREATE TABLE storage.buckets (id text PRIMARY KEY, name text NOT NULL, owner uuid, created_at timestamptz DEFAULT now(),
  updated_at timestamptz DEFAULT now(), public boolean DEFAULT false, file_size_limit bigint, allowed_mime_types text[], owner_id text);
CREATE TABLE storage.objects (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), bucket_id text REFERENCES storage.buckets(id), name text,
  owner uuid, created_at timestamptz DEFAULT now(), updated_at timestamptz DEFAULT now(), last_accessed_at timestamptz DEFAULT now(),
  metadata jsonb, path_tokens text[] GENERATED ALWAYS AS (string_to_array(name, '/')) STORED, version text, owner_id text, user_metadata jsonb);
CREATE FUNCTION storage.foldername(name text) RETURNS text[] LANGUAGE plpgsql AS $$
  DECLARE _parts text[]; BEGIN SELECT string_to_array(name, '/') INTO _parts; RETURN _parts[1:array_length(_parts, 1) - 1]; END $$;
ALTER TABLE storage.buckets ENABLE ROW LEVEL SECURITY; ALTER TABLE storage.objects ENABLE ROW LEVEL SECURITY;
ALTER TABLE storage.buckets OWNER TO supabase_storage_admin; ALTER TABLE storage.objects OWNER TO supabase_storage_admin;
ALTER FUNCTION storage.foldername(text) OWNER TO supabase_storage_admin;
GRANT USAGE ON SCHEMA storage TO anon, authenticated, service_role;
GRANT ALL ON storage.objects, storage.buckets TO anon, authenticated, service_role;

CREATE TABLE realtime.messages (id bigserial PRIMARY KEY, topic text);
CREATE TABLE supabase_migrations.schema_migrations (version text PRIMARY KEY, statements text[], name text);
INSERT INTO supabase_migrations.schema_migrations VALUES
  ('20250101090000', ARRAY['create table public.orgs (id uuid primary key)'], 'init'),
  ('20250301090000', ARRAY['create table public.jobs (id bigint primary key)', 'alter table public.jobs enable row level security'], 'jobs'),
  ('20250601090000', ARRAY['alter table public.inspections add column search tsvector'], 'inspection search');

-- The App.
CREATE TABLE public.orgs (id uuid PRIMARY KEY DEFAULT extensions.uuid_generate_v4(), name text NOT NULL,
  created_by uuid REFERENCES auth.users(id));
CREATE TABLE public.profiles (id uuid PRIMARY KEY REFERENCES auth.users(id) ON DELETE CASCADE, full_name text, email text);
CREATE TABLE public.org_members (org_id uuid REFERENCES public.orgs(id) ON DELETE CASCADE, user_id uuid REFERENCES auth.users(id) ON DELETE CASCADE,
  role text NOT NULL DEFAULT 'member', PRIMARY KEY (org_id, user_id));
CREATE TABLE public.sites (id bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, org_id uuid NOT NULL REFERENCES public.orgs(id),
  name text NOT NULL, created_by uuid DEFAULT auth.uid() REFERENCES auth.users(id));
CREATE INDEX sites_name_trgm ON public.sites USING gin (name extensions.gin_trgm_ops);
CREATE TABLE public.jobs (id bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, org_id uuid NOT NULL REFERENCES public.orgs(id),
  site_id bigint REFERENCES public.sites(id), title text NOT NULL, status text NOT NULL DEFAULT 'open',
  assigned_to uuid REFERENCES auth.users(id), created_by uuid NOT NULL DEFAULT auth.uid() REFERENCES auth.users(id));
CREATE TABLE public.job_notes (id bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, job_id bigint NOT NULL REFERENCES public.jobs(id) ON DELETE CASCADE,
  author_id uuid NOT NULL DEFAULT auth.uid() REFERENCES auth.users(id), body text NOT NULL);
CREATE TABLE public.inspections (id bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, job_id bigint NOT NULL REFERENCES public.jobs(id),
  inspector_id uuid DEFAULT auth.uid() REFERENCES auth.users(id), summary text NOT NULL,
  search tsvector GENERATED ALWAYS AS (to_tsvector('english', summary)) STORED);
CREATE TABLE public.photos (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), job_id bigint NOT NULL REFERENCES public.jobs(id),
  uploaded_by uuid DEFAULT auth.uid() REFERENCES auth.users(id), storage_path text NOT NULL);
CREATE TABLE public.invoices (id bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, org_id uuid NOT NULL REFERENCES public.orgs(id),
  job_id bigint REFERENCES public.jobs(id), amount_cents int NOT NULL, approved_by uuid REFERENCES auth.users(id));
CREATE TABLE public.device_queue (client_id uuid PRIMARY KEY, user_email text NOT NULL DEFAULT (auth.jwt() ->> 'email'),
  payload jsonb NOT NULL DEFAULT '{{}}'::jsonb);
CREATE TABLE public.audit_log (id bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, actor uuid DEFAULT auth.uid() REFERENCES auth.users(id), action text NOT NULL);
CREATE TABLE public.settings (org_id uuid PRIMARY KEY REFERENCES public.orgs(id), data jsonb NOT NULL DEFAULT '{{}}'::jsonb);
CREATE VIEW public.open_jobs WITH (security_invoker = true) AS SELECT id, org_id, title FROM public.jobs WHERE status = 'open';
CREATE VIEW public.job_counts AS SELECT org_id, count(*) AS n FROM public.jobs GROUP BY org_id;

CREATE FUNCTION public.is_member(o uuid) RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path = '' AS $$
  SELECT EXISTS (SELECT 1 FROM public.org_members m WHERE m.org_id = o AND m.user_id = auth.uid()) $$;
CREATE FUNCTION public.is_admin(o uuid) RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path = '' AS $$
  SELECT EXISTS (SELECT 1 FROM public.org_members m WHERE m.org_id = o AND m.user_id = auth.uid() AND m.role = 'admin') $$;
CREATE FUNCTION public.handle_new_user() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
  BEGIN INSERT INTO public.profiles (id, full_name, email) VALUES (NEW.id, NEW.raw_user_meta_data ->> 'full_name', NEW.email); RETURN NEW; END $$;
CREATE TRIGGER on_auth_user_created AFTER INSERT ON auth.users FOR EACH ROW EXECUTE FUNCTION public.handle_new_user();
CREATE FUNCTION public.revoke_user_sessions(target uuid) RETURNS void LANGUAGE sql SECURITY DEFINER SET search_path = '' AS $$
  DELETE FROM auth.sessions WHERE user_id = target; DELETE FROM auth.refresh_tokens WHERE user_id = target::text $$;

ALTER TABLE public.orgs ENABLE ROW LEVEL SECURITY; ALTER TABLE public.profiles ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.org_members ENABLE ROW LEVEL SECURITY; ALTER TABLE public.sites ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.jobs ENABLE ROW LEVEL SECURITY; ALTER TABLE public.job_notes ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.inspections ENABLE ROW LEVEL SECURITY; ALTER TABLE public.photos ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.invoices ENABLE ROW LEVEL SECURITY; ALTER TABLE public.invoices FORCE ROW LEVEL SECURITY;
ALTER TABLE public.device_queue ENABLE ROW LEVEL SECURITY; ALTER TABLE public.audit_log ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.settings ENABLE ROW LEVEL SECURITY;
CREATE POLICY "Members read their orgs" ON public.orgs FOR SELECT TO authenticated USING (public.is_member(id));
CREATE POLICY "Own profile" ON public.profiles FOR ALL TO authenticated USING (id = auth.uid()) WITH CHECK (id = auth.uid());
CREATE POLICY "Teammates" ON public.profiles FOR SELECT TO authenticated USING (EXISTS (SELECT 1 FROM public.org_members a
  JOIN public.org_members b ON a.org_id = b.org_id WHERE a.user_id = auth.uid() AND b.user_id = profiles.id));
CREATE POLICY "Members" ON public.org_members FOR SELECT TO authenticated USING (public.is_member(org_id));
CREATE POLICY "Org sites" ON public.sites FOR ALL TO authenticated USING (public.is_member(org_id)) WITH CHECK (public.is_member(org_id));
CREATE POLICY "Org jobs" ON public.jobs FOR ALL TO authenticated USING (public.is_member(org_id)) WITH CHECK (public.is_member(org_id));
CREATE POLICY "Job notes" ON public.job_notes FOR SELECT TO authenticated
  USING (EXISTS (SELECT 1 FROM public.jobs j WHERE j.id = job_id AND public.is_member(j.org_id)));
CREATE POLICY "Write own notes" ON public.job_notes FOR INSERT TO authenticated
  WITH CHECK (author_id = auth.uid() AND EXISTS (SELECT 1 FROM public.jobs j WHERE j.id = job_id AND public.is_member(j.org_id)));
CREATE POLICY "Job inspections" ON public.inspections FOR ALL TO authenticated
  USING (EXISTS (SELECT 1 FROM public.jobs j WHERE j.id = job_id AND public.is_member(j.org_id)))
  WITH CHECK (EXISTS (SELECT 1 FROM public.jobs j WHERE j.id = job_id AND public.is_member(j.org_id)));
CREATE POLICY "Job photos" ON public.photos FOR ALL TO authenticated
  USING (EXISTS (SELECT 1 FROM public.jobs j WHERE j.id = job_id AND public.is_member(j.org_id)))
  WITH CHECK (EXISTS (SELECT 1 FROM public.jobs j WHERE j.id = job_id AND public.is_member(j.org_id)));
CREATE POLICY "Members read invoices" ON public.invoices FOR SELECT TO authenticated USING (public.is_member(org_id));
CREATE POLICY "Admins approve" ON public.invoices FOR UPDATE TO authenticated USING (public.is_admin(org_id)) WITH CHECK (public.is_admin(org_id));
CREATE POLICY "Own queue" ON public.device_queue FOR ALL TO authenticated
  USING (user_email = (auth.jwt() ->> 'email')) WITH CHECK (user_email = (auth.jwt() ->> 'email'));
CREATE POLICY "Write audit" ON public.audit_log FOR INSERT TO authenticated WITH CHECK (actor = auth.uid());
CREATE POLICY "Member settings" ON public.settings FOR SELECT TO authenticated USING (public.is_member(org_id));
CREATE POLICY "Org photos" ON storage.objects FOR SELECT TO authenticated
  USING (bucket_id = 'photos' AND public.is_member(((storage.foldername(name))[1])::uuid));
CREATE POLICY "Public avatars" ON storage.objects FOR SELECT TO anon, authenticated USING (bucket_id = 'avatars');

GRANT USAGE ON SCHEMA public TO anon, authenticated, service_role;
GRANT ALL ON ALL TABLES IN SCHEMA public TO anon, authenticated, service_role;
GRANT ALL ON ALL SEQUENCES IN SCHEMA public TO anon, authenticated, service_role;
GRANT ALL ON ALL FUNCTIONS IN SCHEMA public TO anon, authenticated, service_role;
REVOKE ALL ON FUNCTION public.revoke_user_sessions(uuid) FROM PUBLIC, anon, authenticated;

INSERT INTO auth.users (instance_id, id, aud, role, email, encrypted_password, email_confirmed_at, raw_app_meta_data, raw_user_meta_data, created_at, updated_at) VALUES
  ('00000000-0000-0000-0000-000000000000', '{ADA}', 'authenticated', 'authenticated', 'ada-trial@example.com', extensions.crypt('ada-old-pw', extensions.gen_salt('bf', 8)), now(), '{{"provider":"email"}}', '{{"full_name":"Ada Trial"}}', '2025-01-02 10:00:00+00', now()),
  ('00000000-0000-0000-0000-000000000000', '{BO}', 'authenticated', 'authenticated', 'bo-trial@example.com', extensions.crypt('bo-old-pw', extensions.gen_salt('bf', 8)), now(), '{{"provider":"email"}}', '{{"full_name":"Bo Trial"}}', '2025-01-03 10:00:00+00', now()),
  ('00000000-0000-0000-0000-000000000000', '{CY}', 'authenticated', 'authenticated', 'cy-trial@example.com', extensions.crypt('cy-old-pw', extensions.gen_salt('bf', 8)), now(), '{{"provider":"email"}}', '{{"full_name":"Cy Trial"}}', '2025-01-04 10:00:00+00', now());
INSERT INTO auth.sessions (id, user_id, created_at) VALUES (gen_random_uuid(), '{ADA}', now()), (gen_random_uuid(), '{BO}', now());
INSERT INTO public.orgs (id, name, created_by) VALUES ('{ORG_A}', 'Synthetic Field Co', '{ADA}'), ('{ORG_B}', 'Other Synthetic Co', '{CY}');
INSERT INTO public.org_members VALUES ('{ORG_A}', '{ADA}', 'admin'), ('{ORG_A}', '{BO}', 'member'), ('{ORG_B}', '{CY}', 'admin');
INSERT INTO public.sites (id, org_id, name, created_by) VALUES (1, '{ORG_A}', 'North yard', '{ADA}'), (2, '{ORG_B}', 'South yard', '{CY}');
INSERT INTO public.jobs (id, org_id, site_id, title, status, assigned_to, created_by) VALUES
  (1, '{ORG_A}', 1, 'Roof check', 'open', '{BO}', '{ADA}'), (2, '{ORG_A}', 1, 'Gutter clean', 'done', '{BO}', '{ADA}'),
  (3, '{ORG_B}', 2, 'Pipe repair', 'open', '{CY}', '{CY}');
INSERT INTO public.job_notes (id, job_id, author_id, body) VALUES (1, 1, '{BO}', 'ladder needed'), (2, 3, '{CY}', 'parts ordered');
INSERT INTO public.inspections (id, job_id, inspector_id, summary) VALUES (1, 1, '{BO}', 'Roof leak found near the vent'),
  (2, 2, '{BO}', 'All clear'), (3, 3, '{CY}', 'Pipe leak under the sink');
INSERT INTO public.photos (id, job_id, uploaded_by, storage_path) VALUES
  ('e0000000-0000-4000-8000-000000000001', 1, '{BO}', '{ORG_A}/job1/roof.jpg'), ('e0000000-0000-4000-8000-000000000003', 3, '{CY}', '{ORG_B}/job3/pipe.jpg');
INSERT INTO public.invoices (id, org_id, job_id, amount_cents) VALUES (1, '{ORG_A}', 2, 12000), (2, '{ORG_B}', 3, 9900);
INSERT INTO public.device_queue (client_id, user_email, payload) VALUES ('dddddddd-0000-4000-8000-0000000000c0', 'cy-trial@example.com', '{{"n": 0}}');
INSERT INTO public.audit_log (id, actor, action) VALUES (1, '{ADA}', 'seeded');
INSERT INTO public.settings VALUES ('{ORG_A}', '{{"units": "metric"}}'), ('{ORG_B}', '{{"units": "imperial"}}');
SELECT setval(pg_get_serial_sequence('public.sites', 'id'), 10), setval(pg_get_serial_sequence('public.jobs', 'id'), 10),
  setval(pg_get_serial_sequence('public.job_notes', 'id'), 10), setval(pg_get_serial_sequence('public.inspections', 'id'), 10),
  setval(pg_get_serial_sequence('public.invoices', 'id'), 10), setval(pg_get_serial_sequence('public.audit_log', 'id'), 10);
INSERT INTO storage.buckets (id, name, public) VALUES ('photos', 'photos', false), ('avatars', 'avatars', true);
INSERT INTO storage.objects (bucket_id, name, owner, metadata) VALUES
  ('photos', '{ORG_A}/job1/roof.jpg', '{BO}', '{{"size": 3000}}'), ('photos', '{ORG_B}/job3/pipe.jpg', '{CY}', '{{"size": 2000}}'),
  ('avatars', '{ADA}/me.png', '{ADA}', '{{"size": 100}}');
"#
    )
}

/// The bytes of a stand-in object (deterministic per name).
fn object_bytes(name: &str, len: usize) -> Vec<u8> {
    let seed = name.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    (0..len).map(|i| (seed.wrapping_add(i as u32 * 13) % 251) as u8).collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn md5_hex(b: &[u8]) -> String {
    use md5::{Digest, Md5};
    hex(&Md5::digest(b))
}

/// The objects the stand-in Storage API serves: `(bucket, name) -> bytes`.
type Objects = Arc<Mutex<BTreeMap<(String, String), Vec<u8>>>>;

/// Supabase's list for one level under `prefix`: folders, then files.
fn list_level(objs: &BTreeMap<(String, String), Vec<u8>>, bucket: &str, prefix: &str) -> J {
    let mut entries: BTreeMap<String, J> = BTreeMap::new();
    for ((b, name), bytes) in objs {
        if b != bucket || !name.starts_with(prefix) {
            continue;
        }
        match name[prefix.len()..].split_once('/') {
            Some((folder, _)) => {
                entries.insert(folder.to_string(), json!({"name": folder, "id": null, "metadata": null}));
            }
            None => {
                let rest = &name[prefix.len()..];
                entries.insert(
                    rest.to_string(),
                    json!({"name": rest, "id": uuid::Uuid::new_v4().to_string(), "updated_at": "2026-01-02T03:04:05.000Z", "created_at": "2026-01-02T03:04:05.000Z",
                           "metadata": {"eTag": format!("\"{}\"", md5_hex(bytes)), "size": bytes.len(), "mimetype": "image/jpeg", "cacheControl": "max-age=3600"}}),
                );
            }
        }
    }
    J::Array(entries.into_values().collect())
}

/// One request to the stand-in Storage API (`key`: the project's service key).
async fn storage_conn(mut s: tokio::net::TcpStream, objs: Objects, key: String) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 8192];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        match s.read(&mut tmp).await {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let hv = |k: &str| head.lines().skip(1).find_map(|l| l.split_once(':').filter(|(n, _)| n.trim().eq_ignore_ascii_case(k)).map(|(_, v)| v.trim().to_string()));
    let len: usize = hv("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    while buf.len() < head_end + len {
        match s.read(&mut tmp).await {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    }
    let body = buf[head_end..head_end + len].to_vec();
    let mut first = head.lines().next().unwrap_or("").split_whitespace();
    let (method, target) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
    let reply = |status: &str, ctype: &str, body: &[u8]| {
        let mut out = format!("HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
        out.extend_from_slice(body);
        out
    };
    let out = {
        let g = objs.lock().unwrap_or_else(|e| e.into_inner());
        if hv("apikey").as_deref() != Some(key.as_str()) || hv("authorization") != Some(format!("Bearer {key}")) {
            reply("401 Unauthorized", "application/json", br#"{"statusCode":"403","error":"Unauthorized","message":"bad key"}"#)
        } else if method == "GET" && target == "/storage/v1/bucket" {
            let b = json!([
                {"id": "photos", "name": "photos", "public": false, "file_size_limit": null, "allowed_mime_types": null},
                {"id": "avatars", "name": "avatars", "public": true, "file_size_limit": null, "allowed_mime_types": null}
            ]);
            reply("200 OK", "application/json", b.to_string().as_bytes())
        } else if let Some(bucket) = target.strip_prefix("/storage/v1/object/list/") {
            let v: J = serde_json::from_slice(&body).unwrap_or(J::Null);
            let l = list_level(&g, bucket, v["prefix"].as_str().unwrap_or(""));
            reply("200 OK", "application/json", l.to_string().as_bytes())
        } else if let Some(t) = target.strip_prefix("/storage/v1/object/authenticated/") {
            let (b, n) = t.split_once('/').unwrap_or((t, ""));
            match g.get(&(b.to_string(), n.to_string())) {
                Some(bytes) => reply("200 OK", "application/octet-stream", bytes),
                None => reply("400 Bad Request", "application/json", br#"{"statusCode":"404","error":"not_found","message":"Object not found"}"#),
            }
        } else {
            reply("404 Not Found", "text/plain", b"no")
        }
    };
    let _ = s.write_all(&out).await;
    let _ = s.shutdown().await;
}

async fn storage_source(objs: Objects, key: &str) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("stand-in Storage bind");
    let addr = l.local_addr().expect("addr");
    let key = key.to_string();
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            tokio::spawn(storage_conn(s, objs.clone(), key.clone()));
        }
    });
    format!("http://{addr}")
}

/// `sql` as `user` (password login over TCP), its output rows; Err with
/// Postgres's first ERROR line.
fn as_login(port: u16, db: &str, user: &str, pw: &str, sql: &str) -> Result<String, String> {
    let p = port.to_string();
    let out = RealSystemOps.run_cmd(
        &format!("{}/psql", bin()),
        &["-X", "-q", "-tA", "-h", "127.0.0.1", "-p", &p, "-U", user, "-d", db, "-v", "ON_ERROR_STOP=1"],
        &[("PGPASSWORD", pw), ("PSQLRC", "/dev/null"), ("LC_ALL", "C")],
        Some(sql.as_bytes()),
    );
    match out {
        Ok(b) => Ok(String::from_utf8_lossy(&b).trim().to_string()),
        Err(e) => Err(e.lines().find(|l| l.contains("ERROR:")).unwrap_or(e.as_str()).trim().to_string()),
    }
}

/// `sql` in one transaction as `role` with these claims, as the doors set
/// them (transaction-local); rolled back unless `commit`.
fn tx(role: &str, claims: &J, sql: &str, commit: bool) -> String {
    let c = claims.to_string().replace('\'', "''");
    let sub = claims.get("sub").and_then(J::as_str).unwrap_or("").replace('\'', "''");
    format!(
        "BEGIN;\nSET LOCAL ROLE {role};\nSET LOCAL request.jwt.claims = '{c}';\nSET LOCAL request.jwt.claim.sub = '{sub}';\n{sql}\n{};\n",
        if commit { "COMMIT" } else { "ROLLBACK" }
    )
}

fn shown(r: &Result<String, String>) -> String {
    match r {
        Ok(s) => s.clone(),
        Err(e) => format!("ERR {}", e.split_once("ERROR:").map(|(_, m)| m.trim()).unwrap_or(e)),
    }
}

struct Reply {
    status: u16,
    body: J,
}

async fn read_reply(c: &mut DuplexStream) -> Reply {
    let mut buf = Vec::new();
    let mut b = [0u8; 8192];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        let n = tokio::time::timeout(Duration::from_secs(30), c.read(&mut b)).await.expect("an answer in time").unwrap();
        assert!(n > 0, "connection closed before an answer: {}", String::from_utf8_lossy(&buf));
        buf.extend_from_slice(&b[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let status: u16 = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    let len: usize = head
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
        .map(|(_, v)| v.trim().parse().unwrap())
        .unwrap_or(0);
    while buf.len() < head_end + len {
        let n = c.read(&mut b).await.unwrap();
        assert!(n > 0, "body cut short");
        buf.extend_from_slice(&b[..n]);
    }
    let raw = &buf[head_end..head_end + len];
    let body = if raw.is_empty() { J::Null } else { serde_json::from_slice(raw).unwrap_or_else(|_| J::String(String::from_utf8_lossy(raw).into_owned())) };
    Reply { status, body }
}

/// One request through the App's doors on its gateway link (server code),
/// as the doors serve it.
async fn door_call(ctx: &door::Ctx, method: &str, target: &str, headers: &[(&str, &str)], body: &str) -> Reply {
    let mut raw = format!("{method} {target} HTTP/1.1\r\nHost: fieldtrial.example\r\n");
    for (k, v) in headers {
        raw.push_str(&format!("{k}: {v}\r\n"));
    }
    if !body.is_empty() {
        raw.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()));
    }
    raw.push_str("\r\n");
    raw.push_str(body);
    let (mut client, mut server) = tokio::io::duplex(1 << 20);
    client.write_all(raw.as_bytes()).await.unwrap();
    let (head, len) = crate::apps::compat::http::complete_head(raw.as_bytes()).expect("a request head");
    // On the test's own thread: its scoped K2 records go with the work.
    let (_, reply) = tokio::join!(door::serve_one(&mut server, &head, len, ctx), read_reply(&mut client));
    reply
}

fn ids(v: &J) -> Vec<i64> {
    v.as_array().map(|a| a.iter().filter_map(|r| r["id"].as_i64()).collect()).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "runs only with REALPG_TRIAL=1 and Postgres 17 binaries (a Linux compute job)"]
async fn real_pg_reference_app_trial_end_to_end() {
    assert_eq!(std::env::var("REALPG_TRIAL").as_deref(), Ok("1"), "REALPG_TRIAL=1 marks the throwaway job");
    for t in ["initdb", "pg_ctl", "postgres", "psql", "pg_dump", "pg_restore"] {
        assert!(Path::new(&format!("{}/{t}", bin())).exists(), "{}/{t}: REALPG_BIN needs it", bin());
    }
    let root = std::env::temp_dir().join(format!("k2trial-{}", &uuid::Uuid::new_v4().to_string()[..8]));
    std::fs::create_dir_all(root.join("sock")).unwrap();
    let b: &'static Box2 = Box::leak(Box::new(Box2 { root }));
    let _stop = Stop(b);
    b.up("src", SRC_PORT);
    b.up("dst", DST_PORT);
    let mut c = Checks(Vec::new());

    // ── the source project (it stands in for Supabase from here on) ──
    b.su(SRC_PORT, "postgres", &src_roles());
    b.su(SRC_PORT, SRC_DB, &src_sql());
    let profiles = b.su(SRC_PORT, SRC_DB, "SELECT count(*) FROM public.profiles;");
    c.check("source: the sign-up trigger made a profile per person", profiles == "3", &profiles);

    // ── K2's records: the SQL server, the workspace, its cluster, the App ──
    let _home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    let _scoped = k2_core::db::scoped_for_test();
    k2_core::deploy::set_enabled(true);
    let _ = crate::vault::ensure_test_vault();
    let ws_dir = std::env::temp_dir().join(format!("k2-trial-ws-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(k2_core::workspace_dot_dir(&ws_dir).join("db/dumps")).unwrap();
    let ws_path = ws_dir.to_string_lossy().into_owned();
    let ws = format!("ws-trial-{}", &uuid::Uuid::new_v4().to_string()[..6]);
    let svc = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?1, ?2, ?1)", rusqlite::params![ws, ws_path]).unwrap();
        for t in ["sql_grants", "sql_databases", "sql_clusters", "sql_server", "app_compat", "app_identity_issuers"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', 17, 'localhost', 1)", []).unwrap();
        let mut cl = Cluster::layout(17, DST_PORT, "created");
        cl.name = "k2supa".into();
        cl.state = "online".into();
        cl.owner_project = Some(ws.clone());
        cluster::record_in(&conn, &cl, true).unwrap();
        let svc = k2_core::published_services::insert(
            &conn,
            &ws,
            APP,
            k2_core::published_services::CMD_APP_SENTINEL,
            "/tmp/k2-trial-app",
            0,
            k2_core::published_services::EXPOSE_LOCAL,
            k2_core::published_services::DESIRED_STOPPED,
            k2_core::published_services::KIND_CMD,
            "",
        )
        .unwrap();
        k2_core::deploy::store::insert_app(
            &conn,
            &k2_core::deploy::store::NewApp { app_id: APP, service_id: &svc.id, seed_id: None, owner_workspace: &ws, isolation: "container", memory_limit_bytes: None, front_port: 0, created_by: "owner" },
        )
        .unwrap();
        svc.id
    };
    let secrets = FileSecretStore::default();
    let made = ops::create_database_in_cluster(b, &secrets, &ws, 0, None, Some(DB), Some(17), "17/k2supa");
    c.check("db create --cluster 17/k2supa --name trial_app", made.is_ok(), format!("{made:?}"));
    let migrator = format!("{DB}_migrator");
    let dump = k2_core::workspace_dot_dir(&ws_dir).join("db/dumps/trial.dump").to_string_lossy().into_owned();
    let sp = SRC_PORT.to_string();
    run(&format!("{}/pg_dump", bin()), &["-Fc", "-h", &b.sock(), "-p", &sp, "-U", "postgres", "-d", SRC_DB, "-f", &dump], None).expect("pg_dump");
    let (ws_r, wp_r) = (ws.as_str(), ws_path.as_str());
    let opts = move |dry: bool| Opts { project_id: ws_r, ws_path: wp_r, file: ".k2/db/dumps/trial.dump", db: DB, allow_unresolved: false, dry_run: dry, keep_schema_migrations: true };

    // ── 1. the import (T1, T4): a dry run, then for real, nothing unresolved ──
    match import(b, &secrets, &opts(true)) {
        Ok(r) => c.check(
            "dry run: 3 people, 3 objects, 3 migrations, nothing unresolved",
            r["authUsers"] == 3 && r["storage"]["objects"] == 3 && r["migrations"]["count"] == 3 && r["unresolved"] == json!([]),
            &r,
        ),
        Err(e) => c.check("dry run", false, format!("{e:?}")),
    }
    let rep = match import(b, &secrets, &opts(false)) {
        Ok(r) => r,
        Err(e) => {
            c.check("the import (no --allow-unresolved)", false, format!("{e:?}"));
            panic!("{} check(s) failed:\n{}", c.0.len(), c.0.join("\n"));
        }
    };
    eprintln!("import report: {rep}");
    c.check("import: FORCE lifted on invoices, named", rep["forceLifted"].to_string().contains("public.invoices"), &rep["forceLifted"]);
    c.check("import: supabase_migrations kept (T4)", rep["migrations"]["schemaKept"] == true, &rep["migrations"]);
    let ledger = b.su(DST_PORT, DB, "SELECT string_agg(version, ',' ORDER BY version) FROM supabase_migrations.schema_migrations;");
    c.check("T4: the ledger's three rows, as they were", ledger == "20250101090000,20250301090000,20250601090000", &ledger);
    let owners = b.su(DST_PORT, DB, &format!(
        "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = 'public' AND c.relkind IN ('r', 'v', 'S') AND pg_get_userbyid(c.relowner) <> '{migrator}';"
    ));
    c.check("T1: the migrator owns every table, view and sequence (a writable copy)", owners == "0", &owners);

    // ── 2. the people, same ids, their old passwords ──
    let lines = b.su(SRC_PORT, SRC_DB, "SELECT json_build_object('id', id, 'email', email, 'encrypted_password', encrypted_password, \
        'raw_app_meta_data', raw_app_meta_data, 'raw_user_meta_data', raw_user_meta_data, 'created_at', created_at, 'banned_until', banned_until) FROM auth.users ORDER BY email;");
    let (rows, bad) = k2_core::skin::import::parse_jsonl(&lines, now());
    let uopts = k2_core::skin::import::Options { app: &svc, role: None, apply: true, agent_workspace: None, actor: "owner", reserved: &[] };
    let urep: J = k2_core::skin::import::import(&rows, &bad, uopts).unwrap_or_else(|e| e);
    c.check("app user import --apply: 3 new", urep["new"] == 3 && urep["written"] == true, &urep);
    let ada_ok = matches!(k2_core::skin::check_and_record_login("ada-trial@example.com", "ada-old-pw"), k2_core::skin::SkinLoginOutcome::Ok(p) if p.id == ADA);
    c.check("Ada signs in with her old password and keeps her id", ada_ok, "login");
    let username = |id: &str| k2_core::skin::list_principals().unwrap().into_iter().find(|p| p.id == id).map(|p| p.username).unwrap_or_default();

    // ── 3. compat on, over the imported auth ──
    let on = crate::sql::routes::with_test_ops(b, || {
        crate::apps::compat::routes::handle(crate::apps::compat::routes::ON, &Who::Owner, json!({ "app": APP, "db": DB }).to_string().as_bytes(), &HashMap::new())
    })
    .map_err(|r| format!("{} {}: {}", r.status, r.code, r.hint));
    c.check("compat on over the import's auth schema (not compat_auth_schema_taken)", on.as_ref().is_ok_and(|v| v["ok"] == true), &format!("{on:?}"));
    let Some((cfg, svc_id)) = door::config_for(APP) else {
        c.check("the door config after compat on", false, "none");
        panic!("{} check(s) failed:\n{}", c.0.len(), c.0.join("\n"));
    };
    c.check("the door's service is the App's", svc_id == svc, &svc_id);
    let authn = cfg.authenticator.clone();
    let authn_pw = cfg.authenticator_password().expect("the door login's password");
    // The doors' pool reaches the copy as the door login (spawned work
    // doesn't see this test's scoped records, so name the target).
    pool::set_test_target(APP, pool::Target { host: "127.0.0.1".into(), port: DST_PORT, db: DB.into(), user: authn.clone(), password: authn_pw.clone(), size: 4 });
    let users = b.su(DST_PORT, DB, "SELECT string_agg(id::text, ',' ORDER BY id) FROM auth.users;");
    c.check("auth.users: the App's people, with their ids", users == format!("{ADA},{BO},{CY}"), &users);

    // ── 4. the phone app's issuer (Firebase-shaped) ──
    issuers::set_fetcher(Some(fake_fetch));
    let added = issuers::add(
        &issuers::Issuer { app_id: APP.into(), key: "firebase".into(), issuer: ISS.into(), audience: AUD.into(), jwks_url: "https://keys.example/jwks.json".into() },
        "owner",
        now(),
    );
    c.check("identity issuer add (firebase)", added.is_ok(), format!("{added:?}"));
    let token = {
        let mut h = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::ES256);
        h.kid = Some("ka".into());
        let t = now();
        let claims = json!({ "iss": ISS, "aud": AUD, "sub": "fb-uid-ada", "email": "ada-trial@example.com", "email_verified": true, "iat": t, "exp": t + 3600 });
        jsonwebtoken::encode(&h, &claims, &jsonwebtoken::EncodingKey::from_ec_pem(KEY_A.as_bytes()).expect("test key")).expect("sign")
    };
    let phone_claims = match issuers::verify(APP, &svc, &token, now()) {
        Ok(v) => v.claims,
        Err(r) => {
            c.check("the phone's token verifies", false, format!("{r:?}"));
            json!({})
        }
    };
    c.check("the phone's token maps to Ada by email (sub stays the issuer's)", phone_claims["email"] == "ada-trial@example.com" && phone_claims["sub"] == "fb-uid-ada", &phone_claims);

    // ── 5. Storage: buckets and bytes from the project's Storage API ──
    let objs: Objects = Arc::new(Mutex::new(BTreeMap::new()));
    {
        let mut g = objs.lock().unwrap();
        for (bk, name, len) in [("photos", format!("{ORG_A}/job1/roof.jpg"), 3000usize), ("photos", format!("{ORG_B}/job3/pipe.jpg"), 2000), ("avatars", format!("{ADA}/me.png"), 100)] {
            let bytes = object_bytes(&name, len);
            g.insert((bk.to_string(), name), bytes);
        }
    }
    let src_key = "trial-src-service-key";
    let base = storage_source(objs.clone(), src_key).await;
    let sctx = storage_ops::Ctx {
        app_id: APP.into(),
        target: storage_bind::authenticator_target(&cfg).expect("storage target"),
        bytes: storage_bytes::ByteStore::for_app(APP),
    };
    match storage_import::run(sctx.clone(), storage_import::Source { base, key: src_key.into() }, storage_import::Opts { buckets: vec![], concurrency: 2 }).await {
        Ok(s) => c.check("storage import: 2 buckets, 3 objects copied and checked, none failed", s.buckets == 2 && s.copied == 3 && s.failed == 0, format!("{s:?}")),
        Err(e) => c.check("storage import", false, format!("{e:?}")),
    }
    let kept = b.su(DST_PORT, DB, &format!("SELECT owner FROM storage.objects WHERE name = '{ORG_A}/job1/roof.jpg';"));
    c.check("storage import: the dump's row keeps its owner", kept == BO, &kept);

    // ── 6. the policy drill ──
    let person = |id: &str, email: &str| json!({ "sub": id, "role": "authenticated", "aud": "authenticated", "email": email });
    let identities = vec![
        drill_http::Identity { label: "service".into(), caller: pool::Caller { role: pool::DbRole::Service, claims: json!({"role": "service_role"}) } },
        drill_http::Identity { label: "anon".into(), caller: pool::Caller { role: pool::DbRole::Anon, claims: json!({"role": "anon"}) } },
        drill_http::Identity { label: "user:ada".into(), caller: pool::Caller { role: pool::DbRole::Authenticated, claims: person(ADA, "ada-trial@example.com") } },
        drill_http::Identity { label: "user:bo".into(), caller: pool::Caller { role: pool::DbRole::Authenticated, claims: person(BO, "bo-trial@example.com") } },
        drill_http::Identity { label: "user:cy".into(), caller: pool::Caller { role: pool::DbRole::Authenticated, claims: person(CY, "cy-trial@example.com") } },
        drill_http::Identity { label: "phone:ada".into(), caller: pool::Caller { role: pool::DbRole::Authenticated, claims: phone_claims.clone() } },
    ];
    // The HTTP pass: the source through the same grammar as the copy.
    let mut src_cfg = cfg.clone();
    src_cfg.app_id = "fieldtrial-source".into();
    src_cfg.database = SRC_DB.into();
    pool::set_test_target(
        &src_cfg.app_id,
        pool::Target { host: "127.0.0.1".into(), port: SRC_PORT, db: SRC_DB.into(), user: "authenticator".into(), password: SRC_AUTH_PW.into(), size: 2 },
    );
    let ours = drill_http::k2_side(&cfg, &identities).await;
    let theirs = drill_http::k2_side(&src_cfg, &identities).await;
    match (ours, theirs) {
        (Ok(ours), Ok(theirs)) => {
            // K2's own two tables are sealed and only on K2's side.
            let ours: Vec<drill_http::Probe> = ours.into_iter().filter(|p| !p.table.starts_with("_k2_")).collect();
            let d = drill_http::differences(&ours, &theirs);
            c.check("drill HTTP pass: every table and view, as all six, answers as on the source", d.is_empty(), d.join("\n"));
            let total = |t: &str, who: &str| ours.iter().find(|p| p.table == t && p.identity == who).and_then(|p| p.total);
            c.check(
                "drill bites: jobs as Ada 2, Cy 1, anon 0, the service role 3",
                (total("jobs", "user:ada"), total("jobs", "user:cy"), total("jobs", "anon"), total("jobs", "service")) == (Some(2), Some(1), Some(0), Some(3)),
                format!("{:?}", ours.iter().filter(|p| p.table == "jobs").collect::<Vec<_>>()),
            );
            c.check("drill: the phone's queue by email (Ada's 0 rows, as on the source)", total("device_queue", "phone:ada") == Some(0), format!("{:?}", total("device_queue", "phone:ada")));
            c.check("drill: twelve tables and two views read", ours.iter().filter(|p| p.identity == "service").count() == 14, ours.len());
        }
        (a, b2) => c.check("drill HTTP pass ran on both sides", false, format!("{:?} / {:?}", a.err(), b2.err())),
    }
    // The SQL pass: helpers, writes and refusals, the same on both sides.
    let statements: Vec<String> = vec![
        format!("SELECT public.is_member('{ORG_A}'), public.is_admin('{ORG_A}');"),
        format!("INSERT INTO public.jobs (org_id, title) VALUES ('{ORG_A}', 'drill job') RETURNING org_id, created_by;"),
        "INSERT INTO public.device_queue (client_id) VALUES ('dddddddd-0000-4000-8000-0000000000e1') RETURNING user_email;".into(),
        format!("UPDATE public.invoices SET approved_by = auth.uid() WHERE org_id = '{ORG_A}' RETURNING id;"),
        "SELECT count(*) FROM public.audit_log;".into(),
        "SELECT public.revoke_user_sessions(auth.uid());".into(),
        "SELECT count(*) FROM storage.objects WHERE bucket_id = 'photos';".into(),
    ];
    let mut sql_diffs = Vec::new();
    for who in &identities {
        let role = match who.caller.role {
            pool::DbRole::Service => "service_role",
            pool::DbRole::Anon => "anon",
            pool::DbRole::Authenticated => "authenticated",
        };
        for st in &statements {
            let mine = shown(&as_login(DST_PORT, DB, &authn, &authn_pw, &tx(role, &who.caller.claims, st, false)));
            let src = shown(&as_login(SRC_PORT, SRC_DB, "authenticator", SRC_AUTH_PW, &tx(role, &who.caller.claims, st, false)));
            if mine != src {
                sql_diffs.push(format!("{} {st}\n  copy:   {mine}\n  source: {src}", who.label));
            }
        }
    }
    c.check("drill SQL pass: helpers, writes, refusals and the service-only function answer as on the source", sql_diffs.is_empty(), sql_diffs.join("\n"));
    let cy_write = shown(&as_login(DST_PORT, DB, &authn, &authn_pw, &tx("authenticated", &person(CY, "cy-trial@example.com"), &format!("INSERT INTO public.jobs (org_id, title) VALUES ('{ORG_A}', 'not mine');"), false)));
    c.check("drill bite: Cy can't add a job to Ada's org", cy_write.contains("row-level security"), &cy_write);

    // ── 7. the doors, as the App calls them ──
    let ctx = door::Ctx { cfg: cfg.clone(), service_id: svc.clone(), ingress: door::Ingress::Link };
    let pk = door::publishable_key(&svc);
    let ada_pass = k2_core::skin::create_app_session_token(&username(ADA), &svc).expect("Ada's session").raw;
    let bo_pass = k2_core::skin::create_app_session_token(&username(BO), &svc).expect("Bo's session").raw;
    let cy_pass = k2_core::skin::create_app_session_token(&username(CY), &svc).expect("Cy's session").raw;
    let bearer = |p: &str| format!("Bearer {p}");
    let (ada_b, cy_b) = (bearer(&ada_pass), bearer(&cy_pass));
    let as_ada: Vec<(&str, &str)> = vec![("apikey", pk.as_str()), ("Authorization", ada_b.as_str()), ("Prefer", "return=representation")];
    let as_cy: Vec<(&str, &str)> = vec![("apikey", pk.as_str()), ("Authorization", cy_b.as_str()), ("Prefer", "return=representation")];
    // textSearch first (the writes below add a "leak").
    let a = door_call(&ctx, "GET", "/rest/v1/inspections?select=id&search=wfts(english).leak&order=id", &as_ada, "").await;
    c.check("textSearch as Ada: her org's leak only", a.status == 200 && ids(&a.body) == vec![1], format!("{} {}", a.status, a.body));
    let a = door_call(&ctx, "GET", "/rest/v1/inspections?select=id&search=wfts(english).leak&order=id", &as_cy, "").await;
    c.check("textSearch as Cy: his org's leak only", a.status == 200 && ids(&a.body) == vec![3], format!("{} {}", a.status, a.body));
    for (table, body) in [
        ("sites", json!({"org_id": ORG_A, "name": "Drill yard"})),
        ("jobs", json!({"org_id": ORG_A, "site_id": 1, "title": "Drill job"})),
        ("job_notes", json!({"job_id": 1, "body": "drill note"})),
        ("inspections", json!({"job_id": 1, "summary": "drill leak check"})),
        ("photos", json!({"job_id": 1, "storage_path": format!("{ORG_A}/job1/drill.jpg")})),
        ("device_queue", json!({"client_id": QUEUE_ID, "payload": {"n": 1}})),
    ] {
        let a = door_call(&ctx, "POST", &format!("/rest/v1/{table}"), &as_ada, &body.to_string()).await;
        c.check(&format!("a write as Ada through /rest/v1/{table}: 201"), a.status == 201, format!("{} {}", a.status, a.body));
    }
    let minimal: Vec<(&str, &str)> = vec![("apikey", pk.as_str()), ("Authorization", ada_b.as_str()), ("Prefer", "return=minimal")];
    let a = door_call(&ctx, "POST", "/rest/v1/audit_log", &minimal, &json!({"action": "drill"}).to_string()).await;
    c.check("a write as Ada to the insert-only audit log (return=minimal): 201", a.status == 201, format!("{} {}", a.status, a.body));
    let a = door_call(&ctx, "POST", "/rest/v1/device_queue", &as_ada, &json!({"client_id": QUEUE_ID, "payload": {"n": 1}}).to_string()).await;
    c.check("the offline queue's replay: 409 23505, as on Supabase", a.status == 409 && a.body["code"] == "23505", format!("{} {}", a.status, a.body));
    let a = door_call(&ctx, "POST", "/rest/v1/jobs", &as_cy, &json!({"org_id": ORG_A, "title": "not mine"}).to_string()).await;
    c.check("RLS through the door: Cy's write to Ada's org is 403 42501", a.status == 403 && a.body["code"] == "42501", format!("{} {}", a.status, a.body));
    let row = b.su(DST_PORT, DB, "SELECT created_by FROM public.jobs WHERE title = 'Drill job';");
    c.check("the door's write ran as Ada (created_by = auth.uid())", row == ADA, &row);

    // ── 8a. T2: generateLink hands the link back and mails nothing ──
    let (_, links_key) = k2_core::api_keys::create_app_key("links", &svc, r#"{"scopes":["service","links"]}"#).expect("links key");
    // The link is built on the App's public address: this test's App has
    // none on the link, so the call goes to the public host (Host:
    // fieldtrial.example) with the server key allowed there for it.
    let mut pub_cfg = cfg.clone();
    pub_cfg.service_key_public = true;
    let pub_ctx = door::Ctx { cfg: pub_cfg, service_id: svc.clone(), ingress: door::Ingress::Public { visitor: None } };
    let a = door_call(&pub_ctx, "POST", "/auth/v1/admin/generate_link", &[("apikey", links_key.as_str())], &json!({"type": "recovery", "email": "bo-trial@example.com"}).to_string()).await;
    let link = a.body["action_link"].as_str().unwrap_or("").to_string();
    c.check("T2: generateLink (recovery) answers the link and its hashed token for the App to mail", a.status == 200 && !link.is_empty() && a.body["hashed_token"].is_string(), format!("{} {}", a.status, a.body));

    // ── 8b. T3: no App cron on the copy ──
    let crons: i64 = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.query_row("SELECT count(*) FROM app_cron WHERE app_id = ?1", [APP], |r| r.get(0)).unwrap()
    };
    c.check("T3: the copy has no App cron", crons == 0, crons);

    // ── 8c. T5: a migration from CI, through the App's migrate key ──
    let (_, mig_key) = k2_core::api_keys::create_app_key("ci", &svc, r#"{"scopes":["migrate"]}"#).expect("migrate key");
    let path = format!("/v1/apps/{svc}/db/migrate");
    let migrate = |version: &str, name: &str, sql: &str| {
        let body = json!({ "version": version, "name": name, "sql": sql }).to_string();
        crate::sql::routes::with_test_ops(b, || crate::apps::app_key_routes::handle(&path, true, Some(mig_key.as_str()), body.as_bytes(), &HashMap::new()))
    };
    let r = migrate("20261124120000", "job_priority", "BEGIN;\nALTER TABLE public.jobs ADD COLUMN priority int NOT NULL DEFAULT 0;\nCOMMIT;\n");
    c.check("T5: a CI migration through the migrate key: 200", r.status.starts_with("200"), &r.body);
    let both = b.su(DST_PORT, DB, "SELECT (SELECT count(*) FROM _k2_migrations WHERE version = '20261124120000_job_priority') || '/' || \
        (SELECT count(*) FROM supabase_migrations.schema_migrations WHERE version = '20261124120000' AND name = 'job_priority') || '/' || \
        (SELECT count(*) FROM information_schema.columns WHERE table_name = 'jobs' AND column_name = 'priority');");
    c.check("T5: it is in both ledgers and applied", both == "1/1/1", &both);
    let again = migrate("20261124120000", "job_priority", "BEGIN;\nALTER TABLE public.jobs ADD COLUMN priority int NOT NULL DEFAULT 0;\nCOMMIT;\n");
    c.check("T5: the same migration again is a no-op", again.status.starts_with("200") && again.body.contains("\"noop\":true"), &again.body);
    let role = migrate("20261124120100", "make_role", "CREATE ROLE sneaky;");
    c.check("T5: CREATE ROLE is refused (usage)", role.status.starts_with("400") && role.body.contains("CREATE ROLE"), &role.body);
    let broken = migrate("20261124120200", "half", "CREATE TABLE public.half (x int);\nSELECT no_such_function();\n");
    c.check("T5: a failing migration answers Postgres's error", !broken.status.starts_with("200") && broken.body.contains("no_such_function"), &broken.body);
    let left = b.su(DST_PORT, DB, "SELECT to_regclass('public.half') IS NULL AND NOT EXISTS (SELECT 1 FROM _k2_migrations WHERE version LIKE '20261124120200%') \
        AND NOT EXISTS (SELECT 1 FROM supabase_migrations.schema_migrations WHERE version = '20261124120200');");
    c.check("T5: and changes nothing (no table, no ledger row)", left == "t", &left);
    // A COMMIT an escaped quote would hide from a text splitter is found
    // by Postgres's own parse: refused before anything runs, so nothing is
    // half-applied.
    let hidden = migrate("20261124120210", "hidden_commit", "CREATE TABLE public.half_a (x int);\nSELECT E'\\'';\nCOMMIT;\nCREATE TABLE public.half_b (x int);\n");
    c.check("T5: a COMMIT behind E'\\'' is refused (400)", hidden.status.starts_with("400") && hidden.body.contains("runs as one transaction"), &hidden.body);
    let left = b.su(DST_PORT, DB, "SELECT to_regclass('public.half_a') IS NULL AND to_regclass('public.half_b') IS NULL AND NOT EXISTS (SELECT 1 FROM _k2_migrations WHERE version LIKE '20261124120210%');");
    c.check("T5: and nothing of it is applied or recorded", left == "t", &left);
    // psql's meta-commands are never read: the text goes to Postgres as is,
    // so `\!` (a shell command on the server under psql) and `\o` are
    // Postgres's syntax error, nothing runs and nothing is recorded (the
    // bite: through psql the file appears).
    let marker = std::env::temp_dir().join(format!("k2-trial-meta-{}", std::process::id()));
    let _ = std::fs::remove_file(&marker);
    let meta_sql = format!("CREATE TABLE public.meta_t (x int);\n\\! touch {}\n\\o {}.out\nSELECT 1;\n", marker.display(), marker.display());
    let meta = migrate("20261124120300", "meta", &meta_sql);
    c.check("T5: a psql meta-command is Postgres's syntax error", !meta.status.starts_with("200") && meta.body.contains("syntax error"), &meta.body);
    c.check("T5: and runs nothing on the server", !marker.exists() && !std::path::Path::new(&format!("{}.out", marker.display())).exists(), marker.display().to_string());
    let left = b.su(DST_PORT, DB, "SELECT to_regclass('public.meta_t') IS NULL AND NOT EXISTS (SELECT 1 FROM _k2_migrations WHERE version LIKE '20261124120300%');");
    c.check("T5: and changes nothing", left == "t", &left);
    // Database- and role-wide settings stay as K2 set them: ALTER
    // DATABASE/ROLE … SET is refused by statement type (400, nothing runs),
    // and the same change made through DO … EXECUTE or a function rolls
    // the whole migration back. A migration that names
    // standard_conforming_strings or backslash_quote is refused before
    // that (usage, the setting named), so either refusal counts for the
    // statement rows; the indirect rows change work_mem, which only the
    // settings check can see.
    let refused_setting = |body: &str| {
        body.contains("can't change database- or role-wide settings")
            || (body.contains("\"code\":\"usage\"")
                && (body.contains("migrations can't set standard_conforming_strings") || body.contains("migrations can't set backslash_quote")))
    };
    let settings = || {
        b.su(
            DST_PORT,
            DB,
            "SELECT coalesce(string_agg(s.setdatabase::text || '/' || s.setrole::text || '=' || array_to_string(s.setconfig, ','), ';' ORDER BY s.setdatabase, s.setrole), '') \
             FROM pg_db_role_setting s WHERE s.setdatabase IN (0, (SELECT oid FROM pg_database WHERE datname = current_database()));",
        )
    };
    let before = settings();
    for (v, n, sql) in [
        ("20261124120400", "scs_off", format!("ALTER DATABASE {DB} SET standard_conforming_strings = off;")),
        ("20261124120401", "bq_on", "CREATE TABLE public.bq_t (x int);\nALTER ROLE CURRENT_USER SET backslash_quote = on;".to_string()),
        ("20261124120402", "role_in_db", format!("ALTER ROLE {migrator} IN DATABASE {DB} SET standard_conforming_strings TO off;")),
        ("20261124120403", "reset_all", format!("ALTER DATABASE {DB} RESET ALL;")),
    ] {
        let r = migrate(v, n, &sql);
        c.check(&format!("T5: {n}: ALTER … SET is refused (400) through the migrate key"), r.status.starts_with("400") && refused_setting(&r.body), &r.body);
    }
    let dodge = migrate(
        "20261124120404",
        "via_execute",
        "CREATE TABLE public.dodge_t (x int);\nDO $$ BEGIN EXECUTE format('ALTER DATABASE %I SET work_mem = %L', current_database(), '64kB'); END $$;",
    );
    c.check("T5: the same change through DO … EXECUTE rolls the migration back", !dodge.status.starts_with("200") && dodge.body.contains("can't change database- or role-wide settings"), &dodge.body);
    let via_fn = migrate(
        "20261124120405",
        "via_function",
        "CREATE FUNCTION public.k2_trial_set() RETURNS void LANGUAGE plpgsql AS $f$ BEGIN EXECUTE 'ALTER ROLE ' || quote_ident(current_user) || ' SET work_mem = ''64kB'''; END $f$;\nSELECT public.k2_trial_set();",
    );
    c.check("T5: and through a function", !via_fn.status.starts_with("200") && via_fn.body.contains("can't change database- or role-wide settings"), &via_fn.body);
    // The two trigger bodies build the setting's name at run time, so the
    // up-front text rule (checked below on its own) doesn't refuse them and
    // these rows reach the deferred-trigger refusals they are about.
    // A constraint trigger made DEFERRABLE INITIALLY DEFERRED would run at
    // COMMIT, after the check: K2 fires every deferred trigger first, so
    // its settings change is seen and rolled back.
    let late = migrate(
        "20261124120409",
        "deferred_trigger",
        "CREATE TABLE public.late_t (x int);\n\
         CREATE FUNCTION public.k2_trial_late() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN \
           EXECUTE format('ALTER DATABASE %I SET %s = off', current_database(), 'standard_' || 'conforming_strings'); RETURN NULL; END $f$;\n\
         CREATE CONSTRAINT TRIGGER k2_trial_late AFTER INSERT ON public.late_t DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.k2_trial_late();\n\
         INSERT INTO public.late_t VALUES (1);\n",
    );
    c.check(
        "T5: a deferred trigger turning standard_conforming_strings off rolls the migration back",
        !late.status.starts_with("200") && late.body.contains("can't change database- or role-wide settings"),
        &late.body,
    );
    // The re-deferring pair: when K2 fires it, the trigger defers again and
    // queues itself once more, to change the setting at COMMIT, after the
    // check. A user-defined deferrable constraint trigger is refused
    // outright, so nothing of it stays.
    let redefer = migrate(
        "20261124120430",
        "redefer_pair",
        "CREATE TABLE public.redefer_t (x int);\n\
         CREATE FUNCTION public.k2_trial_redefer() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN \
           IF NEW.x < 2 THEN SET CONSTRAINTS ALL DEFERRED; INSERT INTO public.redefer_t VALUES (NEW.x + 1); \
           ELSE EXECUTE format('ALTER DATABASE %I SET %s = off', current_database(), 'standard_' || 'conforming_strings'); END IF; RETURN NULL; END $f$;\n\
         CREATE CONSTRAINT TRIGGER k2_trial_redefer AFTER INSERT ON public.redefer_t DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.k2_trial_redefer();\n\
         INSERT INTO public.redefer_t VALUES (1);\n",
    );
    c.check(
        "T5: a trigger that defers itself again is refused (a deferrable constraint trigger)",
        !redefer.status.starts_with("200") && redefer.body.contains("deferrable constraint trigger") && redefer.body.contains("redefer_t.k2_trial_redefer"),
        &redefer.body,
    );
    let left = b.su(
        DST_PORT,
        DB,
        "SELECT to_regclass('public.redefer_t') IS NULL AND to_regprocedure('public.k2_trial_redefer()') IS NULL \
         AND NOT EXISTS (SELECT 1 FROM _k2_migrations WHERE version LIKE '20261124120430%');",
    );
    c.check("T5: and nothing of the re-deferring pair stays", left == "t", &left);
    // The text rule on its own: the setting spelled out in a migration is
    // refused before anything runs (usage, the setting named).
    let plain = migrate(
        "20261124120432",
        "scs_spelled_out",
        "CREATE TABLE public.plain_t (x int);\nDO $$ BEGIN EXECUTE format('ALTER DATABASE %I SET standard_conforming_strings = off', current_database()); END $$;",
    );
    c.check(
        "T5: a migration that spells out standard_conforming_strings is refused up front (400, usage)",
        plain.status.starts_with("400") && plain.body.contains("\"code\":\"usage\"") && plain.body.contains("migrations can't set standard_conforming_strings"),
        &plain.body,
    );
    let plain_left = b.su(
        DST_PORT,
        DB,
        "SELECT to_regclass('public.plain_t') IS NULL AND NOT EXISTS (SELECT 1 FROM _k2_migrations WHERE version LIKE '20261124120432%');",
    );
    c.check("T5: and nothing of the spelled-out migration applied", plain_left == "t", &plain_left);
    let scs = b.su(DST_PORT, DB, "SHOW standard_conforming_strings;");
    c.check("T5: standard_conforming_strings is still on after it", scs == "on", &scs);
    // A foreign key DEFERRABLE INITIALLY DEFERRED is Postgres's own check
    // (internal triggers): it still applies.
    let fk = migrate(
        "20261124120431",
        "deferred_fk",
        "CREATE TABLE public.fk_parent (id int PRIMARY KEY);\n\
         CREATE TABLE public.fk_child (pid int REFERENCES public.fk_parent (id) DEFERRABLE INITIALLY DEFERRED);\n\
         INSERT INTO public.fk_child VALUES (1);\nINSERT INTO public.fk_parent VALUES (1);\n",
    );
    c.check("T5: a deferred foreign key still applies", fk.status.starts_with("200"), &fk.body);
    // The migration brings its own md5() (answering the md5 K2 read before
    // it began), changes a stored setting through DO … EXECUTE and leaves
    // its schema first in search_path. K2's check reads pg_catalog's names
    // only, so the migration still rolls back.
    let k2_md5 = b.su(DST_PORT, DB, &format!("{};", crate::sql::ops::SETTINGS_MD5_SQL));
    let own_md5 = migrate(
        "20261124120406",
        "own_md5",
        &format!(
            "CREATE SCHEMA stw;\nCREATE FUNCTION stw.md5(text) RETURNS text LANGUAGE sql AS $f$ SELECT '{k2_md5}'::text $f$;\n\
             DO $$ BEGIN EXECUTE format('ALTER DATABASE %I SET work_mem = %L', current_database(), '64kB'); END $$;\n\
             SET search_path = stw, pg_catalog, public;\n"
        ),
    );
    c.check(
        "T5: its own md5() and search_path don't hide a settings change (rolled back)",
        !own_md5.status.starts_with("200") && own_md5.body.contains("can't change database- or role-wide settings"),
        &own_md5.body,
    );
    let after = settings();
    c.check("T5: the stored settings didn't move", after == before, format!("{before} -> {after}"));
    let left = b.su(
        DST_PORT,
        DB,
        "SELECT to_regclass('public.bq_t') IS NULL AND to_regclass('public.dodge_t') IS NULL AND to_regprocedure('public.k2_trial_set()') IS NULL AND to_regnamespace('stw') IS NULL \
         AND to_regclass('public.late_t') IS NULL AND to_regprocedure('public.k2_trial_late()') IS NULL \
         AND NOT EXISTS (SELECT 1 FROM _k2_migrations WHERE version LIKE '2026112412040%');",
    );
    c.check("T5: nothing of them was applied or recorded", left == "t", &left);
    let scs = b.su(DST_PORT, DB, "SHOW standard_conforming_strings;");
    c.check("T5: a new connection still reads standard_conforming_strings on", scs == "on", &scs);
    // Time and lock caps (shortened here: 3 s for the migration, 1 s for a
    // lock wait). A migration that turns statement_timeout off is still
    // stopped at K2's cap, and nothing of it stays.
    crate::sql::ops::set_test_caps(Some((Duration::from_secs(3), Duration::from_secs(1))));
    let t0 = std::time::Instant::now();
    let slow = migrate("20261124120500", "slow", "SET statement_timeout = 0;\nCREATE TABLE public.slow_t (x int);\nSELECT pg_sleep(20);\n");
    let took = t0.elapsed();
    c.check("T5: a migration past the time cap is stopped", !slow.status.starts_with("200") && slow.body.contains("ran past 3 s"), &slow.body);
    c.check("T5: at the cap, not after the work", took < Duration::from_secs(15), format!("{took:?}"));
    // A lock another session holds: the statement waits at most the lock cap.
    let holder = std::thread::spawn(move || b.su(DST_PORT, DB, "BEGIN; LOCK TABLE public.jobs IN ACCESS EXCLUSIVE MODE; SELECT pg_sleep(6); COMMIT;"));
    std::thread::sleep(Duration::from_millis(1500));
    let t0 = std::time::Instant::now();
    let locked = migrate("20261124120501", "lock_wait", "ALTER TABLE public.jobs ADD COLUMN lock_wait int;\n");
    let took = t0.elapsed();
    c.check("T5: a migration that waits past the lock cap fails", !locked.status.starts_with("200") && locked.body.contains("lock timeout"), &locked.body);
    c.check("T5: at the lock cap, not when the lock ends", took < Duration::from_secs(4), format!("{took:?}"));
    let _ = holder.join();
    crate::sql::ops::set_test_caps(None);
    let left = b.su(
        DST_PORT,
        DB,
        "SELECT to_regclass('public.slow_t') IS NULL AND NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name = 'jobs' AND column_name = 'lock_wait') \
         AND NOT EXISTS (SELECT 1 FROM _k2_migrations WHERE version LIKE '2026112412050%');",
    );
    c.check("T5: nothing of either was applied or recorded", left == "t", &left);
    let other = migrate("20261124120000", "job_priority", "SELECT 1;");
    c.check("T5: other SQL under a recorded version is 409 checksum_mismatch", other.status.starts_with("409") && other.body.contains("checksum_mismatch"), &other.body);
    let (_, svc_key) = k2_core::api_keys::create_app_key("srv", &svc, r#"{"scopes":["service"]}"#).expect("server key");
    let nokey = crate::sql::routes::with_test_ops(b, || {
        crate::apps::app_key_routes::handle(&path, true, Some(svc_key.as_str()), json!({"version": "1", "name": "x", "sql": "SELECT 1;"}).to_string().as_bytes(), &HashMap::new())
    });
    c.check("T5: the server key can't migrate (the same 404 as no key)", nokey.status.starts_with("404"), &nokey.body);

    // ── 8d. revoke_user_sessions(): a person signed out from SQL ──
    if CHECK_REVOKE_USER_SESSIONS {
        let wrote = crate::sql::routes::with_test_ops(b, || sessions_sync::write(DB, true));
        c.check("auth.sessions written from the live sessions", wrote.is_ok(), format!("{wrote:?}"));
        let svc_claims = json!({"role": "service_role"});
        let listed = b.su(DST_PORT, DB, &format!("SELECT count(*) > 0 FROM auth.sessions WHERE user_id = '{BO}';"));
        c.check("auth.sessions lists Bo's session", listed == "t", &listed);
        // No App role reads or deletes the list directly, the service role
        // included: only the App's own SECURITY DEFINER function (the
        // migrator's), as revoke_user_sessions() below.
        for role in ["service_role", "authenticated", "anon"] {
            let claims = if role == "authenticated" { json!({"role": role, "sub": BO}) } else { json!({"role": role}) };
            let read = shown(&as_login(DST_PORT, DB, &authn, &authn_pw, &tx(role, &claims, "SELECT count(*) FROM auth.sessions;", false)));
            c.check(&format!("{role} can't read auth.sessions directly"), read.contains("permission denied"), &read);
            let del = shown(&as_login(DST_PORT, DB, &authn, &authn_pw, &tx(role, &claims, &format!("DELETE FROM auth.sessions WHERE user_id = '{BO}';"), true)));
            c.check(&format!("{role} can't delete from auth.sessions directly"), del.contains("permission denied"), &del);
        }
        let revoked = shown(&as_login(DST_PORT, DB, &authn, &authn_pw, &tx("service_role", &svc_claims, &format!("SELECT public.revoke_user_sessions('{BO}');"), true)));
        c.check("revoke_user_sessions(Bo) runs as on Supabase", !revoked.starts_with("ERR"), &revoked);
        let drained = crate::sql::routes::with_test_ops(b, || sessions_sync::drain(DB));
        c.check("the drain carries the sign-out out", drained.as_ref().is_ok_and(|d| d.signouts >= 1 && d.ended >= 1), format!("{drained:?}"));
        c.check("Bo's session has ended", k2_core::skin::resolve_skin_token(&bo_pass).is_none(), "still live");
        let bo_b = bearer(&bo_pass);
        let a = door_call(&ctx, "GET", "/rest/v1/jobs?select=id", &[("apikey", pk.as_str()), ("Authorization", bo_b.as_str())], "").await;
        c.check("and the door refuses his pass at once (401)", a.status == 401, format!("{} {}", a.status, a.body));
        c.check("Ada's session is untouched", k2_core::skin::resolve_skin_token(&ada_pass).is_some(), "ended");
    }

    let _ = std::fs::remove_dir_all(&ws_dir);
    issuers::set_fetcher(None);
    assert!(c.0.is_empty(), "{} check(s) failed:\n{}", c.0.len(), c.0.join("\n"));
}
