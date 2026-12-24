#![forbid(unsafe_code)]

mod input_activity;
mod input_readiness;
mod input_writer;
mod mouse_modes;
mod output_settlement;
mod shell_history;
pub use shell_history::{ShellHistory, ShellHistorySnapshot};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, TryLockError, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

use input_activity::{ClientInputActivity, ClientInputActivityKind};
use input_readiness::InputReadinessTracker;
pub use input_readiness::{InputReadinessDiagnostics, InputReadinessFacts, InputReadinessSnapshot};
use input_writer::InputRequest;
pub use input_writer::{
    INPUT_SEQUENCE_GAP, InputChunkReceipt, InputWriteFailure, InputWriteReceipt,
    MAX_INPUT_SEQUENCE_CHUNKS, PendingInputWrite,
};
use output_settlement::OutputActivityTracker;
pub use output_settlement::{
    OutputActivityDiagnostics, OutputActivitySnapshot, OutputSettlementEvidence,
    OutputSettlementFailure, OutputSettlementReceipt,
};

pub use termloop_terminal_wire::{FrameKind, TERMINAL_FRAME_MAGIC};
pub const MAX_IO_CHUNK_BYTES: usize = 16 * 1024;
pub const MAX_ATOMIC_INPUT_BYTES: usize = 192 * 1024;
pub const MAX_RECENT_REPLAY_BYTES: usize = 1024 * 1024;
/// Minimal cursor-position report used to answer an xterm DSR query while a
/// headless interactive TUI has no renderer attached yet.
pub const HEADLESS_CURSOR_POSITION_REPORT: &[u8] = b"\x1b[1;1R";
const HANGUP_GRACE: Duration = Duration::from_millis(150);
const TERMINATE_GRACE: Duration = Duration::from_millis(350);
const KILL_REAP_TIMEOUT: Duration = Duration::from_secs(2);
const REAP_POLL_INTERVAL: Duration = Duration::from_millis(10);
const MIN_GRID_ROWS: u16 = 4;
const MAX_GRID_ROWS: u16 = 1024;
const MIN_GRID_COLS: u16 = 20;
const MAX_GRID_COLS: u16 = 4096;
/// Bounded so a long-lived daemon that has shown thousands of Sessions keeps a
/// fixed-size memory; the oldest remembered Session falls back to `latest`.
const MAX_REMEMBERED_GRIDS: usize = 512;

#[derive(Clone)]
pub struct PtySpawnSpec {
    pub session_id: String,
    pub runtime_epoch: u64,
    pub program: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub environment: termloop_platform::LaunchEnvironment,
    pub recent_output_replay: bool,
}

impl std::fmt::Debug for PtySpawnSpec {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PtySpawnSpec")
            .field("session_id", &self.session_id)
            .field("runtime_epoch", &self.runtime_epoch)
            .field("program", &self.program)
            .field("private_arg_count", &self.args.len())
            .field("cwd", &self.cwd)
            .field("environment", &self.environment)
            .field("recent_output_replay", &self.recent_output_replay)
            .finish()
    }
}

#[derive(Debug, Clone)]
pub enum TerminalEvent {
    Output(Vec<u8>),
    Gap(u64),
    Eof,
}

/// One ordered item of a Session's byte stream. Geometry travels in the same
/// channel as output so a renderer that cannot size its own surface learns each
/// grid change exactly between the bytes laid out before and after it.
#[derive(Debug, Clone)]
enum StreamEvent {
    Event(TerminalEvent),
    Grid(TerminalGrid),
}

/// Delivery for an attachment that opted into geometry. A renderer that never
/// resizes the PTY (mobile) has no other way to learn the grid the program lays
/// its frames out for; guessing it leaves in-place redraws erasing the wrong rows.
#[derive(Debug, Clone)]
pub enum TerminalStreamDelivery {
    Event(TerminalDelivery),
    Grid {
        grid: TerminalGrid,
        recent_replay: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalLifecycleEvent {
    pub session_id: String,
    pub runtime_epoch: u64,
    pub kind: TerminalLifecycleEventKind,
}

/// Byte-free runtime fact emitted whenever a PTY reader observes non-empty
/// output. Consumers may timestamp it, but raw bytes remain on TerminalEvent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalActivityEvent {
    pub session_id: String,
    pub runtime_epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserInputActivitySnapshot {
    /// All direct input capable of changing or submitting terminal state.
    pub sequence: u64,
    /// The subset that can change composer or modal state; submit-only Enter is excluded.
    pub mutation_sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReapedTerminal {
    pub session_id: String,
    pub runtime_epoch: u64,
    pub exit_code: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalLifecycleEventKind {
    Eof,
}

/// Rows and columns a client actually renders a Session at.
///
/// The only resize a Session ever receives comes from an attached client, so a
/// PTY opened at the historical 24x80 fallback keeps laying every frame out for
/// a width no surface has until its pane is first mounted. Opening a Session
/// that ran unattached then pushes a screen wrapped for 80 columns into the
/// real grid, and the TUI repainting on that first resize erases the region it
/// believes it wrote rather than the mis-wrapped one the client shows. New
/// PTYs open at the remembered grid instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalGrid {
    pub rows: u16,
    pub cols: u16,
}

impl Default for TerminalGrid {
    fn default() -> Self {
        Self::FALLBACK
    }
}

impl TerminalGrid {
    /// Opening size before any client has reported a real grid.
    pub const FALLBACK: Self = Self { rows: 24, cols: 80 };

    /// Rejects the degenerate geometry a client can report while its surface is
    /// still being laid out, which would otherwise be remembered and reused as
    /// the opening size of every later Session.
    pub fn new(rows: u16, cols: u16) -> Option<Self> {
        let bounded = (MIN_GRID_ROWS..=MAX_GRID_ROWS).contains(&rows)
            && (MIN_GRID_COLS..=MAX_GRID_COLS).contains(&cols);
        bounded.then_some(Self { rows, cols })
    }
}

/// Transferable view of the remembered grids. The daemon reloads one at startup
/// so Sessions restarted for a client launch - which happens before any pane can
/// mount and report a size - open at the geometry their surface last had.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TerminalGridMemory {
    /// Most recent grid any client reported, used for Sessions never shown.
    pub latest: Option<TerminalGrid>,
    /// Per-Session grids, oldest remembered first.
    pub sessions: Vec<(String, TerminalGrid)>,
}

#[derive(Default)]
struct SpawnGrids {
    latest: Option<TerminalGrid>,
    sessions: HashMap<String, TerminalGrid>,
    order: VecDeque<String>,
}

impl SpawnGrids {
    fn insert(&mut self, session_id: &str, grid: TerminalGrid) {
        if self.sessions.insert(session_id.to_owned(), grid).is_some() {
            return;
        }
        self.order.push_back(session_id.to_owned());
        while self.order.len() > MAX_REMEMBERED_GRIDS {
            match self.order.pop_front() {
                Some(evicted) => {
                    self.sessions.remove(&evicted);
                }
                None => break,
            }
        }
    }

    fn record(&mut self, session_id: &str, grid: TerminalGrid) {
        self.latest = Some(grid);
        self.insert(session_id, grid);
    }

    fn resolve(&self, session_id: &str) -> TerminalGrid {
        self.sessions
            .get(session_id)
            .copied()
            .or(self.latest)
            .unwrap_or(TerminalGrid::FALLBACK)
    }

    fn snapshot(&self) -> TerminalGridMemory {
        TerminalGridMemory {
            latest: self.latest,
            sessions: self
                .order
                .iter()
                .filter_map(|session_id| {
                    self.sessions
                        .get(session_id)
                        .map(|grid| (session_id.clone(), *grid))
                })
                .collect(),
        }
    }

    fn seed(&mut self, memory: TerminalGridMemory) {
        self.sessions.clear();
        self.order.clear();
        for (session_id, grid) in memory.sessions {
            self.insert(&session_id, grid);
        }
        self.latest = memory.latest;
    }
}

#[derive(Clone)]
pub struct TerminalService {
    inner: Arc<TerminalServiceInner>,
}

struct TerminalServiceInner {
    runtimes: Mutex<HashMap<String, SharedRuntime>>,
    launching: Mutex<HashMap<String, Arc<LaunchReservationState>>>,
    lifecycle: broadcast::Sender<TerminalLifecycleEvent>,
    activity: broadcast::Sender<TerminalActivityEvent>,
    process_registry: Option<std::path::PathBuf>,
    spawn_grids: Mutex<SpawnGrids>,
    shell_histories: Mutex<VecDeque<(String, u64, ShellHistory)>>,
}

struct LaunchReservationState {
    runtime_epoch: u64,
    cancelled: AtomicBool,
}

struct LaunchReservation {
    inner: Arc<TerminalServiceInner>,
    session_id: String,
    state: Arc<LaunchReservationState>,
}

impl LaunchReservation {
    fn cancelled(&self) -> bool {
        self.state.cancelled.load(Ordering::Acquire)
    }
}

impl Drop for LaunchReservation {
    fn drop(&mut self) {
        if let Ok(mut launching) = self.inner.launching.lock()
            && launching
                .get(&self.session_id)
                .is_some_and(|current| Arc::ptr_eq(current, &self.state))
        {
            launching.remove(&self.session_id);
        }
    }
}

impl Default for TerminalService {
    fn default() -> Self {
        let (lifecycle, _) = broadcast::channel(256);
        let (activity, _) = broadcast::channel(256);
        Self {
            inner: Arc::new(TerminalServiceInner {
                runtimes: Mutex::new(HashMap::new()),
                launching: Mutex::new(HashMap::new()),
                lifecycle,
                activity,
                process_registry: None,
                spawn_grids: Mutex::new(SpawnGrids::default()),
                shell_histories: Mutex::new(VecDeque::new()),
            }),
        }
    }
}

type SharedRuntime = Arc<Mutex<Runtime>>;

struct Runtime {
    epoch: u64,
    user_input_sequence: u64,
    user_input_mutation_sequence: u64,
    client_input_activity: Arc<ClientInputActivity>,
    retain_after_exit: bool,
    exit_reported: bool,
    writer: mpsc::SyncSender<InputRequest>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    events: broadcast::Sender<StreamEvent>,
    input_readiness: InputReadinessTracker,
    output_activity: OutputActivityTracker,
    recent_replay: Arc<Mutex<RecentReplay>>,
    shell_history: Option<ShellHistory>,
    _ownership_record: Option<termloop_platform::TrackedProcessLease>,
    // Held for the child's whole lifetime. On Windows this is the kill-on-
    // close Job Object that signal_process_tree(pid, Kill) terminates; drop
    // after reaping is a no-op, while drop with live descendants (daemon
    // teardown, error paths) is the OS-level fail-closed backstop. On unix it
    // is a no-op because the setsid child already owns its process group.
    _process_tree_guard: Option<termloop_platform::ProcessTreeGuard>,
}

#[derive(Default)]
struct RecentReplay {
    enabled: bool,
    bytes: usize,
    dropped_frames: u64,
    events: VecDeque<StreamEvent>,
    mouse_modes: mouse_modes::MouseModeTracker,
    /// Grid in effect before the oldest retained event.
    origin_grid: TerminalGrid,
    /// Grid in effect after the newest event.
    grid: TerminalGrid,
}

impl RecentReplay {
    fn record_output(&mut self, bytes: &[u8]) {
        self.mouse_modes.record(bytes);
        if !self.enabled || bytes.len() > MAX_RECENT_REPLAY_BYTES {
            return;
        }
        while self.bytes.saturating_add(bytes.len()) > MAX_RECENT_REPLAY_BYTES {
            match self.events.pop_front() {
                Some(StreamEvent::Event(TerminalEvent::Output(discarded))) => {
                    self.bytes = self.bytes.saturating_sub(discarded.len());
                    self.dropped_frames = self.dropped_frames.saturating_add(1);
                }
                Some(StreamEvent::Grid(grid)) => self.origin_grid = grid,
                Some(StreamEvent::Event(TerminalEvent::Gap(_) | TerminalEvent::Eof)) => {}
                None => break,
            }
        }
        self.bytes += bytes.len();
        self.events
            .push_back(StreamEvent::Event(TerminalEvent::Output(bytes.to_vec())));
    }

    fn record_eof(&mut self) {
        if self.enabled {
            self.events
                .push_back(StreamEvent::Event(TerminalEvent::Eof));
        }
    }

    /// Returns whether the grid changed. Geometry is a fact of the PTY, not of
    /// the ring, so it is tracked even while output retention is disabled.
    fn record_grid(&mut self, grid: TerminalGrid) -> bool {
        if self.grid == grid {
            return false;
        }
        self.grid = grid;
        if self.enabled {
            self.events.push_back(StreamEvent::Grid(grid));
        } else {
            self.origin_grid = grid;
        }
        true
    }

    #[cfg(test)]
    fn snapshot(&self) -> VecDeque<TerminalEvent> {
        self.snapshot_with_options(MAX_RECENT_REPLAY_BYTES, MAX_IO_CHUNK_BYTES)
    }

    #[cfg(test)]
    fn snapshot_with_options(
        &self,
        max_output_bytes: usize,
        max_chunk_bytes: usize,
    ) -> VecDeque<TerminalEvent> {
        self.stream_snapshot(max_output_bytes, max_chunk_bytes)
            .into_iter()
            .filter_map(|event| match event {
                StreamEvent::Event(event) => Some(event),
                StreamEvent::Grid(_) => None,
            })
            .collect()
    }

    /// Returns a contiguous newest suffix without changing the process-wide ring.
    /// Attachments with a smaller display budget get an explicit Gap for output reads
    /// omitted in addition to any reads the 1 MiB ring already evicted. The suffix
    /// always opens with the grid its first byte was laid out for.
    fn stream_snapshot(
        &self,
        max_output_bytes: usize,
        max_chunk_bytes: usize,
    ) -> VecDeque<StreamEvent> {
        if !self.enabled {
            return VecDeque::from([StreamEvent::Grid(self.grid)]);
        }
        let chunk_limit = max_chunk_bytes.clamp(MAX_IO_CHUNK_BYTES, MAX_RECENT_REPLAY_BYTES);
        let mut retained = VecDeque::new();
        let mut remaining = max_output_bytes.min(MAX_RECENT_REPLAY_BYTES);
        let mut budget_exhausted = false;
        let mut omitted_frames = self.dropped_frames;
        // The newest grid change older than the window is the geometry the window
        // opens with; changes inside the window replay in place.
        let mut opening_grid = None;
        for event in self.events.iter().rev() {
            match event {
                StreamEvent::Event(TerminalEvent::Output(bytes))
                    if !budget_exhausted && bytes.len() <= remaining =>
                {
                    remaining -= bytes.len();
                    retained.push_front(event.clone());
                }
                StreamEvent::Event(TerminalEvent::Output(_)) => {
                    budget_exhausted = true;
                    omitted_frames = omitted_frames.saturating_add(1);
                }
                StreamEvent::Grid(grid) if budget_exhausted => {
                    opening_grid.get_or_insert(*grid);
                }
                StreamEvent::Event(TerminalEvent::Gap(_) | TerminalEvent::Eof)
                | StreamEvent::Grid(_) => retained.push_front(event.clone()),
            }
        }
        // PTYs commonly produce many tiny reads while a TUI redraws. Replaying each
        // read as its own outbound frame can overflow an attachment's bounded frame
        // queue even though the entire replay is bounded to 1 MiB and would fit its
        // byte budget. Coalesce only the frozen snapshot; live delivery and the
        // eviction accounting above retain their original frame boundaries.
        let mut snapshot = VecDeque::new();
        for event in retained {
            match event {
                StreamEvent::Event(TerminalEvent::Output(bytes)) => {
                    let append_to_last = snapshot.back_mut().and_then(|last| match last {
                        StreamEvent::Event(TerminalEvent::Output(existing))
                            if existing.len().saturating_add(bytes.len()) <= chunk_limit =>
                        {
                            Some(existing)
                        }
                        _ => None,
                    });
                    if let Some(existing) = append_to_last {
                        existing.extend_from_slice(&bytes);
                    } else {
                        snapshot.push_back(StreamEvent::Event(TerminalEvent::Output(bytes)));
                    }
                }
                other => snapshot.push_back(other),
            }
        }
        // A change before the first retained byte is itself the opening grid.
        let opening = match snapshot.front() {
            Some(StreamEvent::Grid(grid)) => {
                let grid = *grid;
                snapshot.pop_front();
                grid
            }
            _ => opening_grid.unwrap_or(self.origin_grid),
        };
        if omitted_frames > 0 {
            snapshot.push_front(StreamEvent::Event(TerminalEvent::Gap(omitted_frames)));
        }
        snapshot.push_front(StreamEvent::Grid(opening));
        snapshot
    }
}

pub struct TerminalSubscription {
    replay: VecDeque<StreamEvent>,
    live: broadcast::Receiver<StreamEvent>,
    replay_mouse_modes: u32,
    grid_events: bool,
}

#[derive(Debug, Clone)]
pub struct TerminalDelivery {
    pub event: TerminalEvent,
    pub recent_replay: bool,
}

impl TerminalSubscription {
    /// Also delivers the PTY grid: once at the head of the replay, then every
    /// change in order with the output around it.
    pub fn with_grid_events(mut self) -> Self {
        self.grid_events = true;
        self
    }

    pub fn replay_mouse_modes(&self) -> u32 {
        self.replay_mouse_modes
    }

    /// Frames the replay will deliver to this subscriber, grid changes included
    /// only when it opted into them.
    pub fn replay_event_count(&self) -> usize {
        self.replay
            .iter()
            .filter(|event| self.grid_events || matches!(event, StreamEvent::Event(_)))
            .count()
    }

    pub fn replay_output_bytes(&self) -> usize {
        self.replay
            .iter()
            .filter_map(|event| match event {
                StreamEvent::Event(TerminalEvent::Output(bytes)) => Some(bytes.len()),
                _ => None,
            })
            .sum()
    }

    pub async fn recv(&mut self) -> Result<TerminalEvent, broadcast::error::RecvError> {
        Ok(self.recv_delivery().await?.event)
    }

    /// Output, gap, and EOF only; grid changes are skipped even when requested.
    pub async fn recv_delivery(&mut self) -> Result<TerminalDelivery, broadcast::error::RecvError> {
        loop {
            if let TerminalStreamDelivery::Event(delivery) = self.next_stream_item().await? {
                return Ok(delivery);
            }
        }
    }

    /// Every ordered item, including grid changes when `with_grid_events` was set.
    pub async fn recv_stream(
        &mut self,
    ) -> Result<TerminalStreamDelivery, broadcast::error::RecvError> {
        loop {
            let item = self.next_stream_item().await?;
            if self.grid_events || matches!(item, TerminalStreamDelivery::Event(_)) {
                return Ok(item);
            }
        }
    }

    async fn next_stream_item(
        &mut self,
    ) -> Result<TerminalStreamDelivery, broadcast::error::RecvError> {
        let (event, recent_replay) = match self.replay.pop_front() {
            Some(event) => (event, true),
            None => (self.live.recv().await?, false),
        };
        Ok(match event {
            StreamEvent::Event(event) => TerminalStreamDelivery::Event(TerminalDelivery {
                event,
                recent_replay,
            }),
            StreamEvent::Grid(grid) => TerminalStreamDelivery::Grid {
                grid,
                recent_replay,
            },
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TerminalError {
    #[error("session not found")]
    SessionNotFound,
    #[error("session already exists")]
    SessionExists,
    #[error("terminal process ownership record already exists")]
    OwnershipConflict,
    #[error("terminal launch was cancelled")]
    LaunchCancelled,
    #[error("PTY operation failed: {0}")]
    Pty(String),
    #[error("terminal input queue is full")]
    InputQueueFull,
    #[error("terminal input writer is unavailable")]
    InputWriterUnavailable,
    #[error("user input interleaved with generated terminal input")]
    UserInputInterleaved,
    #[error("a negotiated terminal protocol reply is still arriving")]
    ProtocolReplyPending,
    #[error("terminal registry is poisoned")]
    RegistryPoisoned,
    #[error("process did not exit after forced termination")]
    TerminationTimeout,
}

impl TerminalService {
    pub fn with_process_registry(registry_directory: std::path::PathBuf) -> Self {
        let (lifecycle, _) = broadcast::channel(256);
        let (activity, _) = broadcast::channel(256);
        Self {
            inner: Arc::new(TerminalServiceInner {
                runtimes: Mutex::new(HashMap::new()),
                launching: Mutex::new(HashMap::new()),
                lifecycle,
                activity,
                process_registry: Some(registry_directory),
                spawn_grids: Mutex::new(SpawnGrids::default()),
                shell_histories: Mutex::new(VecDeque::new()),
            }),
        }
    }

    pub fn spawn(&self, spec: PtySpawnSpec) -> Result<(), TerminalError> {
        self.spawn_with_shell_history(spec, None)
    }

    fn spawn_with_shell_history(
        &self,
        spec: PtySpawnSpec,
        shell_history: Option<ShellHistory>,
    ) -> Result<(), TerminalError> {
        let reservation = self.reserve_launch(&spec.session_id, spec.runtime_epoch)?;
        if reservation.cancelled() {
            return Err(TerminalError::LaunchCancelled);
        }
        let grid = self.spawn_grid(&spec.session_id);
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: grid.rows,
                cols: grid.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|error| TerminalError::Pty(error.to_string()))?;
        let mut command = CommandBuilder::new(&spec.program);
        command.env_clear();
        for arg in &spec.args {
            command.arg(arg);
        }
        for (key, value) in spec.environment.entries() {
            command.env(key, value);
        }
        command.cwd(Path::new(&spec.cwd));
        let mut child = pair
            .slave
            .spawn_command(command)
            .map_err(|error| TerminalError::Pty(error.to_string()))?;
        // Attach process-tree containment immediately after spawn, before the
        // child can fan out. Descendants spawned after this attachment are
        // contained; the tiny pre-attachment window is an accepted race
        // documented on ProcessTreeGuard.
        let process_tree_guard = match child.process_id() {
            Some(process_id) => match termloop_platform::attach_process_tree_guard(process_id) {
                Ok(guard) => Some(guard),
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(TerminalError::Pty(error.to_string()));
                }
            },
            None => None,
        };
        if reservation.cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(TerminalError::LaunchCancelled);
        }
        let ownership_record = if let Some(directory) = self.inner.process_registry.as_ref() {
            let process_id = child.process_id().ok_or_else(|| {
                TerminalError::Pty("spawned PTY process identity was unavailable".into())
            })?;
            match termloop_platform::register_existing_tracked_process(
                directory,
                &spec.session_id,
                process_id,
            ) {
                Ok(record) => Some(record),
                Err(termloop_platform::PlatformError::Io(error))
                    if error.kind() == std::io::ErrorKind::AlreadyExists =>
                {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(TerminalError::OwnershipConflict);
                }
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(TerminalError::Pty(error.to_string()));
                }
            }
        } else {
            None
        };
        if reservation.cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(TerminalError::LaunchCancelled);
        }
        drop(pair.slave);
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|error| TerminalError::Pty(error.to_string()))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|error| TerminalError::Pty(error.to_string()))?;
        let output_activity = OutputActivityTracker::default();
        let input_readiness = InputReadinessTracker::default();
        let writer_tx = input_writer::spawn(
            writer,
            output_activity.clone(),
            spec.session_id.clone(),
            spec.runtime_epoch,
        );
        // 256 × 16 KiB reader chunks caps the daemon-side replay-free fan-out
        // buffer at 4 MiB per live session.
        let (events, _) = broadcast::channel(256);
        let reader_events = events.clone();
        let reader_input_readiness = input_readiness.clone();
        let reader_output_activity = output_activity.clone();
        let client_input_activity = Arc::new(ClientInputActivity::default());
        let reader_client_input_activity = Arc::clone(&client_input_activity);
        let recent_replay = Arc::new(Mutex::new(RecentReplay {
            enabled: spec.recent_output_replay,
            origin_grid: grid,
            grid,
            ..RecentReplay::default()
        }));
        if let Some(history) = &shell_history {
            let mut replay = recent_replay.lock().expect("recent replay buffer poisoned");
            for chunk in history.replay_prefix().chunks(MAX_IO_CHUNK_BYTES) {
                replay.record_output(chunk);
            }
        }
        let reader_shell_history = shell_history.clone();
        let reader_recent_replay = recent_replay.clone();
        let lifecycle_events = self.inner.lifecycle.clone();
        let activity_events = self.inner.activity.clone();
        let lifecycle_session_id = spec.session_id.clone();
        let lifecycle_epoch = spec.runtime_epoch;
        std::thread::spawn(move || {
            let mut buffer = [0_u8; MAX_IO_CHUNK_BYTES];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => {
                        if let Some(history) = &reader_shell_history {
                            history.close();
                        }
                        reader_input_readiness.close();
                        reader_output_activity.close();
                        let mut replay = reader_recent_replay
                            .lock()
                            .expect("recent replay buffer poisoned");
                        replay.record_eof();
                        let _ = reader_events.send(StreamEvent::Event(TerminalEvent::Eof));
                        drop(replay);
                        let _ = lifecycle_events.send(TerminalLifecycleEvent {
                            session_id: lifecycle_session_id.clone(),
                            runtime_epoch: lifecycle_epoch,
                            kind: TerminalLifecycleEventKind::Eof,
                        });
                        break;
                    }
                    Ok(count) => {
                        let bytes = buffer[..count].to_vec();
                        if let Some(history) = &reader_shell_history {
                            history.record(&bytes);
                        }
                        reader_client_input_activity.record_output(&bytes);
                        reader_input_readiness.record(&bytes);
                        reader_output_activity.record(&bytes);
                        let _ = activity_events.send(TerminalActivityEvent {
                            session_id: lifecycle_session_id.clone(),
                            runtime_epoch: lifecycle_epoch,
                        });
                        let mut replay = reader_recent_replay
                            .lock()
                            .expect("recent replay buffer poisoned");
                        replay.record_output(&bytes);
                        let _ =
                            reader_events.send(StreamEvent::Event(TerminalEvent::Output(bytes)));
                        drop(replay);
                    }
                    Err(_) => {
                        if let Some(history) = &reader_shell_history {
                            history.close();
                        }
                        reader_input_readiness.close();
                        reader_output_activity.close();
                        let mut replay = reader_recent_replay
                            .lock()
                            .expect("recent replay buffer poisoned");
                        replay.record_eof();
                        let _ = reader_events.send(StreamEvent::Event(TerminalEvent::Eof));
                        drop(replay);
                        let _ = lifecycle_events.send(TerminalLifecycleEvent {
                            session_id: lifecycle_session_id.clone(),
                            runtime_epoch: lifecycle_epoch,
                            kind: TerminalLifecycleEventKind::Eof,
                        });
                        break;
                    }
                }
            }
        });
        let runtime = Arc::new(Mutex::new(Runtime {
            epoch: spec.runtime_epoch,
            user_input_sequence: 0,
            user_input_mutation_sequence: 0,
            client_input_activity,
            retain_after_exit: false,
            exit_reported: false,
            writer: writer_tx,
            master: pair.master,
            child,
            events,
            input_readiness,
            output_activity,
            recent_replay,
            shell_history,
            _ownership_record: ownership_record,
            _process_tree_guard: process_tree_guard,
        }));
        let mut registry = self
            .inner
            .runtimes
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if reservation.cancelled() {
            drop(registry);
            let mut runtime = runtime
                .lock()
                .map_err(|_| TerminalError::RegistryPoisoned)?;
            terminate_child(runtime.child.as_mut())?;
            return Err(TerminalError::LaunchCancelled);
        }
        if registry.contains_key(&spec.session_id) {
            drop(registry);
            let mut runtime = runtime
                .lock()
                .map_err(|_| TerminalError::RegistryPoisoned)?;
            terminate_child(runtime.child.as_mut())?;
            return Err(TerminalError::SessionExists);
        }
        registry.insert(spec.session_id, runtime);
        drop(registry);
        Ok(())
    }

    fn reserve_launch(
        &self,
        session_id: &str,
        runtime_epoch: u64,
    ) -> Result<LaunchReservation, TerminalError> {
        let registry = self
            .inner
            .runtimes
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if registry.contains_key(session_id) {
            return Err(TerminalError::SessionExists);
        }
        let mut launching = self
            .inner
            .launching
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if launching.contains_key(session_id) {
            return Err(TerminalError::SessionExists);
        }
        let state = Arc::new(LaunchReservationState {
            runtime_epoch,
            cancelled: AtomicBool::new(false),
        });
        launching.insert(session_id.to_owned(), state.clone());
        drop(launching);
        drop(registry);
        Ok(LaunchReservation {
            inner: self.inner.clone(),
            session_id: session_id.to_owned(),
            state,
        })
    }

    pub fn contains_session(&self, session_id: &str) -> Result<bool, TerminalError> {
        let registry = self
            .inner
            .runtimes
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if registry.contains_key(session_id) {
            return Ok(true);
        }
        let launching = self
            .inner
            .launching
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        Ok(launching.contains_key(session_id))
    }

    /// The first process of each PTY that still runs, by Session. One that is
    /// just being resized, written to or stopped is left out instead of waited
    /// for, and an ended one because its id may be another process's by now.
    pub fn root_processes(&self) -> HashMap<String, u32> {
        let Ok(registry) = self.inner.runtimes.lock() else {
            return HashMap::new();
        };
        registry
            .iter()
            .filter_map(|(session_id, runtime)| {
                let mut runtime = runtime.try_lock().ok()?;
                let running = runtime.child.try_wait().ok()?.is_none();
                let process_id = runtime.child.process_id().filter(|_| running)?;
                Some((session_id.clone(), process_id))
            })
            .collect()
    }

    /// Observes whether the exact PTY generation still has a live child.
    ///
    /// This does not reap or deregister the runtime. Lifecycle policy remains
    /// with core; terminal only reports the provider-neutral process fact.
    pub fn session_is_running(
        &self,
        session_id: &str,
        runtime_epoch: u64,
    ) -> Result<bool, TerminalError> {
        let registry = self
            .inner
            .runtimes
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        let runtime = registry.get(session_id).cloned();
        if runtime.is_none() {
            let launching = self
                .inner
                .launching
                .lock()
                .map_err(|_| TerminalError::RegistryPoisoned)?;
            return Ok(launching.get(session_id).is_some_and(|launch| {
                launch.runtime_epoch == runtime_epoch && !launch.cancelled.load(Ordering::Acquire)
            }));
        }
        drop(registry);
        let runtime = runtime.expect("runtime presence was checked above");
        let mut runtime = runtime
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if runtime.epoch != runtime_epoch {
            return Ok(false);
        }
        runtime
            .child
            .try_wait()
            .map(|status| status.is_none())
            .map_err(|error| TerminalError::Pty(error.to_string()))
    }

    pub fn terminate_all(&self) -> Result<(), TerminalError> {
        let registry = self
            .inner
            .runtimes
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        let launching = self
            .inner
            .launching
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        let mut session_ids = registry.keys().cloned().collect::<Vec<_>>();
        for session_id in launching.keys() {
            if !session_ids.contains(session_id) {
                session_ids.push(session_id.clone());
            }
        }
        drop(launching);
        drop(registry);
        let mut first_error = None;
        for session_id in session_ids {
            if let Err(error) = self.terminate(&session_id)
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn runtime(&self, session_id: &str) -> Result<SharedRuntime, TerminalError> {
        self.inner
            .runtimes
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?
            .get(session_id)
            .cloned()
            .ok_or(TerminalError::SessionNotFound)
    }

    pub fn subscribe(
        &self,
        session_id: &str,
        epoch: u64,
    ) -> Result<TerminalSubscription, TerminalError> {
        self.subscribe_with_replay_options(
            session_id,
            epoch,
            MAX_RECENT_REPLAY_BYTES,
            MAX_IO_CHUNK_BYTES,
        )
    }

    /// Subscribes with the same gap-free replay-to-live handoff while allowing a
    /// bounded client to request a smaller newest suffix than the retained 1 MiB ring.
    pub fn subscribe_with_replay_options(
        &self,
        session_id: &str,
        epoch: u64,
        max_replay_bytes: usize,
        max_replay_chunk_bytes: usize,
    ) -> Result<TerminalSubscription, TerminalError> {
        let runtime = self.runtime(session_id)?;
        let runtime = runtime
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if runtime.epoch != epoch {
            return Err(TerminalError::SessionNotFound);
        }
        let recent = runtime
            .recent_replay
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        // Create the live receiver while holding the same lock used by the
        // reader around buffer+publish. This makes the handoff gap-free and
        // prevents one chunk from appearing in both replay and live.
        let live = runtime.events.subscribe();
        let replay = recent.stream_snapshot(max_replay_bytes, max_replay_chunk_bytes);
        Ok(TerminalSubscription {
            replay,
            live,
            replay_mouse_modes: recent.mouse_modes.snapshot(),
            grid_events: false,
        })
    }

    pub fn subscribe_lifecycle(&self) -> broadcast::Receiver<TerminalLifecycleEvent> {
        self.inner.lifecycle.subscribe()
    }

    pub fn subscribe_activity(&self) -> broadcast::Receiver<TerminalActivityEvent> {
        self.inner.activity.subscribe()
    }

    /// Keeps one exited runtime in the registry so a late attachment can replay
    /// its bounded in-memory output. The caller still owns Session lifecycle and
    /// must explicitly terminate the retained runtime before reusing its ID.
    pub fn set_exit_replay_retention(
        &self,
        session_id: &str,
        epoch: u64,
        retain: bool,
    ) -> Result<(), TerminalError> {
        let runtime = self.runtime(session_id)?;
        let mut runtime = runtime
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if runtime.epoch != epoch {
            return Err(TerminalError::SessionNotFound);
        }
        runtime.retain_after_exit = retain;
        Ok(())
    }

    pub fn input(&self, session_id: &str, bytes: &[u8]) -> Result<(), TerminalError> {
        if bytes.len() > MAX_IO_CHUNK_BYTES {
            return Err(TerminalError::Pty("input chunk exceeds 16 KiB".to_owned()));
        }
        self.enqueue_input(session_id, bytes)
    }

    /// Enqueues direct client terminal input and advances a byte-free sequence
    /// for input capable of mutating or submitting TUI state. Negotiated
    /// protocol traffic and no-button pointer motion share this byte stream but
    /// cannot edit the composer, so the terminal-owned classifier excludes them.
    pub fn input_user(
        &self,
        session_id: &str,
        runtime_epoch: u64,
        bytes: &[u8],
    ) -> Result<(), TerminalError> {
        self.enqueue_user_input(session_id, runtime_epoch, bytes, false)
            .map(drop)
    }

    /// Enqueues direct client input and returns a byte-free receipt that only
    /// completes after the dedicated writer flushed the bytes to the PTY.
    pub fn input_user_receipted(
        &self,
        session_id: &str,
        runtime_epoch: u64,
        bytes: &[u8],
    ) -> Result<PendingInputWrite, TerminalError> {
        if bytes.is_empty() {
            return Err(TerminalError::Pty(
                "invalid receipted user input".to_owned(),
            ));
        }
        self.enqueue_user_input(session_id, runtime_epoch, bytes, true)?
            .ok_or_else(|| TerminalError::Pty("terminal input receipt was unavailable".to_owned()))
    }

    fn enqueue_user_input(
        &self,
        session_id: &str,
        runtime_epoch: u64,
        bytes: &[u8],
        receipted: bool,
    ) -> Result<Option<PendingInputWrite>, TerminalError> {
        if bytes.len() > MAX_IO_CHUNK_BYTES {
            return Err(TerminalError::Pty(
                "user input chunk exceeds 16 KiB".to_owned(),
            ));
        }
        if bytes.is_empty() {
            return Ok(None);
        }
        let runtime = self.runtime(session_id)?;
        let mut runtime = runtime
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if runtime.epoch != runtime_epoch {
            return Err(TerminalError::SessionNotFound);
        }
        let (request, pending) = if receipted {
            let (request, pending) = InputRequest::receipted_bytes(bytes.to_vec(), runtime_epoch);
            (request, Some(pending))
        } else {
            (InputRequest::bytes(bytes.to_vec()), None)
        };
        enqueue_request(&runtime.writer, request)?;
        match runtime.client_input_activity.classify(bytes) {
            ClientInputActivityKind::None => {}
            ClientInputActivityKind::SubmitOnly => {
                runtime.user_input_sequence = runtime.user_input_sequence.saturating_add(1);
            }
            ClientInputActivityKind::Mutating => {
                runtime.user_input_sequence = runtime.user_input_sequence.saturating_add(1);
                runtime.user_input_mutation_sequence =
                    runtime.user_input_mutation_sequence.saturating_add(1);
            }
        }
        Ok(pending)
    }

    pub fn user_input_sequence(
        &self,
        session_id: &str,
        runtime_epoch: u64,
    ) -> Result<u64, TerminalError> {
        let runtime = self.runtime(session_id)?;
        let runtime = runtime
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if runtime.epoch != runtime_epoch {
            return Err(TerminalError::SessionNotFound);
        }
        Ok(runtime.user_input_sequence)
    }

    pub fn user_input_activity(
        &self,
        session_id: &str,
        runtime_epoch: u64,
    ) -> Result<UserInputActivitySnapshot, TerminalError> {
        let runtime = self.runtime(session_id)?;
        let runtime = runtime
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if runtime.epoch != runtime_epoch {
            return Err(TerminalError::SessionNotFound);
        }
        Ok(UserInputActivitySnapshot {
            sequence: runtime.user_input_sequence,
            mutation_sequence: runtime.user_input_mutation_sequence,
        })
    }

    /// Number of complete cursor-position reports any client sent for this
    /// runtime's negotiated DSR queries. Byte-free; a fresh runtime starts at 0.
    pub fn client_cursor_position_replies(
        &self,
        session_id: &str,
        runtime_epoch: u64,
    ) -> Result<u64, TerminalError> {
        let runtime = self.runtime(session_id)?;
        let runtime = runtime
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if runtime.epoch != runtime_epoch {
            return Err(TerminalError::SessionNotFound);
        }
        Ok(runtime.client_input_activity.cursor_position_replies())
    }

    /// Waits only for a response that the terminal already classified as a
    /// query-bound protocol reply to finish arriving. No PTY bytes are retained
    /// or exposed, and ordinary user input never satisfies this wait.
    pub fn wait_for_client_protocol_reply_settlement(
        &self,
        session_id: &str,
        runtime_epoch: u64,
        timeout: Duration,
    ) -> Result<bool, TerminalError> {
        let runtime = self.runtime(session_id)?;
        let activity = {
            let runtime = runtime
                .lock()
                .map_err(|_| TerminalError::RegistryPoisoned)?;
            if runtime.epoch != runtime_epoch {
                return Err(TerminalError::SessionNotFound);
            }
            Arc::clone(&runtime.client_input_activity)
        };
        Ok(activity.wait_for_protocol_reply_settlement(timeout))
    }

    /// Enqueues one caller-composed input sequence without allowing another
    /// producer to interleave bytes inside it. Content and authorization remain
    /// the caller's responsibility; terminal owns only bounded PTY mechanics.
    pub fn input_atomic(&self, session_id: &str, bytes: &[u8]) -> Result<(), TerminalError> {
        if bytes.len() > MAX_ATOMIC_INPUT_BYTES {
            return Err(TerminalError::Pty(
                "atomic input exceeds 192 KiB".to_owned(),
            ));
        }
        self.enqueue_input(session_id, bytes)
    }

    fn enqueue_input(&self, session_id: &str, bytes: &[u8]) -> Result<(), TerminalError> {
        let runtime = self.runtime(session_id)?;
        let runtime = runtime
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        enqueue_request(&runtime.writer, InputRequest::bytes(bytes.to_vec()))
    }

    /// Queues one bounded atomic input and returns a byte-free handle that
    /// confirms the writer reached and flushed the PTY. Waiting on the handle
    /// is intentionally separate so callers never hold their orchestration
    /// lock across PTY I/O.
    pub fn input_atomic_receipted(
        &self,
        session_id: &str,
        runtime_epoch: u64,
        bytes: &[u8],
    ) -> Result<PendingInputWrite, TerminalError> {
        if bytes.is_empty() || bytes.len() > MAX_ATOMIC_INPUT_BYTES {
            return Err(TerminalError::Pty(
                "invalid receipted atomic input".to_owned(),
            ));
        }
        let runtime = self.runtime(session_id)?;
        let runtime = runtime
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if runtime.epoch != runtime_epoch {
            return Err(TerminalError::SessionNotFound);
        }
        let (request, pending) = InputRequest::receipted_bytes(bytes.to_vec(), runtime_epoch);
        enqueue_request(&runtime.writer, request)?;
        Ok(pending)
    }

    /// Atomically checks that no terminal-protocol reply is half-written and,
    /// only then, queues one input part. Ordinary client input does not block
    /// this primitive; the caller owns whether its single submit should follow
    /// user edits already serialized ahead of it.
    pub fn input_atomic_receipted_if_protocol_settled(
        &self,
        session_id: &str,
        runtime_epoch: u64,
        bytes: &[u8],
    ) -> Result<PendingInputWrite, TerminalError> {
        if bytes.is_empty() || bytes.len() > MAX_ATOMIC_INPUT_BYTES {
            return Err(TerminalError::Pty(
                "invalid receipted atomic input".to_owned(),
            ));
        }
        let runtime = self.runtime(session_id)?;
        let runtime = runtime
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if runtime.epoch != runtime_epoch {
            return Err(TerminalError::SessionNotFound);
        }
        if runtime
            .client_input_activity
            .has_incomplete_protocol_reply()
        {
            return Err(TerminalError::ProtocolReplyPending);
        }
        let (request, pending) = InputRequest::receipted_bytes(bytes.to_vec(), runtime_epoch);
        enqueue_request(&runtime.writer, request)?;
        Ok(pending)
    }

    /// Captures a byte-free output generation for one exact PTY epoch. A
    /// generated-input coordinator can wait for post-write rendering to settle
    /// without reading or parsing terminal content.
    pub fn output_activity_snapshot(
        &self,
        session_id: &str,
        runtime_epoch: u64,
    ) -> Result<OutputActivitySnapshot, TerminalError> {
        let runtime = self.runtime(session_id)?;
        let runtime = runtime
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if runtime.epoch != runtime_epoch {
            return Err(TerminalError::SessionNotFound);
        }
        runtime
            .output_activity
            .snapshot(session_id.to_owned(), runtime_epoch)
            .map_err(|_| TerminalError::RegistryPoisoned)
    }

    /// Captures bounded structural input-readiness facts for one exact PTY
    /// epoch. The snapshot retains no terminal bytes and applies no
    /// provider-specific readiness policy.
    pub fn input_readiness_snapshot(
        &self,
        session_id: &str,
        runtime_epoch: u64,
    ) -> Result<InputReadinessSnapshot, TerminalError> {
        let runtime = self.runtime(session_id)?;
        let runtime = runtime
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if runtime.epoch != runtime_epoch {
            return Err(TerminalError::SessionNotFound);
        }
        runtime
            .input_readiness
            .snapshot(session_id.to_owned(), runtime_epoch)
            .map_err(|_| TerminalError::RegistryPoisoned)
    }

    /// Queues a small ordered input sequence on the PTY writer. The dedicated
    /// writer inserts a short gap between chunks so interactive TUIs can
    /// distinguish pasted multiline content from the following Enter key.
    pub fn input_sequence(
        &self,
        session_id: &str,
        chunks: &[Vec<u8>],
    ) -> Result<(), TerminalError> {
        validate_input_sequence(chunks)?;
        let runtime = self.runtime(session_id)?;
        let runtime = runtime
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        enqueue_request(&runtime.writer, InputRequest::sequence(chunks.to_vec()))
    }

    /// Receipt-bearing form of `input_sequence`. This remains a transport
    /// primitive: callers own content, readiness, and submission policy.
    pub fn input_sequence_receipted(
        &self,
        session_id: &str,
        runtime_epoch: u64,
        chunks: &[Vec<u8>],
    ) -> Result<PendingInputWrite, TerminalError> {
        validate_input_sequence(chunks)?;
        let runtime = self.runtime(session_id)?;
        let runtime = runtime
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if runtime.epoch != runtime_epoch {
            return Err(TerminalError::SessionNotFound);
        }
        let (request, pending) = InputRequest::receipted_sequence(chunks.to_vec(), runtime_epoch);
        enqueue_request(&runtime.writer, request)?;
        Ok(pending)
    }

    pub fn resize(&self, session_id: &str, rows: u16, cols: u16) -> Result<(), TerminalError> {
        let runtime = self.runtime(session_id)?;
        {
            let runtime = runtime
                .lock()
                .map_err(|_| TerminalError::RegistryPoisoned)?;
            runtime
                .master
                .resize(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(|error| TerminalError::Pty(error.to_string()))?;
            // Publish under the same ring lock the reader holds around buffer+send, so
            // the change lands between the bytes laid out before and after it.
            // Degenerate geometry from a surface still laying out is not published.
            if let Some(grid) = TerminalGrid::new(rows, cols) {
                let mut recent = runtime
                    .recent_replay
                    .lock()
                    .map_err(|_| TerminalError::RegistryPoisoned)?;
                if recent.record_grid(grid) {
                    let _ = runtime.events.send(StreamEvent::Grid(grid));
                }
            }
        }
        // A client only reports geometry it is really rendering, so an applied
        // resize is the one fact available about the surface this Session and
        // the next one will open into.
        if let Some(grid) = TerminalGrid::new(rows, cols)
            && let Ok(mut grids) = self.inner.spawn_grids.lock()
        {
            grids.record(session_id, grid);
        }
        Ok(())
    }

    /// Size the next PTY for `session_id` opens at: the grid a client last
    /// rendered that Session at, otherwise the most recent grid any client
    /// reported, otherwise the fallback.
    pub fn spawn_grid(&self, session_id: &str) -> TerminalGrid {
        self.inner
            .spawn_grids
            .lock()
            .map(|grids| grids.resolve(session_id))
            .unwrap_or(TerminalGrid::FALLBACK)
    }

    /// Restores grids observed before a daemon restart. Terminal keeps this
    /// memory in process; persisting it across restarts belongs to the daemon
    /// that owns the state directory.
    pub fn seed_terminal_grids(&self, memory: TerminalGridMemory) {
        if let Ok(mut grids) = self.inner.spawn_grids.lock() {
            grids.seed(memory);
        }
    }

    pub fn terminal_grids(&self) -> TerminalGridMemory {
        self.inner
            .spawn_grids
            .lock()
            .map(|grids| grids.snapshot())
            .unwrap_or_default()
    }

    pub fn terminate(&self, session_id: &str) -> Result<(), TerminalError> {
        self.terminate_selected(session_id, None)
    }

    /// Stops only the selected runtime generation. A missing or replaced
    /// generation returns SessionNotFound without touching its successor.
    pub fn terminate_epoch(
        &self,
        session_id: &str,
        runtime_epoch: u64,
    ) -> Result<(), TerminalError> {
        self.terminate_selected(session_id, Some(runtime_epoch))
    }

    fn terminate_selected(
        &self,
        session_id: &str,
        runtime_epoch: Option<u64>,
    ) -> Result<(), TerminalError> {
        let registry = self
            .inner
            .runtimes
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        let runtime = registry.get(session_id).cloned();
        let Some(runtime) = runtime else {
            let launching = self
                .inner
                .launching
                .lock()
                .map_err(|_| TerminalError::RegistryPoisoned)?;
            let launch = launching
                .get(session_id)
                .filter(|launch| runtime_epoch.is_none_or(|epoch| launch.runtime_epoch == epoch))
                .cloned()
                .ok_or(TerminalError::SessionNotFound)?;
            launch.cancelled.store(true, Ordering::Release);
            return Ok(());
        };
        drop(registry);
        {
            // Only this Session is locked while its child is signalled and
            // reaped. The registry remains available to every unrelated PTY.
            let mut runtime_guard = runtime
                .lock()
                .map_err(|_| TerminalError::RegistryPoisoned)?;
            if runtime_epoch.is_some_and(|epoch| runtime_guard.epoch != epoch) {
                return Err(TerminalError::SessionNotFound);
            }
            if let Some(history) = &runtime_guard.shell_history {
                history.remember_directory(runtime_guard.child.process_id());
            }
            terminate_child(runtime_guard.child.as_mut())?;
            if let Some(history) = &runtime_guard.shell_history {
                history.wait_closed();
            }
        }

        let mut registry = self
            .inner
            .runtimes
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        if registry
            .get(session_id)
            .is_some_and(|registered| Arc::ptr_eq(registered, &runtime))
        {
            registry.remove(session_id);
        }
        Ok(())
    }

    /// Stops and reaps the process tree while retaining the bounded replay
    /// runtime for a later read-only attachment. Input to the exited child will
    /// fail naturally; explicit Session close removes the retained runtime via
    /// `terminate`.
    pub fn terminate_and_retain_output(&self, session_id: &str) -> Result<(), TerminalError> {
        let runtime = self.runtime(session_id)?;
        let mut runtime = runtime
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?;
        runtime.retain_after_exit = true;
        terminate_child(runtime.child.as_mut())
    }

    /// Reaps the entire tree before reporting a natural exit. This can block
    /// during process termination and must run outside the serialized Core lock.
    pub fn reap_exited(&self) -> Result<Vec<ReapedTerminal>, TerminalError> {
        let runtimes: Vec<_> = self
            .inner
            .runtimes
            .lock()
            .map_err(|_| TerminalError::RegistryPoisoned)?
            .iter()
            .map(|(session_id, runtime)| (session_id.clone(), runtime.clone()))
            .collect();
        let mut ready = Vec::new();
        for (session_id, runtime) in &runtimes {
            let mut runtime = match runtime.try_lock() {
                Ok(runtime) => runtime,
                Err(TryLockError::WouldBlock) => continue,
                Err(TryLockError::Poisoned(_)) => return Err(TerminalError::RegistryPoisoned),
            };
            match runtime.child.try_wait() {
                Ok(Some(status)) if !runtime.exit_reported => {
                    // A leader's exit does not prove its descendants stopped.
                    // Keep ownership reachable if tree termination fails, and
                    // do not consume any exits until the whole sweep succeeds.
                    terminate_child(runtime.child.as_mut())?;
                    ready.push(ReapedTerminal {
                        session_id: session_id.to_owned(),
                        runtime_epoch: runtime.epoch,
                        exit_code: status.exit_code(),
                    });
                }
                Ok(Some(_)) => {}
                Ok(None) => {}
                Err(error) => return Err(TerminalError::Pty(error.to_string())),
            }
        }
        let mut exited = Vec::new();
        for event in ready {
            let (_, observed_runtime) = runtimes
                .iter()
                .find(|(id, _)| id == &event.session_id)
                .expect("reaped runtime came from this sweep");
            let mut runtime = match observed_runtime.try_lock() {
                Ok(runtime) => runtime,
                Err(TryLockError::WouldBlock) => continue,
                Err(TryLockError::Poisoned(_)) => return Err(TerminalError::RegistryPoisoned),
            };
            if runtime.exit_reported {
                continue;
            }
            runtime.exit_reported = true;
            let retain = runtime.retain_after_exit;
            drop(runtime);
            let mut registry = self
                .inner
                .runtimes
                .lock()
                .map_err(|_| TerminalError::RegistryPoisoned)?;
            if !retain
                && registry
                    .get(&event.session_id)
                    .is_some_and(|registered| Arc::ptr_eq(registered, observed_runtime))
            {
                registry.remove(&event.session_id);
            }
            exited.push(event);
        }
        Ok(exited)
    }
}

fn validate_input_sequence(chunks: &[Vec<u8>]) -> Result<(), TerminalError> {
    let total_bytes = chunks
        .iter()
        .try_fold(0_usize, |total, chunk| total.checked_add(chunk.len()));
    if chunks.len() < 2
        || chunks.len() > MAX_INPUT_SEQUENCE_CHUNKS
        || chunks.iter().any(Vec::is_empty)
        || total_bytes.is_none_or(|total| total > MAX_ATOMIC_INPUT_BYTES)
    {
        return Err(TerminalError::Pty("invalid input sequence".to_owned()));
    }
    Ok(())
}

fn enqueue_request(
    writer: &mpsc::SyncSender<InputRequest>,
    request: InputRequest,
) -> Result<(), TerminalError> {
    match writer.try_send(request) {
        Ok(()) => Ok(()),
        Err(mpsc::TrySendError::Full(_)) => Err(TerminalError::InputQueueFull),
        Err(mpsc::TrySendError::Disconnected(_)) => Err(TerminalError::InputWriterUnavailable),
    }
}

fn terminate_child(child: &mut (dyn Child + Send + Sync)) -> Result<(), TerminalError> {
    let exited = child
        .try_wait()
        .map_err(|error| TerminalError::Pty(error.to_string()))?
        .is_some();

    let Some(process_id) = child.process_id() else {
        if exited {
            return Ok(());
        }
        child
            .kill()
            .map_err(|error| TerminalError::Pty(error.to_string()))?;
        return wait_for_exit(child, KILL_REAP_TIMEOUT);
    };
    if exited
        && termloop_platform::wait_for_process_tree_exit(process_id, Duration::ZERO)
            .map_err(|error| TerminalError::Pty(error.to_string()))?
    {
        return Ok(());
    }

    // A typed GracefulUnsupported outcome (Windows: a consoleless daemon has
    // no reliable cross-console graceful signal) means nothing was delivered,
    // so the phase's grace wait is skipped and the ladder escalates
    // immediately. Unix delivery — and any delivery error — keeps the grace
    // wait exactly as before. Note the ConPTY master is intentionally still
    // open here (it drops with the Runtime after termination), so no ConPTY
    // close event precedes the kill; the job-object kill is the effective
    // Windows path.
    let hangup = termloop_platform::signal_process_tree(
        process_id,
        termloop_platform::ProcessTreeSignal::Hangup,
    );
    if !matches!(
        hangup,
        Ok(termloop_platform::SignalDelivery::GracefulUnsupported)
    ) && wait_for_tree_and_child_exit_until(child, process_id, Instant::now() + HANGUP_GRACE)?
    {
        return Ok(());
    }

    let terminate = termloop_platform::signal_process_tree(
        process_id,
        termloop_platform::ProcessTreeSignal::Terminate,
    );
    if !matches!(
        terminate,
        Ok(termloop_platform::SignalDelivery::GracefulUnsupported)
    ) && wait_for_tree_and_child_exit_until(child, process_id, Instant::now() + TERMINATE_GRACE)?
    {
        return Ok(());
    }

    if let Err(error) = termloop_platform::signal_process_tree(
        process_id,
        termloop_platform::ProcessTreeSignal::Kill,
    ) && child
        .try_wait()
        .map_err(|wait_error| TerminalError::Pty(wait_error.to_string()))?
        .is_none()
    {
        return Err(TerminalError::Pty(error.to_string()));
    }
    wait_for_exit(child, KILL_REAP_TIMEOUT)?;
    if termloop_platform::wait_for_process_tree_exit(process_id, KILL_REAP_TIMEOUT)
        .map_err(|error| TerminalError::Pty(error.to_string()))?
    {
        Ok(())
    } else {
        Err(TerminalError::TerminationTimeout)
    }
}

fn wait_for_tree_and_child_exit_until(
    child: &mut (dyn Child + Send + Sync),
    process_id: u32,
    deadline: Instant,
) -> Result<bool, TerminalError> {
    loop {
        let child_exited = child
            .try_wait()
            .map_err(|error| TerminalError::Pty(error.to_string()))?
            .is_some();
        let tree_exited = termloop_platform::wait_for_process_tree_exit(process_id, Duration::ZERO)
            .map_err(|error| TerminalError::Pty(error.to_string()))?;
        if child_exited && tree_exited {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(REAP_POLL_INTERVAL);
    }
}

fn wait_for_exit(
    child: &mut (dyn Child + Send + Sync),
    timeout: Duration,
) -> Result<(), TerminalError> {
    if wait_for_exit_until(child, Instant::now() + timeout)? {
        Ok(())
    } else {
        Err(TerminalError::TerminationTimeout)
    }
}

fn wait_for_exit_until(
    child: &mut (dyn Child + Send + Sync),
    deadline: Instant,
) -> Result<bool, TerminalError> {
    loop {
        if child
            .try_wait()
            .map_err(|error| TerminalError::Pty(error.to_string()))?
            .is_some()
        {
            return Ok(true);
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(false);
        }
        std::thread::sleep(REAP_POLL_INTERVAL.min(deadline.saturating_duration_since(now)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_sequence_gap_outlasts_supported_tui_paste_suppression() {
        const SUPPORTED_TUI_PASTE_SUPPRESSION: Duration = Duration::from_millis(120);

        assert!(INPUT_SEQUENCE_GAP > SUPPORTED_TUI_PASTE_SUPPRESSION);
    }

    #[test]
    fn in_flight_launch_is_visible_cancellable_and_releases_its_reservation() {
        let terminal = TerminalService::default();
        let reservation = terminal.reserve_launch("launching", 7).unwrap();

        assert!(terminal.contains_session("launching").unwrap());
        assert!(terminal.session_is_running("launching", 7).unwrap());
        assert!(matches!(
            terminal.reserve_launch("launching", 7),
            Err(TerminalError::SessionExists)
        ));
        assert!(matches!(
            terminal.terminate_epoch("launching", 6),
            Err(TerminalError::SessionNotFound)
        ));
        assert!(!reservation.cancelled());
        terminal.terminate_epoch("launching", 7).unwrap();
        assert!(!terminal.session_is_running("launching", 7).unwrap());
        assert!(reservation.cancelled());

        drop(reservation);
        assert!(!terminal.contains_session("launching").unwrap());
    }

    use std::time::Duration;

    fn selected_environment_report() -> String {
        let tool_resolves = std::process::Command::new("rustc")
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success());
        format!(
            "CLAUDE_MARKER={}\nSECRET_NONCE={}\nPATH_PRESENT={}\nHOME_PRESENT={}\nTERM={}\nCOLORTERM={}\nLINES_PRESENT={}\nCOLUMNS_PRESENT={}\nTOOL_RESOLVES={}\n",
            std::env::var_os("CLAUDE_CODE_CHILD_SESSION").is_some(),
            std::env::var_os("TERMLOOP_TEST_SECRET_NONCE").is_some(),
            std::env::var_os("PATH").is_some(),
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .is_some(),
            std::env::var("TERM").unwrap_or_default(),
            std::env::var("COLORTERM").unwrap_or_default(),
            std::env::var_os("LINES").is_some(),
            std::env::var_os("COLUMNS").is_some(),
            tool_resolves,
        )
    }

    fn spec(id: &str) -> PtySpawnSpec {
        let (program, args) = termloop_platform::default_shell();
        PtySpawnSpec {
            session_id: id.to_owned(),
            runtime_epoch: 77,
            program,
            args,
            cwd: std::env::current_dir().unwrap().display().to_string(),
            environment: termloop_platform::LaunchEnvironment::os_baseline(),
            recent_output_replay: false,
        }
    }

    #[test]
    fn pty_environment_fixture() {
        std::thread::sleep(Duration::from_millis(50));
        print!("{}", selected_environment_report());
    }

    /// Reports the window size the PTY handed to the child, which is the only
    /// size a TUI can lay its first frame out for.
    #[test]
    fn pty_grid_fixture() {
        // The controlling terminal, not stdin: a test binary re-executed as the
        // PTY child keeps the slave as its controlling terminal even where the
        // harness has replaced its standard input.
        let reported = ["-f", "-F"]
            .into_iter()
            .find_map(|flag| {
                std::process::Command::new("stty")
                    .args([flag, "/dev/tty", "size"])
                    .output()
                    .ok()
                    .filter(|output| output.status.success())
                    .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
            })
            .unwrap_or_default();
        println!("GRID={reported}");
    }

    #[test]
    fn remembered_grids_prefer_the_session_then_the_latest_client_report() {
        let mut grids = SpawnGrids::default();
        assert_eq!(grids.resolve("never-shown"), TerminalGrid::FALLBACK);

        grids.record("narrow-pane", TerminalGrid::new(30, 60).unwrap());
        grids.record("wide-pane", TerminalGrid::new(43, 99).unwrap());

        assert_eq!(
            grids.resolve("narrow-pane"),
            TerminalGrid { rows: 30, cols: 60 }
        );
        assert_eq!(
            grids.resolve("wide-pane"),
            TerminalGrid { rows: 43, cols: 99 }
        );
        assert_eq!(
            grids.resolve("never-shown"),
            TerminalGrid { rows: 43, cols: 99 }
        );
    }

    #[test]
    fn degenerate_client_geometry_is_never_remembered() {
        assert!(TerminalGrid::new(0, 0).is_none());
        assert!(TerminalGrid::new(24, 1).is_none());
        assert!(TerminalGrid::new(1, 80).is_none());
        assert!(TerminalGrid::new(MAX_GRID_ROWS + 1, 80).is_none());
        assert!(TerminalGrid::new(24, MAX_GRID_COLS + 1).is_none());
        assert_eq!(
            TerminalGrid::new(MIN_GRID_ROWS, MIN_GRID_COLS),
            Some(TerminalGrid {
                rows: MIN_GRID_ROWS,
                cols: MIN_GRID_COLS
            })
        );
    }

    #[test]
    fn remembered_grids_stay_bounded_and_survive_a_seeded_restart() {
        let mut grids = SpawnGrids::default();
        for index in 0..MAX_REMEMBERED_GRIDS + 10 {
            grids.record(
                &format!("session-{index}"),
                TerminalGrid::new(24, 100).unwrap(),
            );
        }
        grids.record("kept", TerminalGrid::new(50, 120).unwrap());

        let snapshot = grids.snapshot();
        assert_eq!(snapshot.sessions.len(), MAX_REMEMBERED_GRIDS);
        assert!(!snapshot.sessions.iter().any(|(id, _)| id == "session-0"));

        let mut restarted = SpawnGrids::default();
        restarted.seed(snapshot);
        assert_eq!(
            restarted.resolve("kept"),
            TerminalGrid {
                rows: 50,
                cols: 120
            }
        );
        // The last grid any client reported, not the last one seeded back.
        assert_eq!(
            restarted.resolve("never-shown"),
            TerminalGrid {
                rows: 50,
                cols: 120
            }
        );
    }

    #[tokio::test]
    async fn grid_subscribers_learn_the_opening_grid_and_each_live_change() {
        if termloop_platform::host_requires_long_path_opt_in() {
            eprintln!("UNMEASURED: PTY grid fan-out is exercised on unix hosts");
            return;
        }
        let service = TerminalService::default();
        let mut spawn = spec("geometry");
        spawn.recent_output_replay = true;
        service.spawn(spawn).unwrap();
        service.resize("geometry", 40, 100).unwrap();

        let mut watcher = service
            .subscribe("geometry", 77)
            .unwrap()
            .with_grid_events();
        let plain = service.subscribe("geometry", 77).unwrap();
        assert_eq!(plain.replay_event_count() + 1, watcher.replay_event_count());

        let next_grid = |delivery: TerminalStreamDelivery| match delivery {
            TerminalStreamDelivery::Grid { grid, .. } => Some(grid),
            TerminalStreamDelivery::Event(_) => None,
        };
        assert_eq!(
            next_grid(watcher.recv_stream().await.unwrap()),
            Some(TerminalGrid {
                rows: 40,
                cols: 100
            })
        );
        service.resize("geometry", 0, 0).unwrap();
        service.resize("geometry", 45, 110).unwrap();
        let live = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(grid) = next_grid(watcher.recv_stream().await.unwrap()) {
                    return grid;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(
            live,
            TerminalGrid {
                rows: 45,
                cols: 110
            }
        );

        // The plain subscriber never observes geometry, only bytes and lifecycle.
        drop(plain);
        service.terminate("geometry").unwrap();
    }

    #[tokio::test]
    async fn an_applied_resize_becomes_the_grid_the_next_pty_opens_at() {
        if termloop_platform::host_requires_long_path_opt_in() {
            eprintln!(
                "UNMEASURED: stty fixture is unix-only; Windows ConPTY spawn geometry is not covered here"
            );
            return;
        }
        let service = TerminalService::default();
        service.spawn(spec("shown")).unwrap();

        service.resize("shown", 44, 118).unwrap();
        // Geometry a surface could not be rendering leaves the memory alone.
        service.resize("shown", 0, 0).unwrap();

        assert_eq!(
            service.spawn_grid("shown"),
            TerminalGrid {
                rows: 44,
                cols: 118
            }
        );
        assert_eq!(
            service.spawn_grid("never-shown"),
            TerminalGrid {
                rows: 44,
                cols: 118
            }
        );
        assert_eq!(
            service.terminal_grids(),
            TerminalGridMemory {
                latest: TerminalGrid::new(44, 118),
                sessions: vec![("shown".to_owned(), TerminalGrid::new(44, 118).unwrap())],
            }
        );
        service.terminate("shown").unwrap();
    }

    #[tokio::test]
    async fn a_new_pty_opens_at_the_grid_its_client_last_rendered() {
        if termloop_platform::host_requires_long_path_opt_in() {
            eprintln!(
                "UNMEASURED: stty fixture is unix-only; Windows ConPTY spawn geometry is not covered here"
            );
            return;
        }
        let service = TerminalService::default();
        service.seed_terminal_grids(TerminalGridMemory {
            latest: Some(TerminalGrid::new(31, 113).unwrap()),
            sessions: vec![("narrow".to_owned(), TerminalGrid::new(37, 61).unwrap())],
        });

        for (session_id, expected) in [("narrow", "37 61"), ("fresh", "31 113")] {
            let mut child_spec = spec(session_id);
            child_spec.program = std::env::current_exe()
                .unwrap()
                .into_os_string()
                .into_string()
                .unwrap();
            child_spec.args = vec![
                "--exact".into(),
                "tests::pty_grid_fixture".into(),
                "--nocapture".into(),
            ];
            service.spawn(child_spec).unwrap();
            let mut events = service.subscribe(session_id, 77).unwrap();
            let mut output = Vec::new();
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    match events.recv().await.unwrap() {
                        TerminalEvent::Output(bytes) => {
                            output.extend(bytes);
                            if String::from_utf8_lossy(&output).contains("GRID=") {
                                break;
                            }
                        }
                        TerminalEvent::Eof => break,
                        TerminalEvent::Gap(_) => {}
                    }
                }
            })
            .await
            .unwrap();
            assert!(
                String::from_utf8_lossy(&output).contains(&format!("GRID={expected}")),
                "session {session_id} did not open at {expected}: {}",
                String::from_utf8_lossy(&output)
            );
            service.terminate(session_id).unwrap();
        }
    }

    #[tokio::test]
    async fn pty_environment_is_reconstructed_from_a_poisoned_parent() {
        if termloop_platform::host_requires_long_path_opt_in() {
            eprintln!(
                "UNMEASURED: raw headless ConPTY fixture; renderer-backed Windows PTY coverage lives in core session-launch tests"
            );
            return;
        }
        if std::env::var_os("TERMLOOP_TEST_ENV_REEXEC").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tests::pty_environment_is_reconstructed_from_a_poisoned_parent",
                    "--nocapture",
                ])
                .env("TERMLOOP_TEST_ENV_REEXEC", "1")
                .env("CLAUDE_CODE_CHILD_SESSION", "poisoned-parent")
                .env("TERMLOOP_TEST_SECRET_NONCE", "must-not-cross")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }

        let service = TerminalService::default();
        let mut child_spec = spec("environment");
        child_spec.program = std::env::current_exe()
            .unwrap()
            .into_os_string()
            .into_string()
            .unwrap();
        child_spec.args = vec![
            "--exact".into(),
            "tests::pty_environment_fixture".into(),
            "--nocapture".into(),
        ];
        service.spawn(child_spec).unwrap();
        let mut events = service.subscribe("environment", 77).unwrap();
        let mut output = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), async {
            while let TerminalEvent::Output(bytes) = events.recv().await.unwrap() {
                output.extend(bytes);
            }
        })
        .await
        .unwrap();
        let output = String::from_utf8_lossy(&output);
        assert!(output.contains("CLAUDE_MARKER=false"));
        assert!(output.contains("SECRET_NONCE=false"));
        assert!(output.contains("PATH_PRESENT=true"));
        assert!(output.contains("HOME_PRESENT=true"));
        assert!(output.contains("TERM=xterm-256color"));
        assert!(output.contains("COLORTERM=truecolor"));
        assert!(output.contains("LINES_PRESENT=false"));
        assert!(output.contains("COLUMNS_PRESENT=false"));
        assert!(output.contains("TOOL_RESOLVES=true"));
    }

    #[tokio::test]
    async fn bounded_recent_output_is_replayed_to_each_late_attachment() {
        if termloop_platform::host_requires_long_path_opt_in() {
            eprintln!(
                "UNMEASURED: raw headless ConPTY fixture; renderer-backed Windows PTY coverage lives in core session-launch tests"
            );
            return;
        }
        let service = TerminalService::default();
        let mut child_spec = spec("recent-replay");
        child_spec.recent_output_replay = true;
        child_spec.program = std::env::current_exe()
            .unwrap()
            .into_os_string()
            .into_string()
            .unwrap();
        child_spec.args = vec![
            "--exact".into(),
            "tests::pty_environment_fixture".into(),
            "--nocapture".into(),
        ];
        let mut lifecycle = service.subscribe_lifecycle();
        service.spawn(child_spec).unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let event = lifecycle.recv().await.unwrap();
                if event.session_id == "recent-replay" {
                    break;
                }
            }
        })
        .await
        .unwrap();

        let mut first = service.subscribe("recent-replay", 77).unwrap();
        let mut output = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let TerminalEvent::Output(bytes) = first.recv().await.unwrap() {
                    output.extend(bytes);
                    if String::from_utf8_lossy(&output).contains("PATH_PRESENT=true") {
                        break;
                    }
                }
            }
        })
        .await
        .unwrap();
        assert!(String::from_utf8_lossy(&output).contains("PATH_PRESENT=true"));

        let mut second = service.subscribe("recent-replay", 77).unwrap();
        let mut replayed = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let TerminalEvent::Output(bytes) = second.recv().await.unwrap() {
                    replayed.extend(bytes);
                    if String::from_utf8_lossy(&replayed).contains("PATH_PRESENT=true") {
                        break;
                    }
                }
            }
        })
        .await
        .unwrap();
        assert!(String::from_utf8_lossy(&replayed).contains("PATH_PRESENT=true"));

        let mut third = service.subscribe("recent-replay", 77).unwrap();
        let third_event = tokio::time::timeout(Duration::from_secs(1), third.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(third_event, TerminalEvent::Output(_)));
    }

    #[tokio::test]
    async fn retained_exit_is_reported_once_and_keeps_late_replay_attachable() {
        if termloop_platform::host_requires_long_path_opt_in() {
            eprintln!(
                "UNMEASURED: raw headless ConPTY fixture; renderer-backed Windows PTY coverage lives in core session-launch tests"
            );
            return;
        }
        let service = TerminalService::default();
        let mut child_spec = spec("retained-exit");
        child_spec.recent_output_replay = true;
        child_spec.program = std::env::current_exe()
            .unwrap()
            .into_os_string()
            .into_string()
            .unwrap();
        child_spec.args = vec![
            "--exact".into(),
            "tests::pty_environment_fixture".into(),
            "--nocapture".into(),
        ];
        let mut lifecycle = service.subscribe_lifecycle();
        service.spawn(child_spec).unwrap();
        service
            .set_exit_replay_retention("retained-exit", 77, true)
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let event = lifecycle.recv().await.unwrap();
                if event.session_id == "retained-exit" {
                    break;
                }
            }
        })
        .await
        .unwrap();

        let mut first_reap = Vec::new();
        for _ in 0..100 {
            first_reap = service.reap_exited().unwrap();
            if !first_reap.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(first_reap.len(), 1);
        assert_eq!(first_reap[0].session_id, "retained-exit");
        assert!(service.reap_exited().unwrap().is_empty());
        assert!(service.contains_session("retained-exit").unwrap());

        let mut replay = service.subscribe("retained-exit", 77).unwrap();
        let mut output = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match replay.recv().await.unwrap() {
                    TerminalEvent::Output(bytes) => output.extend(bytes),
                    TerminalEvent::Eof => break,
                    TerminalEvent::Gap(_) => {}
                }
            }
        })
        .await
        .unwrap();
        assert!(String::from_utf8_lossy(&output).contains("PATH_PRESENT=true"));

        service.terminate("retained-exit").unwrap();
        assert!(!service.contains_session("retained-exit").unwrap());
    }

    #[test]
    fn recent_output_ring_keeps_recording_and_marks_eviction() {
        let mut replay = RecentReplay {
            enabled: true,
            ..RecentReplay::default()
        };
        replay.record_output(b"before");
        let first = replay.snapshot();
        assert!(matches!(first.front(), Some(TerminalEvent::Output(bytes)) if bytes == b"before"));

        replay.record_output(b"after");
        let second = replay.snapshot();
        assert!(
            matches!(second.front(), Some(TerminalEvent::Output(bytes)) if bytes == b"beforeafter")
        );

        let large = vec![b'x'; MAX_RECENT_REPLAY_BYTES / 2 + 1];
        replay.record_output(&large);
        replay.record_output(&large);
        let truncated = replay.snapshot();
        assert!(matches!(truncated.front(), Some(TerminalEvent::Gap(count)) if *count > 0));
        assert!(replay.bytes <= MAX_RECENT_REPLAY_BYTES);
    }

    #[test]
    fn late_attachment_retains_mouse_modes_after_startup_output_is_evicted() {
        let mut replay = RecentReplay {
            enabled: true,
            ..RecentReplay::default()
        };
        replay.record_output(b"\x1b[?1000;1002;1003;1006h");
        replay.record_output(&vec![b'x'; MAX_RECENT_REPLAY_BYTES]);
        assert!(matches!(
            replay.snapshot().front(),
            Some(TerminalEvent::Gap(1))
        ));
        assert_eq!(replay.mouse_modes.snapshot(), 0x104);
        replay.record_output(b"\x1b[?1003;1006l");
        assert_eq!(replay.mouse_modes.snapshot(), 0);
    }

    #[test]
    fn attachment_replay_budget_keeps_a_contiguous_newest_suffix() {
        let mut replay = RecentReplay {
            enabled: true,
            ..RecentReplay::default()
        };
        replay.record_output(b"older-");
        replay.record_output(b"middle-");
        replay.record_output(b"latest");

        let snapshot = replay.snapshot_with_options(13, MAX_IO_CHUNK_BYTES);
        assert!(matches!(snapshot.front(), Some(TerminalEvent::Gap(1))));
        assert!(
            matches!(snapshot.get(1), Some(TerminalEvent::Output(bytes)) if bytes == b"middle-latest")
        );
        assert_eq!(
            snapshot
                .iter()
                .filter_map(|event| match event {
                    TerminalEvent::Output(bytes) => Some(bytes.len()),
                    TerminalEvent::Gap(_) | TerminalEvent::Eof => None,
                })
                .sum::<usize>(),
            13
        );
    }

    #[test]
    fn attachment_replay_can_coalesce_the_full_ring_into_large_wire_chunks() {
        let mut replay = RecentReplay {
            enabled: true,
            ..RecentReplay::default()
        };
        for _ in 0..64 {
            replay.record_output(&vec![b'x'; MAX_IO_CHUNK_BYTES]);
        }

        let snapshot = replay.snapshot_with_options(MAX_RECENT_REPLAY_BYTES, 256 * 1024);
        assert_eq!(snapshot.len(), 4);
        assert!(snapshot.iter().all(
            |event| matches!(event, TerminalEvent::Output(bytes) if bytes.len() == 256 * 1024)
        ));
    }

    #[test]
    fn recent_output_snapshot_coalesces_tiny_reads_below_attachment_queue_bound() {
        let mut replay = RecentReplay {
            enabled: true,
            ..RecentReplay::default()
        };
        for _ in 0..2_000 {
            replay.record_output(b"x");
        }

        let snapshot = replay.snapshot();
        assert_eq!(
            snapshot
                .iter()
                .filter(|event| matches!(event, TerminalEvent::Output(_)))
                .count(),
            1
        );
        assert_eq!(
            snapshot
                .iter()
                .filter_map(|event| match event {
                    TerminalEvent::Output(bytes) => Some(bytes.len()),
                    _ => None,
                })
                .sum::<usize>(),
            2_000
        );
    }

    fn grids(snapshot: &VecDeque<StreamEvent>) -> Vec<String> {
        snapshot
            .iter()
            .map(|event| match event {
                StreamEvent::Grid(grid) => format!("grid {}x{}", grid.rows, grid.cols),
                StreamEvent::Event(TerminalEvent::Output(bytes)) => {
                    String::from_utf8_lossy(bytes).into_owned()
                }
                StreamEvent::Event(TerminalEvent::Gap(count)) => format!("gap {count}"),
                StreamEvent::Event(TerminalEvent::Eof) => "eof".to_owned(),
            })
            .collect()
    }

    #[test]
    fn replay_opens_with_its_grid_and_keeps_changes_between_their_bytes() {
        let start = TerminalGrid { rows: 24, cols: 80 };
        let mut replay = RecentReplay {
            enabled: true,
            origin_grid: start,
            grid: start,
            ..RecentReplay::default()
        };
        replay.record_output(b"narrow-");
        assert!(replay.record_grid(TerminalGrid {
            rows: 50,
            cols: 120
        }));
        assert!(!replay.record_grid(TerminalGrid {
            rows: 50,
            cols: 120
        }));
        replay.record_output(b"wide");

        assert_eq!(
            grids(&replay.stream_snapshot(MAX_RECENT_REPLAY_BYTES, MAX_IO_CHUNK_BYTES)),
            ["grid 24x80", "narrow-", "grid 50x120", "wide"]
        );
        // A budget that omits the older bytes opens at the grid the kept bytes used.
        assert_eq!(
            grids(&replay.stream_snapshot(4, MAX_IO_CHUNK_BYTES)),
            ["grid 50x120", "gap 1", "wide"]
        );
    }

    #[test]
    fn evicted_grid_changes_still_open_the_replay() {
        let mut replay = RecentReplay {
            enabled: true,
            ..RecentReplay::default()
        };
        replay.record_grid(TerminalGrid {
            rows: 40,
            cols: 100,
        });
        replay.record_output(&vec![b'x'; MAX_RECENT_REPLAY_BYTES / 2 + 1]);
        replay.record_output(&vec![b'y'; MAX_RECENT_REPLAY_BYTES / 2 + 1]);
        let snapshot = replay.stream_snapshot(MAX_RECENT_REPLAY_BYTES, MAX_IO_CHUNK_BYTES);
        assert!(matches!(
            snapshot.front(),
            Some(StreamEvent::Grid(TerminalGrid {
                rows: 40,
                cols: 100
            }))
        ));
    }

    #[test]
    fn disabled_ring_still_reports_the_current_grid() {
        let mut replay = RecentReplay::default();
        replay.record_grid(TerminalGrid { rows: 30, cols: 90 });
        assert_eq!(
            grids(&replay.stream_snapshot(MAX_RECENT_REPLAY_BYTES, MAX_IO_CHUNK_BYTES)),
            ["grid 30x90"]
        );
    }

    #[test]
    fn recent_output_snapshot_preserves_order_around_non_output_events() {
        let replay = RecentReplay {
            enabled: true,
            events: VecDeque::from([
                StreamEvent::Event(TerminalEvent::Output(b"before".to_vec())),
                StreamEvent::Event(TerminalEvent::Gap(7)),
                StreamEvent::Event(TerminalEvent::Output(b"after".to_vec())),
                StreamEvent::Event(TerminalEvent::Eof),
            ]),
            bytes: 11,
            dropped_frames: 3,
            ..RecentReplay::default()
        };

        let snapshot = replay.snapshot();
        assert!(matches!(snapshot.front(), Some(TerminalEvent::Gap(3))));
        assert!(
            matches!(snapshot.get(1), Some(TerminalEvent::Output(bytes)) if bytes == b"before")
        );
        assert!(matches!(snapshot.get(2), Some(TerminalEvent::Gap(7))));
        assert!(matches!(snapshot.get(3), Some(TerminalEvent::Output(bytes)) if bytes == b"after"));
        assert!(matches!(snapshot.get(4), Some(TerminalEvent::Eof)));
    }

    #[test]
    fn spawn_spec_debug_redacts_environment_values() {
        let mut spawn = spec("redacted");
        spawn.environment = spawn
            .environment
            .with_explicit("TERMLOOP_HOOK_TOKEN", "must-not-appear");
        let debug = format!("{spawn:?}");
        assert!(debug.contains("TERMLOOP_HOOK_TOKEN"));
        assert!(!debug.contains("must-not-appear"));
    }

    #[tokio::test]
    async fn terminal_input_output_and_natural_reap_are_cross_platform() {
        if termloop_platform::host_requires_long_path_opt_in() {
            eprintln!(
                "UNMEASURED: raw headless ConPTY fixture; renderer-backed Windows PTY coverage lives in core session-launch tests"
            );
            return;
        }
        let service = TerminalService::default();
        let mut lifecycle = service.subscribe_lifecycle();
        let mut activity = service.subscribe_activity();
        service.spawn(spec("roundtrip")).unwrap();
        assert!(service.session_is_running("roundtrip", 77).unwrap());
        assert!(!service.session_is_running("roundtrip", 78).unwrap());
        let mut events = service.subscribe("roundtrip", 77).unwrap();
        assert_eq!(service.user_input_sequence("roundtrip", 77).unwrap(), 0);
        service
            .input_user_receipted("roundtrip", 77, b"echo TERMLOOP_USER_INPUT_TEST\r")
            .unwrap()
            .wait(Duration::from_secs(1))
            .unwrap();
        assert_eq!(service.user_input_sequence("roundtrip", 77).unwrap(), 1);
        assert_eq!(
            service.user_input_activity("roundtrip", 77).unwrap(),
            UserInputActivitySnapshot {
                sequence: 1,
                mutation_sequence: 1,
            }
        );
        service.input_user("roundtrip", 77, b"\r").unwrap();
        assert_eq!(
            service.user_input_activity("roundtrip", 77).unwrap(),
            UserInputActivitySnapshot {
                sequence: 2,
                mutation_sequence: 1,
            }
        );
        service
            .input_atomic_receipted_if_protocol_settled("roundtrip", 77, b"\r")
            .unwrap()
            .wait(Duration::from_secs(1))
            .unwrap();
        assert!(matches!(
            service.input_atomic_receipted("roundtrip", 78, b"stale"),
            Err(TerminalError::SessionNotFound)
        ));
        let pending = service
            .input_sequence_receipted(
                "roundtrip",
                77,
                &[b"echo TERMLOOP_TERMINAL_TEST".to_vec(), b"\r".to_vec()],
            )
            .unwrap();
        let receipt = pending.wait(Duration::from_secs(1)).unwrap();
        assert_eq!(receipt.runtime_epoch, 77);
        assert_eq!(receipt.chunks.len(), 2);
        service.input("roundtrip", b"exit\r\n").unwrap();

        let mut output = Vec::new();
        tokio::time::timeout(Duration::from_secs(30), async {
            while let TerminalEvent::Output(bytes) = events.recv().await.unwrap() {
                output.extend(bytes);
            }
        })
        .await
        .unwrap();
        assert!(String::from_utf8_lossy(&output).contains("TERMLOOP_TERMINAL_TEST"));
        let observed_activity = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let event = activity.recv().await.unwrap();
                if event.session_id == "roundtrip" {
                    break event;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(observed_activity.runtime_epoch, 77);
        let lifecycle_event = tokio::time::timeout(Duration::from_secs(1), lifecycle.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(lifecycle_event.session_id, "roundtrip");
        assert_eq!(lifecycle_event.runtime_epoch, 77);
        assert_eq!(lifecycle_event.kind, TerminalLifecycleEventKind::Eof);

        let mut reaped = Vec::new();
        for _ in 0..100 {
            reaped = service.reap_exited().unwrap();
            if !reaped.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            reaped,
            vec![ReapedTerminal {
                session_id: "roundtrip".into(),
                runtime_epoch: 77,
                exit_code: 0,
            }]
        );
        assert!(!service.session_is_running("roundtrip", 77).unwrap());
    }

    #[tokio::test]
    async fn stale_epoch_is_rejected_and_terminate_deregisters_after_wait() {
        let service = TerminalService::default();
        service.spawn(spec("terminate")).unwrap();
        assert!(matches!(
            service.terminate_epoch("terminate", 78),
            Err(TerminalError::SessionNotFound)
        ));
        assert!(service.session_is_running("terminate", 77).unwrap());
        assert!(matches!(
            service.subscribe("terminate", 78),
            Err(TerminalError::SessionNotFound)
        ));
        assert!(matches!(
            service.input("terminate", &vec![0; MAX_IO_CHUNK_BYTES + 1]),
            Err(TerminalError::Pty(_))
        ));
        assert!(matches!(
            service.input_atomic("terminate", &vec![0; MAX_ATOMIC_INPUT_BYTES + 1]),
            Err(TerminalError::Pty(_))
        ));
        assert!(matches!(
            service.input_sequence(
                "terminate",
                &[vec![0; MAX_ATOMIC_INPUT_BYTES], b"\r".to_vec()]
            ),
            Err(TerminalError::Pty(_))
        ));
        service.terminate_epoch("terminate", 77).unwrap();
        assert!(matches!(
            service.subscribe("terminate", 77),
            Err(TerminalError::SessionNotFound)
        ));
    }

    #[test]
    fn terminate_proves_the_entire_pty_process_group_exited() {
        if !termloop_platform::test_support::graceful_tree_signals_supported() {
            return;
        }
        let service = TerminalService::default();
        let nonce = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let root_pid_path =
            std::env::temp_dir().join(format!("termloop-pty-tree-root-{nonce}.pid"));
        let child_pid_path =
            std::env::temp_dir().join(format!("termloop-pty-tree-child-{nonce}.pid"));
        let script = format!(
            "echo $$ > \"{}\"; /bin/sh -c 'trap \"\" HUP TERM; echo $$ > \"{}\"; while :; do sleep 1; done' & wait",
            root_pid_path.display(),
            child_pid_path.display()
        );
        let mut tree = spec("pty-tree");
        tree.program = "/bin/sh".into();
        tree.args = vec!["-c".into(), script];
        service.spawn(tree).unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        while !root_pid_path.exists() || !child_pid_path.exists() {
            assert!(
                Instant::now() < deadline,
                "PTY tree pids were not published"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let root_id = std::fs::read_to_string(&root_pid_path)
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap();

        service.terminate("pty-tree").unwrap();
        assert!(
            termloop_platform::wait_for_process_tree_exit(root_id, Duration::ZERO).unwrap(),
            "PTY descendant survived after its group leader exited"
        );
        let _ = std::fs::remove_file(root_pid_path);
        let _ = std::fs::remove_file(child_pid_path);
    }

    #[test]
    fn graceful_unsupported_termination_skips_grace_phases_and_kills_the_tree() {
        if termloop_platform::test_support::graceful_tree_signals_supported() {
            return;
        }
        let service = TerminalService::default();
        service.spawn(spec("windows-terminate")).unwrap();
        assert!(service.session_is_running("windows-terminate", 77).unwrap());
        let started = Instant::now();
        service.terminate("windows-terminate").unwrap();
        // Hangup/Terminate report GracefulUnsupported on Windows, so both
        // grace waits must be skipped and only the job-object kill remains.
        assert!(
            started.elapsed() < HANGUP_GRACE + TERMINATE_GRACE,
            "graceful-unsupported phases were not skipped"
        );
        assert!(matches!(
            service.subscribe("windows-terminate", 77),
            Err(TerminalError::SessionNotFound)
        ));
    }

    #[test]
    fn signal_ignoring_process_escalates_without_locking_unrelated_sessions() {
        let service = TerminalService::default();
        let ready_file = std::env::temp_dir().join(format!(
            "termloop-stubborn-child-{}-{}.ready",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let Some((program, args)) =
            termloop_platform::test_support::signal_ignoring_process(&ready_file)
        else {
            return;
        };
        let mut stubborn = spec("stubborn");
        stubborn.program = program;
        stubborn.args = args;
        service.spawn(stubborn).unwrap();
        service.spawn(spec("peer")).unwrap();

        let ready_deadline = Instant::now() + Duration::from_secs(5);
        while !ready_file.exists() {
            assert!(
                Instant::now() < ready_deadline,
                "signal traps were not installed"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        let (termination_tx, termination_rx) = mpsc::channel();
        let terminating_service = service.clone();
        std::thread::spawn(move || {
            let _ = termination_tx.send(terminating_service.terminate("stubborn"));
        });

        std::thread::sleep(Duration::from_millis(50));
        assert!(
            matches!(termination_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "stubborn process exited before escalation was exercised"
        );

        let (peer_tx, peer_rx) = mpsc::channel();
        let peer_service = service.clone();
        std::thread::spawn(move || {
            let result = peer_service
                .input("peer", b"echo PEER_REMAINS_RESPONSIVE\r\n")
                .and_then(|_| peer_service.resize("peer", 30, 100));
            let _ = peer_tx.send(result);
        });
        peer_rx
            .recv_timeout(Duration::from_millis(250))
            .expect("unrelated Session blocked behind termination")
            .unwrap();

        termination_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("termination did not reach bounded SIGKILL escalation")
            .unwrap();
        assert!(matches!(
            service.subscribe("stubborn", 77),
            Err(TerminalError::SessionNotFound)
        ));

        service.terminate("peer").unwrap();
        let _ = std::fs::remove_file(ready_file);
    }
}
