-- 0351: second-step sign-in factors (plan-sso-hydra-mfa F0, 0.47.2).
--
-- References and metadata only. A TOTP seed lives in the vault (system
-- namespace, scope `engine:auth-factors`, entry `totp.<factor id>`,
-- delivery none); this table holds the entry's name, never the seed.
-- Recovery codes are kept as HMAC-SHA256 digests under a key that is also
-- in the vault (`recovery-key`), bound to the subject: a copy of this
-- database alone gives neither seeds nor codes. `key_id` is that key's
-- fingerprint: a code made under a key the vault no longer holds is told
-- apart from a wrong code (and the person is asked for a new set).
--
-- A subject is a Connect login (`connect`, scope '', id = the login's id)
-- or an App user (`app_user`, scope = the App's service id, id = the
-- principal id). One active and at most one pending TOTP factor per
-- subject. `last_step` is the last accepted TOTP time step: a code is
-- accepted only for a later step (the replay guard).
--
-- No CHECK on kind, method or status: a later build adds methods
-- (passkeys) without a table rebuild; the store validates every value.
-- Nothing reads these tables yet (dark until M1 / U1). The store is
-- `crate::auth_factors`. Safe to run again (IF NOT EXISTS).
CREATE TABLE IF NOT EXISTS auth_factors (
    id            TEXT PRIMARY KEY NOT NULL,
    subject_kind  TEXT NOT NULL,
    subject_scope TEXT NOT NULL DEFAULT '',
    subject_id    TEXT NOT NULL,
    method        TEXT NOT NULL,
    status        TEXT NOT NULL,
    secret_ref    TEXT NOT NULL,
    created_at    INTEGER NOT NULL,
    confirmed_at  INTEGER,
    last_step     INTEGER,
    last_used_at  INTEGER
);
--> statement-breakpoint
CREATE UNIQUE INDEX IF NOT EXISTS auth_factors_one_per_status
    ON auth_factors (subject_kind, subject_scope, subject_id, method, status);
--> statement-breakpoint
CREATE TABLE IF NOT EXISTS auth_recovery_codes (
    subject_kind  TEXT NOT NULL,
    subject_scope TEXT NOT NULL DEFAULT '',
    subject_id    TEXT NOT NULL,
    digest        TEXT NOT NULL,
    key_id        TEXT NOT NULL,
    created_at    INTEGER NOT NULL,
    used_at       INTEGER,
    PRIMARY KEY (subject_kind, subject_scope, subject_id, digest)
);
