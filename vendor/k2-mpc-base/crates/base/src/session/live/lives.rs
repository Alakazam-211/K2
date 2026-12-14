//! The id a connection goes by ([`Joined::wire_id`]): never another connection's, in the doc's
//! whole life, though a writer goes from one connection of a person to the next (`writers.rs`).
//! What a client reads its own changes by, so a tab that slept past its writer's park never takes
//! the next holder's changes for its own lost one. The marks behind it: `store/lives.rs`.

use std::collections::BTreeMap;

use super::*;
use crate::store::NewLife;

/// The session's marks, and what the writers' last connections were told.
#[derive(Debug, Default)]
pub(super) struct Lives {
    /// (writer, from this version on) → the connection's id; 0: one nobody knows any more.
    marks: BTreeMap<(ClientId, Seq), ClientId>,
    /// Each writer's last connection in this load: its lease's token and its id.
    told: HashMap<ClientId, (u64, ClientId)>,
}

impl Lives {
    pub(super) fn load(store: &DocStore, id: DocId) -> Result<Self> {
        let marks = store.life_marks(id)?.into_iter();
        Ok(Self {
            marks: marks.map(|(c, v, told)| ((c, v), told)).collect(),
            told: HashMap::new(),
        })
    }

    /// The connection that made writer `c`'s change at version `v`: its id, or 0 when it isn't known
    /// any more. A writer with no mark has had one connection that typed: its own id.
    pub(super) fn at(&self, c: ClientId, v: Seq) -> ClientId {
        self.marks
            .range((c, 0)..=(c, v))
            .next_back()
            .map_or(c, |(_, told)| *told)
    }

    /// Whether `c` is an id a connection of this doc has gone by.
    pub(super) fn names(&self, c: ClientId) -> bool {
        self.marks.values().any(|t| *t == c) || self.told.values().any(|(_, t)| *t == c)
    }

    /// The mark a change after `version` by a connection that goes by `told` writes: `None` when
    /// the writer's changes are that connection's already.
    pub(super) fn mark(
        &self,
        writer: ClientId,
        told: ClientId,
        version: Seq,
        window: u64,
    ) -> Option<NewLife> {
        (self.at(writer, Seq::MAX) != told).then(|| NewLife {
            writer,
            told,
            past: self.past(version + 1, window),
        })
    }

    /// `new`'s mark landed at version `first`.
    pub(super) fn landed(&mut self, first: Seq, new: NewLife) {
        for (c, v, to) in new.past {
            match to {
                Some(told) => self.marks.insert((c, v), told),
                None => self.marks.remove(&(c, v)),
            };
        }
        self.marks.insert((new.writer, first), new.told);
    }

    /// The marks whose every change is older than any the live window answers for once the doc is
    /// at `version`: per writer its oldest one goes to 0, the others go.
    fn past(&self, version: Seq, window: u64) -> Vec<(ClientId, Seq, Option<ClientId>)> {
        // the plant: no mark is ever dropped
        if crate::beta_plant::planted("life-marks-never-dropped") {
            return Vec::new();
        }
        let first = version.saturating_sub(window) + 1;
        let mut out = Vec::new();
        let mut oldest = None;
        let mut it = self.marks.iter().peekable();
        while let Some((&(c, v), &told)) = it.next() {
            // its changes end where the writer's next mark starts
            let ends = it
                .peek()
                .filter(|((n, _), _)| *n == c)
                .map(|((_, e), _)| *e);
            if !ends.is_some_and(|e| e <= first) {
                continue;
            }
            match oldest == Some(c) {
                true => out.push((c, v, None)),
                false if told != 0 => out.push((c, v, Some(0))),
                false => {}
            }
            oldest = Some(c);
        }
        out
    }
}

impl Session {
    /// Whether `c` is taken in this doc, as a writer or as a connection's id: no new one is
    /// either (the store's owner rows are the caller's to ask).
    pub(super) fn id_taken(st: &State, c: ClientId) -> bool {
        st.members.iter().any(|m| m.client == c || m.wire == c)
            || st.writers.contains(c)
            || st.lives.names(c)
    }

    /// The id of the connection joining now on writer `pick.client` under `token`, whose client
    /// named its last one as `prev`: the writer's own for its first connection; the one it had for
    /// a reclaim that kept its writer, when that can be told; else a new one.
    pub(super) fn wire_of(
        &self,
        st: &mut State,
        pick: &writers::Pick,
        reclaim: Option<WriterLease>,
        prev: Option<ClientId>,
        token: u64,
    ) -> Result<ClientId> {
        let c = pick.client;
        // the plant: the writer's own, whoever had it before (the fault this is for)
        let wire = if pick.fresh || crate::beta_plant::planted("wire-id-is-the-writers") {
            c
        } else {
            let was = reclaim.filter(|_| pick.kept).and_then(|l| {
                let told = st.lives.told.get(&c).filter(|(t, _)| *t == l.token);
                // after a restart: the id its client names, when the writer's last change was
                // made under it
                told.map(|(_, w)| *w)
                    .or_else(|| prev.filter(|p| *p == st.lives.at(c, Seq::MAX)))
            });
            match was {
                Some(w) => w,
                None => fresh_client(self.store(st)?, self.doc_id, |x| Self::id_taken(st, x))?,
            }
        };
        st.lives.told.insert(c, (token, wire));
        Ok(wire)
    }

    /// Test-only: the doc's marks as the store holds them.
    #[cfg(any(test, feature = "differential"))]
    #[doc(hidden)]
    pub fn life_marks_for_tests(&self) -> Result<Vec<(ClientId, Seq, ClientId)>> {
        let st = self.lock()?;
        Ok(self.store(&st)?.life_marks(self.doc_id)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lives(marks: &[(ClientId, Seq, ClientId)]) -> Lives {
        Lives {
            marks: marks.iter().map(|&(c, v, t)| ((c, v), t)).collect(),
            told: HashMap::new(),
        }
    }

    /// Whose a change is, before a writer's first mark, between two, and after the last.
    #[test]
    fn a_change_is_the_connections_whose_mark_is_the_last_before_it() {
        let l = lives(&[(7, 10, 70), (7, 20, 71), (9, 15, 90)]);
        let at = [(7, 9), (7, 10), (7, 19), (7, 20), (7, 99), (9, 14), (9, 15)];
        assert_eq!(at.map(|(c, v)| l.at(c, v)), [7, 70, 70, 71, 71, 9, 90]);
        assert_eq!(l.at(8, 50), 8, "a writer with no mark: its own id");
        assert!(l.names(70) && l.names(90) && !l.names(7));
    }

    /// The marks past the window: each writer's oldest goes to 0, so no change before it ever reads
    /// as another connection's, and the rest go; one with a change the window answers for stays.
    #[test]
    fn marks_past_the_window_go_to_one_unknown_a_writer() {
        let mut l = lives(&[(7, 10, 70), (7, 20, 71), (7, 30, 72), (9, 5, 90)]);
        // a window of 10 at version 39 answers for 30 to 39
        assert_eq!(l.past(39, 10), [(7, 10, Some(0)), (7, 20, None)]);
        assert_eq!(l.past(38, 10), [(7, 10, Some(0))], "29 is still 71's");
        let new = NewLife {
            writer: 7,
            told: 73,
            past: l.past(39, 10),
        };
        l.landed(40, new);
        let left: Vec<_> = l.marks.iter().map(|(&(c, v), &t)| (c, v, t)).collect();
        assert_eq!(left, [(7, 10, 0), (7, 30, 72), (7, 40, 73), (9, 5, 90)]);
        assert_eq!([l.at(7, 25), l.at(7, 9)], [0, 7]);
        assert_eq!(l.past(49, 10), [(7, 30, None)], "the 0 stays where it is");
    }
}
