-- 0350: the guided tours' progress (plan-guided-tours-v1, 0.47.1). One
-- row per person and tour, made when the person starts it. The person
-- key is the one `first_run_person` uses (`People::person_key`). `step`
-- is a plain index (the tour's steps live in the app); `started_at` is
-- the first start, `stopped_at` the last "Stop tour" (cleared when it
-- goes on), `finished_at` the last time it was taken to the end. Times
-- are unix seconds. Tours are not setup rows: they never hold the
-- setup list's `finished`. "Start setup again" deletes the person's
-- rows. The store is `crate::first_run`.
CREATE TABLE IF NOT EXISTS first_run_tour (
    person_key  TEXT NOT NULL,
    tour_id     TEXT NOT NULL,
    step        INTEGER NOT NULL DEFAULT 0,
    started_at  INTEGER,
    stopped_at  INTEGER,
    finished_at INTEGER,
    PRIMARY KEY (person_key, tour_id)
);
