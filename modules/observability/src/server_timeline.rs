//! What a server used, one sample a minute for seven days.
//!
//! The file has one line per sample, `[at, server start, measure, ...]`, with
//! `null` for what was not known. It grows by appending, so a crash can cost
//! only its last line, and is written anew about once a day without what is
//! too old. It decides nothing: a line that cannot be read is left out, and a
//! file that cannot be read starts afresh.

use std::path::{Path, PathBuf};

use crate::trend::{Trend, trend};

const MINUTE_MS: u64 = 60 * 1_000;
/// How far back samples are kept.
pub const KEPT_MS: u64 = 7 * 24 * 60 * MINUTE_MS;
/// The file is written anew once it holds this many lines more than are kept.
const SPARE_LINES: usize = 24 * 60;
/// About eight times what seven days need. A larger file is not one of ours.
const FILE_MAX_BYTES: usize = 8 * 1_024 * 1_024;
/// A sample from further ahead than this is from before the clock was set.
const AHEAD_MAX_MS: u64 = 60 * MINUTE_MS;
const SAMPLES_MAX: usize = (KEPT_MS / MINUTE_MS) as usize + 60;

/// Points of one view, before those a restart adds.
const POINTS: u64 = 288;
/// The newest restarts a view shows, each of which may split one point.
const RESTARTS_MAX: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerMeasure {
    ServerMemory,
    AgentMemory,
    AgentProcesses,
    OpenFiles,
    StateDirectory,
    DiskFree,
    MemoryFree,
}

impl ServerMeasure {
    /// In the order of the file, which only ever grows at its end.
    pub const ALL: [Self; 7] = [
        Self::ServerMemory,
        Self::AgentMemory,
        Self::AgentProcesses,
        Self::OpenFiles,
        Self::StateDirectory,
        Self::DiskFree,
        Self::MemoryFree,
    ];

    /// Whether less of it is the bad news. Its lowest value then stands for a
    /// stretch of time, as the highest does for every other.
    pub fn is_what_is_left(self) -> bool {
        matches!(self, Self::DiskFree | Self::MemoryFree)
    }

    /// Whether it starts over with the server.
    pub(crate) fn ends_with_the_server(self) -> bool {
        matches!(
            self,
            Self::ServerMemory | Self::AgentMemory | Self::AgentProcesses | Self::OpenFiles
        )
    }

    fn worse(self, one: Option<u64>, other: Option<u64>) -> Option<u64> {
        match (one, other) {
            (Some(one), Some(other)) if self.is_what_is_left() => Some(one.min(other)),
            (Some(one), Some(other)) => Some(one.max(other)),
            (one, other) => one.or(other),
        }
    }
}

/// One value for each of [`ServerMeasure::ALL`]; `None` where it is not known.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ServerMeasures([Option<u64>; ServerMeasure::ALL.len()]);

impl ServerMeasures {
    pub fn get(&self, measure: ServerMeasure) -> Option<u64> {
        self.0[measure as usize]
    }

    pub fn set(&mut self, measure: ServerMeasure, value: Option<u64>) {
        self.0[measure as usize] = value;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerSample {
    pub at_epoch_ms: u64,
    /// When the server that took it started. It tells one run of the server
    /// from the next.
    pub server_started_at_epoch_ms: u64,
    pub measures: ServerMeasures,
}

impl ServerSample {
    fn line(&self) -> Vec<u8> {
        let known =
            |value: &Option<u64>| value.map_or("null".to_owned(), |value| value.to_string());
        let measures = self.measures.0.iter().map(known).collect::<Vec<_>>();
        format!(
            "[{},{},{}]",
            self.at_epoch_ms,
            self.server_started_at_epoch_ms,
            measures.join(",")
        )
        .into_bytes()
    }

    /// A line of a later version may say more, and of an earlier one less.
    fn from_line(line: &[u8]) -> Option<Self> {
        let values = serde_json::from_slice::<Vec<Option<u64>>>(line).ok()?;
        let mut measures = ServerMeasures::default();
        for (measure, value) in ServerMeasure::ALL.into_iter().zip(values.get(2..)?) {
            measures.set(measure, *value);
        }
        Some(Self {
            at_epoch_ms: values[0]?,
            server_started_at_epoch_ms: values[1]?,
            measures,
        })
    }
}

/// What a chart of one span of time needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineView {
    /// The newest sample as it was taken, however old it is.
    pub latest: Option<ServerSample>,
    /// Oldest first. Each stands for a stretch of time and has the worst value
    /// of every measure in it; its time is that of the stretch's last sample.
    /// None spans a restart.
    pub points: Vec<ServerSample>,
    /// When the server started again, oldest first.
    pub restarts: Vec<u64>,
}

pub struct ServerTimeline {
    path: PathBuf,
    /// Oldest first.
    samples: Vec<ServerSample>,
    /// Lines the file has beyond those of `samples`.
    spare_lines: usize,
    /// The file has something that is no sample, or could not be read.
    damaged: bool,
}

impl ServerTimeline {
    /// Reads what is kept in `path`, whose directory exists. Blocking. It
    /// always succeeds; what cannot be read is not there.
    pub fn open(path: &Path, now_epoch_ms: u64) -> Self {
        let mut timeline = Self {
            path: path.to_owned(),
            samples: Vec::new(),
            spare_lines: 0,
            damaged: false,
        };
        match termloop_platform::read_bounded_file_if_present(path, FILE_MAX_BYTES) {
            Ok(None) => return timeline,
            Ok(Some(bytes)) => {
                for line in bytes
                    .split(|byte| *byte == b'\n')
                    .filter(|line| !line.is_empty())
                {
                    match ServerSample::from_line(line) {
                        Some(sample) => timeline.samples.push(sample),
                        None => timeline.damaged = true,
                    }
                }
            }
            Err(_) => timeline.damaged = true,
        }
        // The clock may have been set back in between.
        timeline.samples.sort_by_key(|sample| sample.at_epoch_ms);
        timeline.forget_old(now_epoch_ms);
        timeline
    }

    fn forget_old(&mut self, now_epoch_ms: u64) {
        let before = self.samples.len();
        let kept = now_epoch_ms.saturating_sub(KEPT_MS)..=now_epoch_ms.saturating_add(AHEAD_MAX_MS);
        self.samples
            .retain(|sample| kept.contains(&sample.at_epoch_ms));
        let more = self.samples.len().saturating_sub(SAMPLES_MAX);
        self.samples.drain(..more);
        self.spare_lines += before - self.samples.len();
    }

    /// Adds a sample. Blocking. False when it could not be written, and then
    /// it only lasts as long as the server.
    pub fn add(&mut self, sample: ServerSample) -> bool {
        self.forget_old(sample.at_epoch_ms);
        let place = self
            .samples
            .partition_point(|known| known.at_epoch_ms <= sample.at_epoch_ms);
        self.samples.insert(place, sample);
        if self.damaged || self.spare_lines >= SPARE_LINES {
            return self.write_anew();
        }
        termloop_platform::append_private_line(&self.path, &sample.line(), false).is_ok()
    }

    fn write_anew(&mut self) -> bool {
        let mut bytes = Vec::with_capacity(self.samples.len() * 100);
        for sample in &self.samples {
            bytes.extend(sample.line());
            bytes.push(b'\n');
        }
        let written = termloop_platform::atomic_replace_private_file(&self.path, &bytes).is_ok();
        if written {
            self.spare_lines = 0;
            self.damaged = false;
        }
        written
    }

    pub fn view(&self, span_ms: u64, now_epoch_ms: u64) -> TimelineView {
        let from = now_epoch_ms.saturating_sub(span_ms);
        let first = self
            .samples
            .partition_point(|sample| sample.at_epoch_ms < from);
        let mut restarts = Vec::new();
        for index in first.max(1)..self.samples.len() {
            let started = self.samples[index].server_started_at_epoch_ms;
            if started != self.samples[index - 1].server_started_at_epoch_ms {
                // By the clock of then it may have been earlier than the
                // sample before it.
                restarts.push(started.clamp(
                    self.samples[index - 1].at_epoch_ms,
                    self.samples[index].at_epoch_ms,
                ));
            }
        }
        let restarts = restarts.split_off(restarts.len().saturating_sub(RESTARTS_MAX));
        let splits_from = restarts.first().copied().unwrap_or(u64::MAX);

        let stretch = (span_ms / POINTS).max(1);
        let mut points = Vec::<ServerSample>::new();
        for sample in &self.samples[first..] {
            match points.last_mut() {
                Some(point)
                    if point.at_epoch_ms / stretch == sample.at_epoch_ms / stretch
                        && (point.server_started_at_epoch_ms
                            == sample.server_started_at_epoch_ms
                            || sample.at_epoch_ms < splits_from) =>
                {
                    point.at_epoch_ms = sample.at_epoch_ms;
                    point.server_started_at_epoch_ms = sample.server_started_at_epoch_ms;
                    for measure in ServerMeasure::ALL {
                        let worse = measure
                            .worse(point.measures.get(measure), sample.measures.get(measure));
                        point.measures.set(measure, worse);
                    }
                }
                _ => points.push(*sample),
            }
        }
        TimelineView {
            latest: self.samples.last().copied(),
            points,
            restarts,
        }
    }

    /// Where the measure is heading, whatever span is looked at.
    pub fn trend(&self, measure: ServerMeasure) -> Trend {
        trend(&self.samples, measure)
    }

    /// The newest known value and when it was taken.
    pub fn newest(&self, measure: ServerMeasure) -> Option<(u64, u64)> {
        self.samples
            .iter()
            .rev()
            .find_map(|sample| Some((sample.at_epoch_ms, sample.measures.get(measure)?)))
    }
}

#[cfg(test)]
mod tests;
