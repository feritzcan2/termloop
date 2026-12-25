//! A program that runs until its owner drops it, talking over its standard
//! input and output. The caller brings the framing.

use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use crate::{CommandRequest, PlatformError, ProcessTreeSignal, signal_process_tree};

pub struct PipedProcess {
    child: Child,
    #[cfg(windows)]
    _tree_guard: crate::ProcessTreeGuard,
}

impl PipedProcess {
    pub fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for PipedProcess {
    fn drop(&mut self) {
        let _ = signal_process_tree(self.child.id(), ProcessTreeSignal::Kill);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts `request` with both ends of its conversation. Its own error output
/// goes nowhere; its time and output limits do not apply.
pub fn spawn_piped(
    request: &CommandRequest,
) -> Result<(PipedProcess, ChildStdin, ChildStdout), PlatformError> {
    let mut command = request.command();
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn()?;
    let pipes = child.stdin.take().zip(child.stdout.take());
    #[cfg(windows)]
    let process = match crate::process_tree::contain_spawned_child(&child) {
        Ok(guard) => PipedProcess {
            child,
            _tree_guard: guard,
        },
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    #[cfg(not(windows))]
    let process = PipedProcess { child };
    let (stdin, stdout) =
        pipes.ok_or_else(|| std::io::Error::other("the program's pipes were unavailable"))?;
    Ok((process, stdin, stdout))
}

#[cfg(all(test, unix))]
mod tests {
    use std::io::{Read, Write};

    use super::*;

    #[test]
    fn it_answers_on_its_pipes_and_ends_with_its_owner() {
        let (mut process, mut to, mut from) = spawn_piped(&CommandRequest::new("cat")).unwrap();
        to.write_all(b"hello").unwrap();
        let mut answer = [0; 5];
        from.read_exact(&mut answer).unwrap();
        assert_eq!(&answer, b"hello");
        assert!(process.is_running());
        drop(process);
        assert_eq!(from.read(&mut answer).unwrap(), 0);
    }
}
