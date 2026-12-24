//! Where a measure is heading.
//!
//! One value says nothing about a leak, and neither does one jump or a value
//! that swings while agents work. So everything here looks at the *lowest*
//! value of a stretch of time, which is what stays once the work is over. For
//! what is left of something, such as free disk space, it is the highest.
//!
//! A measure is called rising only if, over the last 6, 12, 24, 72 or 144
//! hours,
//!
//! 1. the server did not restart in between, for what starts over with it;
//! 2. of six equal parts of that time, the lowest value of each is above the
//!    lowest of the part before;
//! 3. no single part brought more than half of the whole growth, so one jump
//!    that stays is no rise;
//! 4. the growth is large enough to matter for that measure;
//! 5. it was not as high for a whole hour before that time already: what came
//!    back once is work that takes long, not a leak.
//!
//! The shortest time that shows a rise is six hours. Otherwise the newest hour
//! is compared with the hour a day earlier, or with the first one there is.

use crate::server_timeline::{ServerMeasure, ServerSample};

const MINUTE_MS: u64 = 60 * 1_000;
const HOUR_MS: u64 = 60 * MINUTE_MS;
const PARTS: u64 = 6;
/// The longest first: it says best since when.
const RISE_HOURS: [u64; 5] = [144, 72, 24, 12, 6];
/// What the newest hour is compared with, and the least that needs.
const COMPARED_MS: u64 = 24 * HOUR_MS;
const COMPARED_MIN_MS: u64 = 2 * HOUR_MS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrendState {
    NotEnoughHistory,
    /// Not changed by an amount that matters.
    Steady,
    /// It differs from before, but does not keep going.
    Changed,
    /// It keeps climbing.
    Rising,
    /// What is left keeps shrinking.
    Falling,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trend {
    pub state: TrendState,
    /// By how much it changed since then.
    pub change: i64,
    /// `None` without enough history.
    pub since_epoch_ms: Option<u64>,
}

impl ServerMeasure {
    /// The least change worth a word, for a measure that was at `before`.
    fn matters_from(self, before: u64) -> u64 {
        const MB: u64 = 1_000_000;
        let (least, percent) = match self {
            Self::ServerMemory => (20 * MB, 10),
            Self::AgentMemory => (200 * MB, 10),
            Self::AgentProcesses => (5, 20),
            Self::OpenFiles => (20, 10),
            Self::StateDirectory => (100 * MB, 5),
            Self::DiskFree => (1_000 * MB, 5),
            Self::MemoryFree => (500 * MB, 10),
        };
        least.max(before / 100 * percent)
    }

    /// Minutes between two known values.
    fn cadence(self) -> u64 {
        match self {
            Self::StateDirectory => 15,
            _ => 1,
        }
    }
}

pub(crate) fn trend(samples: &[ServerSample], measure: ServerMeasure) -> Trend {
    // Turned over for what is left, so that up is always the bad way.
    let sign = if measure.is_what_is_left() { -1 } else { 1 };
    let start = samples.last().map(|last| last.server_started_at_epoch_ms);
    let first = if measure.ends_with_the_server() {
        samples
            .iter()
            .rposition(|sample| Some(sample.server_started_at_epoch_ms) != start)
            .map_or(0, |other| other + 1)
    } else {
        0
    };
    let known = samples[first..]
        .iter()
        .filter_map(|sample| {
            let value = i64::try_from(sample.measures.get(measure)?).ok()?;
            Some((sample.at_epoch_ms, sign * value))
        })
        .collect::<Vec<_>>();
    let unknown = Trend {
        state: TrendState::NotEnoughHistory,
        change: 0,
        since_epoch_ms: None,
    };
    let (Some((oldest, _)), Some((newest, _))) = (known.first(), known.last()) else {
        return unknown;
    };
    // The lowest value after `from` up to `until`, if at least half of the
    // values that belong there are known.
    let lowest = |from: u64, until: u64| {
        let from_index = known.partition_point(|(at, _)| *at <= from);
        let until_index = known.partition_point(|(at, _)| *at <= until);
        let within = known.get(from_index..until_index)?;
        let expected = (until - from) / MINUTE_MS / measure.cadence();
        (within.len() as u64 >= (expected / 2).max(1))
            .then(|| within.iter().map(|(_, value)| *value).min())?
    };
    let matters = |before: i64, change: i64| {
        change.unsigned_abs() >= measure.matters_from(before.unsigned_abs())
    };

    for hours in RISE_HOURS {
        let part = hours * HOUR_MS / PARTS;
        let from = newest.saturating_sub(hours * HOUR_MS);
        if *oldest > from + 2 * measure.cadence() * MINUTE_MS {
            continue;
        }
        let Some(lows) = (0..PARTS)
            .map(|index| lowest(from + index * part, from + (index + 1) * part))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let growth = lows[lows.len() - 1] - lows[0];
        let climbs = lows
            .windows(2)
            .all(|pair| pair[1] > pair[0] && (pair[1] - pair[0]) * 2 <= growth);
        let was_there_before = || {
            (1..=from.saturating_sub(*oldest) / HOUR_MS)
                .filter_map(|hour| lowest(from - hour * HOUR_MS, from - (hour - 1) * HOUR_MS))
                .any(|low| low >= lows[lows.len() - 1])
        };
        if climbs && matters(lows[0], growth) && !was_there_before() {
            return Trend {
                state: if sign > 0 {
                    TrendState::Rising
                } else {
                    TrendState::Falling
                },
                change: sign * growth,
                since_epoch_ms: Some(from),
            };
        }
    }

    let before = newest
        .saturating_sub(COMPARED_MS)
        .max(oldest.saturating_sub(1));
    if newest - before < COMPARED_MIN_MS {
        return unknown;
    }
    let (Some(then), Some(now)) = (
        lowest(before, before + HOUR_MS),
        lowest(newest - HOUR_MS, *newest),
    ) else {
        return unknown;
    };
    let change = now - then;
    Trend {
        state: if matters(then, change) {
            TrendState::Changed
        } else {
            TrendState::Steady
        },
        change: sign * change,
        since_epoch_ms: Some(before),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server_timeline::ServerMeasures;

    const MB: u64 = 1_000_000;
    const START: u64 = 1_800_000_000_000;

    fn series(
        measure: ServerMeasure,
        minutes: u64,
        value: impl Fn(u64) -> u64,
    ) -> Vec<ServerSample> {
        (0..minutes)
            .map(|minute| {
                let mut measures = ServerMeasures::default();
                if minute % measure.cadence() == 0 {
                    measures.set(measure, Some(value(minute)));
                }
                ServerSample {
                    at_epoch_ms: START + minute * MINUTE_MS,
                    server_started_at_epoch_ms: START,
                    measures,
                }
            })
            .collect()
    }

    fn of(measure: ServerMeasure, minutes: u64, value: impl Fn(u64) -> u64) -> Trend {
        trend(&series(measure, minutes, value), measure)
    }

    fn memory(minutes: u64, value: impl Fn(u64) -> u64) -> Trend {
        of(ServerMeasure::ServerMemory, minutes, value)
    }

    /// Repeats, but is no pattern a rule could lean on.
    fn noise(minute: u64, up_to: u64) -> u64 {
        minute.wrapping_mul(2_654_435_761) % 1_000_003 % up_to
    }

    #[test]
    fn a_steady_value_is_steady() {
        let trend = memory(2_000, |minute| 200 * MB + noise(minute, 8 * MB));
        assert_eq!(trend.state, TrendState::Steady);
        assert_eq!(memory(2_000, |_| 200 * MB).state, TrendState::Steady);
        assert_eq!(memory(2_000, |_| 0).state, TrendState::Steady);
    }

    #[test]
    fn a_sawtooth_is_no_rise_however_long_its_teeth_are() {
        for tooth in [7, 45, 130, 600] {
            let trend = memory(4_000, |minute| 200 * MB + minute % tooth * MB);
            assert_ne!(trend.state, TrendState::Rising, "{tooth}");
        }
        // An hour holds a whole tooth, and what is left after it is the same.
        let trend = memory(3_000, |minute| 200 * MB + minute % 45 * MB);
        assert_eq!(trend.state, TrendState::Steady);
    }

    #[test]
    fn one_jump_that_stays_is_a_change_and_no_rise() {
        let jump = |minute| 200 * MB + u64::from(minute > 1_700) * 90 * MB;
        let trend = memory(2_000, |minute| jump(minute) + noise(minute, 2 * MB));
        assert_eq!(trend.state, TrendState::Changed);
        assert!((88..92).contains(&(trend.change / MB as i64)), "{trend:?}");
        assert_eq!(
            trend.since_epoch_ms,
            Some(START + (1_999 - 1_440) * MINUTE_MS)
        );
        // Even when it creeps on a little each hour afterwards.
        let trend = memory(2_000, |minute| jump(minute) + minute * 1_000);
        assert_eq!(trend.state, TrendState::Changed);
    }

    #[test]
    fn a_leak_is_a_rise_also_below_work_that_comes_and_goes() {
        let trend = memory(400, |minute| 200 * MB + minute * MB / 5);
        assert_eq!(trend.state, TrendState::Rising);
        assert_eq!(trend.since_epoch_ms, Some(START + 39 * MINUTE_MS));
        assert!(trend.change > 50 * MB as i64);

        // Runs of 25 minutes with 300 MB each, and 3 MB an hour left behind.
        let trend = memory(3_000, |minute| {
            200 * MB + minute * MB / 20 + minute % 25 * 12 * MB
        });
        assert_eq!(trend.state, TrendState::Rising);
    }

    #[test]
    fn a_leak_is_no_rise_before_six_hours_or_while_it_is_small() {
        assert_ne!(
            memory(350, |minute| 200 * MB + minute * MB / 5).state,
            TrendState::Rising
        );
        assert_eq!(
            memory(400, |minute| 200 * MB + minute * 10_000).state,
            TrendState::Steady
        );
        // The same slow one is seen once it has added up.
        assert_eq!(
            memory(9_000, |minute| 200 * MB + minute * 10_000).state,
            TrendState::Rising
        );
    }

    #[test]
    fn a_restart_starts_memory_over_but_not_the_disk() {
        let leak = |minute| 200 * MB + minute * MB;
        for (measure, state) in [
            (ServerMeasure::ServerMemory, TrendState::NotEnoughHistory),
            (ServerMeasure::StateDirectory, TrendState::Rising),
        ] {
            let mut samples = series(measure, 2_000, leak);
            for sample in &mut samples[1_950..] {
                sample.server_started_at_epoch_ms = START + 1_950 * MINUTE_MS;
            }
            assert_eq!(trend(&samples, measure).state, state);
        }
    }

    #[test]
    fn what_is_left_falls_and_more_of_it_is_no_alarm() {
        let free = 100_000 * MB;
        let trend = of(ServerMeasure::DiskFree, 2_000, |minute| {
            free - minute * 20 * MB
        });
        assert_eq!(trend.state, TrendState::Falling);
        assert!(trend.change < -20_000 * MB as i64);
        let trend = of(ServerMeasure::DiskFree, 2_000, |minute| {
            free + minute * 20 * MB
        });
        assert_eq!(trend.state, TrendState::Changed);
        assert!(trend.change > 0);
    }

    #[test]
    fn says_so_when_it_knows_too_little() {
        let unknown = Trend {
            state: TrendState::NotEnoughHistory,
            change: 0,
            since_epoch_ms: None,
        };
        assert_eq!(trend(&[], ServerMeasure::ServerMemory), unknown);
        assert_eq!(memory(100, |_| 200 * MB), unknown);
        // Another measure is known, this one is not.
        let samples = series(ServerMeasure::OpenFiles, 2_000, |_| 40);
        assert_eq!(trend(&samples, ServerMeasure::ServerMemory), unknown);
        // Mostly not running in the hour it would be compared with.
        let mut samples = series(ServerMeasure::ServerMemory, 2_000, |_| 200 * MB);
        samples.drain(560..615);
        assert_eq!(trend(&samples, ServerMeasure::ServerMemory), unknown);
    }
}
