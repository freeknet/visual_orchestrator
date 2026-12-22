// ============================================================================
// Module:       clock
// Description:  Working time: a timeline with the idle stretches folded up.
//
// Dependencies: std only
// ============================================================================

//! Time as the timeline shows it.
//!
//! A session left open over lunch is mostly lunch. Drawn to scale, the work
//! is a few slivers and a replay is mostly waiting. So a gap longer than
//! [`FOLD_MS`] is folded to that length, and positions run in *working*
//! milliseconds from the first touch.

/// The longest gap shown at its real length.
pub const FOLD_MS: i64 = 90 * 1000;

/// Maps real time to working time and back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Clock {
    /// `(real, working)` pairs, both rising: one per moment something
    /// happened.
    marks: Vec<(i64, i64)>,
}

impl Clock {
    /// A clock for things that happened at `times`, oldest first.
    #[must_use]
    pub fn new(times: impl IntoIterator<Item = i64>) -> Self {
        let mut marks: Vec<(i64, i64)> = Vec::new();
        for time in times {
            match marks.last() {
                None => marks.push((time, 0)),
                Some(&(real, working)) if time > real => {
                    marks.push((time, working + (time - real).min(FOLD_MS)));
                }
                Some(_) => {}
            }
        }
        Self { marks }
    }

    /// Whether nothing happened at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }

    /// Working time from first to last.
    #[must_use]
    pub fn length(&self) -> i64 {
        self.marks.last().map_or(0, |&(_, working)| working)
    }

    /// The working position of a real moment.
    #[must_use]
    pub fn working(&self, real: i64) -> i64 {
        let after = self.marks.partition_point(|&(mark, _)| mark <= real);
        let Some(&(start, position)) = after.checked_sub(1).and_then(|i| self.marks.get(i)) else {
            return 0;
        };
        let room = self
            .marks
            .get(after)
            .map_or(0, |&(_, next)| next - position);
        position + (real - start).min(room)
    }

    /// The real moment at a working position.
    #[must_use]
    pub fn real(&self, working: i64) -> i64 {
        let after = self.marks.partition_point(|&(_, mark)| mark <= working);
        let Some(&(start, position)) = after.checked_sub(1).and_then(|i| self.marks.get(i)) else {
            return self.marks.first().map_or(0, |&(real, _)| real);
        };
        let room = self.marks.get(after).map_or(0, |&(next, _)| next - start);
        start + (working - position).min(room)
    }

    /// The folded gaps: where each sits in working time, and how long it
    /// really was.
    pub fn folds(&self) -> impl Iterator<Item = (i64, i64)> + '_ {
        self.marks.windows(2).filter_map(|pair| match pair {
            [(start, position), (end, _)] if end - start > FOLD_MS => {
                Some((position + FOLD_MS / 2, end - start))
            }
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Clock, FOLD_MS};

    #[test]
    fn a_long_gap_is_folded_and_a_short_one_is_not() {
        let hour = 3_600_000;
        let clock = Clock::new([1_000, 6_000, 6_000 + hour]);
        assert_eq!(clock.length(), 5_000 + FOLD_MS, "the hour counts as a fold");
        assert_eq!(clock.folds().count(), 1, "one fold");
        assert_eq!(
            clock.folds().next().map(|(_, long)| long),
            Some(hour),
            "its length"
        );
    }

    #[test]
    fn positions_go_there_and_back() {
        let clock = Clock::new([1_000, 6_000, 9_000_000, 9_004_000]);
        for real in [1_000, 3_500, 6_000, 9_000_000, 9_002_000, 9_004_000] {
            assert_eq!(clock.real(clock.working(real)), real, "{real}");
        }
    }

    #[test]
    fn times_outside_are_held_at_the_ends() {
        let clock = Clock::new([1_000, 2_000]);
        assert_eq!(clock.working(0), 0, "before");
        assert_eq!(clock.working(99_000), 1_000, "after");
        assert_eq!(Clock::default().working(5), 0, "an empty clock");
        assert_eq!(Clock::default().real(5), 0, "and back");
    }
}
