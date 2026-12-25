//! A container program that only answers, for tests.

use std::process::{ChildStdin, ChildStdout};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use termloop_platform::{Cancellation, CommandRequest, PipedProcess};

use super::{ContainerAnswer, ContainerCli, RunContainer};

type Answer = dyn Fn(&[String]) -> Option<ContainerAnswer> + Send + Sync;

/// Answers like a container program and keeps every argument vector.
pub struct FakeCli {
    pub calls: Mutex<Vec<Vec<String>>>,
    /// What each call was given on its standard input.
    pub inputs: Mutex<Vec<String>>,
    pub(crate) timeouts: Mutex<Vec<Duration>>,
    answer: Box<Answer>,
}

impl FakeCli {
    pub fn new(
        answer: impl Fn(&[String]) -> Option<ContainerAnswer> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::default(),
            inputs: Mutex::default(),
            timeouts: Mutex::default(),
            answer: Box::new(answer),
        })
    }

    /// The calls whose first argument is `verb`.
    pub fn calls_of(&self, verb: &str) -> Vec<Vec<String>> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|call| call[0] == verb)
            .cloned()
            .collect()
    }
}

impl ContainerCli for FakeCli {
    /// A relay's container that is ready and never has a connection.
    fn converse(&self, arguments: &[String]) -> Option<(PipedProcess, ChildStdin, ChildStdout)> {
        self.calls.lock().unwrap().push(arguments.to_vec());
        let ready = r"printf '\1\0\0\0\0\0\0\0\0'; exec cat > /dev/null";
        termloop_platform::spawn_piped(&CommandRequest::new("/bin/sh").args(["-c", ready])).ok()
    }

    fn call(
        &self,
        arguments: &[String],
        timeout: Duration,
        _output_max_bytes: usize,
    ) -> Option<ContainerAnswer> {
        self.calls.lock().unwrap().push(arguments.to_vec());
        self.timeouts.lock().unwrap().push(timeout);
        (self.answer)(arguments)
    }

    fn call_with(
        &self,
        arguments: &[String],
        input: Option<&[u8]>,
        _cancelled: &Cancellation,
        timeout: Duration,
        output_max_bytes: usize,
    ) -> Option<ContainerAnswer> {
        if let Some(input) = input {
            let input = String::from_utf8(input.to_vec()).unwrap();
            self.inputs.lock().unwrap().push(input);
        }
        self.call(arguments, timeout, output_max_bytes)
    }
}

pub fn exited(code: i32, stdout: &str) -> Option<ContainerAnswer> {
    Some(ContainerAnswer {
        code: Some(code),
        stdout: stdout.into(),
        ..Default::default()
    })
}

impl RunContainer {
    /// Ends the run as its watchdog would.
    pub fn go_over_disk_budget(&self) {
        self.end_over_disk_budget();
    }
}
