#![forbid(unsafe_code)]

mod server_timeline;
mod trend;

pub use server_timeline::{
    KEPT_MS, ServerMeasure, ServerMeasures, ServerSample, ServerTimeline, TimelineView,
};
pub use trend::{Trend, TrendState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriterPresenceObservation {
    pub worktree_identity: String,
    pub write_capable_sessions: u32,
}
