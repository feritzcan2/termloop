//! The daemon's own diagnostics. A packaged desktop discards daemon stderr, so
//! warnings and panics also go to one private, size-bounded file.

use std::io::Write;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use termloop_platform::{BoundedPrivateLog, PlatformError};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

const FILE_NAME: &str = "daemon.log";
const MAXIMUM_BYTES: u64 = 2 * 1024 * 1024;
/// The platform log refuses longer lines; leave room for the ellipsis.
const MAXIMUM_LINE_BYTES: usize = 4 * 1024 - 8;

/// Writes nothing until `attach` names the file.
#[derive(Clone, Default)]
pub(super) struct DaemonLog(Arc<OnceLock<BoundedPrivateLog>>);

impl DaemonLog {
    pub(super) fn install_subscriber(&self, filter: EnvFilter) {
        tracing_subscriber::registry()
            .with(filter)
            .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
            .with(
                tracing_subscriber::fmt::layer()
                    .with_ansi(false)
                    .with_writer(self.clone()),
            )
            .init();
    }

    pub(super) fn attach(&self, runtime_directory: &Path) -> Result<(), PlatformError> {
        let log = BoundedPrivateLog::open(&runtime_directory.join(FILE_NAME), MAXIMUM_BYTES)?;
        let _ = self.0.set(log);
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for DaemonLog {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

impl Write for DaemonLog {
    /// The formatter hands over one complete event per call.
    fn write(&mut self, event: &[u8]) -> std::io::Result<usize> {
        if let Some(log) = self.0.get() {
            // A full disk must not turn a diagnostic into a second failure.
            let _ = log.append_line(&single_line(event));
        }
        Ok(event.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn single_line(event: &[u8]) -> String {
    let mut line = String::from_utf8_lossy(event)
        .trim_end()
        .replace(['\n', '\r'], " ");
    if line.len() > MAXIMUM_LINE_BYTES {
        let end = (0..=MAXIMUM_LINE_BYTES)
            .rev()
            .find(|end| line.is_char_boundary(*end))
            .unwrap_or_default();
        line.truncate(end);
        line.push('…');
    }
    line
}

/// Records where a panic happened before the default hook prints it.
pub(super) fn record_panics() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        let payload = panic.payload();
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("non-text panic");
        tracing::error!(
            location = %panic
                .location()
                .map_or_else(|| "unknown".to_owned(), ToString::to_string),
            thread = std::thread::current().name().unwrap_or("unnamed"),
            "daemon panicked: {message}"
        );
        previous(panic);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_reach_the_file_only_after_it_is_attached() {
        let directory = std::env::temp_dir().join(format!(
            "termloop-daemon-log-{}-{}",
            std::process::id(),
            termloop_platform::current_epoch_ms()
        ));
        let mut log = DaemonLog::default();
        log.write_all(b"before\n").unwrap();
        log.attach(&directory).unwrap();
        log.write_all(b"first\nsecond\n").unwrap();
        log.write_all("ü".repeat(MAXIMUM_LINE_BYTES).as_bytes())
            .unwrap();
        let written = std::fs::read_to_string(directory.join(FILE_NAME)).unwrap();
        let _ = std::fs::remove_dir_all(&directory);
        let lines = written.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "first second");
        assert!(lines[1].ends_with("ü…"));
    }
}
