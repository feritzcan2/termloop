//! What follows when a command is killed for want of memory. A job stops only
//! when it does not fit into the engine, so the command gets a second try
//! with all of it to itself.
//!
//! The server makes that try only when it is sure to be the same: the first
//! one changed no file, ended no program that was running before, left none
//! behind, and speaks to nobody outside. A build that was killed in the middle
//! can leave a half written file that the next one takes for a finished one,
//! so there the agent is told, who knows what it runs.

use std::time::{Duration, Instant};

use super::{CommandUser, ContainerAnswer, INSPECT_TIMEOUT, RunCommandRefusal, RunContainer, lock};

/// From here on a run reached its limit: what it wanted beyond is not known.
const AT_LIMIT_PERCENT: u64 = 95;

/// Runs `$2`. Before, it notes in `$1` how many processes there are and how
/// many were killed for memory so far. Their number is the kernel's. Both
/// output streams come in the order they were written, so what the container
/// program itself says stands alone on its standard error.
pub(super) const EXECUTE: &str = r#"termloop_f=$1 termloop_c=$2
set -- /proc/[0-9]*
termloop_n=0
for termloop_e in /sys/fs/cgroup/memory.events /sys/fs/cgroup/memory/memory.oom_control; do
[ -r "$termloop_e" ] && while read -r termloop_k termloop_v; do [ "$termloop_k" = oom_kill ] && termloop_n=$termloop_v; done <"$termloop_e"
done 2>/dev/null
{ echo "$# $termloop_n" >"$termloop_f" && touch "$termloop_f"; } 2>/dev/null
exec sh -lc "$termloop_c" 2>&1"#;
/// The kills before the command that noted `$1`, and those by now.
const KILLS: &str = r#"read -r processes before <"$1" || exit 1
now=
for events in /sys/fs/cgroup/memory.events /sys/fs/cgroup/memory/memory.oom_control; do
[ -r "$events" ] && while read -r name value; do [ "$name" = oom_kill ] && now=$value; done <"$events"
done
echo "$before $now""#;
/// Says `same` when no file changed and as many processes run as when `$1`
/// was noted. Every error counts as a change, also a `find` that cannot tell.
const UNCHANGED: &str = r#"file=$1
set -- /proc/[0-9]*
read -r processes before <"$file" || exit 1
[ "$#" = "$processes" ] || exit 1
folders="/tmp /dev/shm /workspace $HOME"
[ -w /cache ] && folders="$folders /cache"
[ -z "$(find $folders -cnewer "$file" 2>&1 | head -n 1)" ] || exit 1
[ ! -w / ] || [ -z "$(find / -xdev -cnewer "$file" 2>&1 | head -n 1)" ] || exit 1
echo same"#;
const UNCHANGED_TIMEOUT: Duration = Duration::from_secs(60);
/// Words of commands that may do something outside, which a second time would
/// do again.
const SPEAKS_OUTSIDE: &[&str] = &[
    "curl", "deploy", "ftp", "gh", "glab", "nc", "ncat", "publish", "push", "release", "rsync",
    "scp", "sftp", "ssh", "telnet", "upload", "wget",
];

const REPEATED: &str = "[TermLoop: the first try of this command was killed because the container engine ran out of memory. TermLoop ran it once more with the memory to itself. This is the second result.]";
const RUN_IT_AGAIN: &str = "[TermLoop: this command was killed because the container engine ran out of memory. TermLoop did not repeat it, because it may have changed something already. Run exactly the same command again: it waits its turn and then has the memory to itself.]";
const KILLED_BESIDE_DOCKER: &str = "[TermLoop: this command was killed for memory. This job and its own Docker share their memory, and this command now gets more of what is free. Stop containers you no longer need, and run it again. If it is killed once more, use less memory or say that this could not be done here.]";
const DOES_NOT_FIT: &str = "[TermLoop: this command was killed for memory although no other command was running. It needs more than a job can have here, so the same command will fail again. Use less memory, for example fewer parallel workers, or say that this could not be done here.]";

/// Whether this much is as good as the limit.
pub(crate) fn is_near(used_mb: u32, limit_mb: u32) -> bool {
    u64::from(used_mb) * 100 >= u64::from(limit_mb) * AT_LIMIT_PERCENT
}

/// How one try ended.
pub(super) struct Tried {
    pub(super) exit_code: Option<i32>,
    pub(super) output: String,
    pub(super) left_out: u64,
    pub(super) kill: Option<Kill>,
}

/// It was killed for memory.
#[derive(Clone, Copy)]
pub(super) struct Kill {
    /// No other command ran beside it.
    pub(super) was_alone: bool,
    /// It was made to have the memory to itself.
    pub(super) was_kept_alone: bool,
    pub(super) seen_mb: Option<u32>,
}

impl Kill {
    fn may_fit_alone(self, limit_mb: u32) -> bool {
        let reached_limit = self.seen_mb.is_some_and(|seen| is_near(seen, limit_mb));
        let had_all = self.was_kept_alone || (self.was_alone && reached_limit);
        !had_all
    }
}

/// How long a command may take and print, and whether it is refused when
/// there is no memory for it.
#[derive(Clone, Copy)]
pub(super) struct Bounds {
    pub(super) timeout: Duration,
    pub(super) output_max_bytes: usize,
    pub(super) gives_up: bool,
}

/// Where a command notes what was before it. Neither user can write to a file
/// of the other's there.
pub(super) fn note_of(user: CommandUser) -> &'static str {
    match user {
        CommandUser::Own | CommandUser::OwnWithoutProxy => "/tmp/.termloop-own",
        CommandUser::Root => "/tmp/.termloop-root",
    }
}

fn speaks_outside(command: &str) -> bool {
    command
        .split(|character: char| !character.is_ascii_alphanumeric())
        .any(|word| SPEAKS_OUTSIDE.contains(&word))
}

impl RunContainer {
    /// One the server runs for itself. It always runs in the end.
    pub(super) fn execute(
        &self,
        command: &str,
        timeout: Duration,
        output_max_bytes: usize,
    ) -> Result<(Option<i32>, String, u64), RunCommandRefusal> {
        let bounds = Bounds {
            timeout,
            output_max_bytes,
            gives_up: false,
        };
        self.execute_as(CommandUser::Own, command, bounds)
    }

    /// Runs a command once the engine has memory for it, and once more alone
    /// when it was killed for want of that and a repeat is the same. The exit
    /// code, or `None` once the time was up and the command killed. Waiting
    /// takes none of that time; one that may give up is refused when it takes
    /// too long.
    pub(super) fn execute_as(
        &self,
        user: CommandUser,
        command: &str,
        bounds: Bounds,
    ) -> Result<(Option<i32>, String, u64), RunCommandRefusal> {
        let began = (Instant::now(), self.waited());
        let first = self.execute_once(user, command, bounds, false)?;
        let Some(kill) = first.kill else {
            return Ok((first.exit_code, first.output, first.left_out));
        };
        if self.has_docker() {
            return Ok(first.told(KILLED_BESIDE_DOCKER));
        }
        let limit_mb = self.environment.memory_mb;
        if !kill.may_fit_alone(limit_mb) {
            return Ok(first.told(DOES_NOT_FIT));
        }
        let waited = self.waited().saturating_sub(began.1);
        let took = began.0.elapsed().saturating_sub(waited);
        let left = bounds.timeout.saturating_sub(took);
        // The first try says nothing about how long a whole one takes, but one
        // with less time than this is likely to be cut off.
        let has_time = left >= took * 2 && left >= Duration::from_secs(1);
        if !has_time || speaks_outside(command) || !self.is_as_before(user) {
            self.note_to_try_alone();
            return Ok(first.told(RUN_IT_AGAIN));
        }
        let again = Bounds {
            timeout: left,
            // Without the memory to itself it would be killed again.
            gives_up: true,
            ..bounds
        };
        match self.execute_once(user, command, again, true) {
            Ok(second) if second.kill.is_some() => Ok(second.told(DOES_NOT_FIT)),
            Ok(second) => Ok(second.told(REPEATED)),
            // Others did not make room in time.
            Err(RunCommandRefusal::EngineBusy) => {
                self.note_to_try_alone();
                Ok(first.told(RUN_IT_AGAIN))
            }
            Err(refusal) => Err(refusal),
        }
    }

    /// Asks in the container, as root where that sees more.
    fn ask_inside(
        &self,
        script: &str,
        user: CommandUser,
        timeout: Duration,
    ) -> Option<ContainerAnswer> {
        let asks_as: &[&str] = if self.installs_programs {
            &["--user", "0:0"]
        } else {
            &[]
        };
        let ask = ["--", &self.name, "sh", "-c", script, "termloop"];
        self.runtime
            .call(
                &[&["exec"], asks_as, &ask, &[note_of(user)]].concat(),
                timeout,
            )
            .filter(ContainerAnswer::success)
    }

    fn is_as_before(&self, user: CommandUser) -> bool {
        self.ask_inside(UNCHANGED, user, UNCHANGED_TIMEOUT)
            .is_some_and(|answer| answer.stdout.trim_ascii() == b"same")
    }

    /// Whether the command that just failed lost something to that. The engine
    /// says it of the whole run only; the kernel's count says when. Without
    /// the count it is taken for the first one that failed.
    pub(super) fn was_killed_just_now(&self, user: CommandUser) -> bool {
        if self.was_ever_killed() != Some(true) {
            return false;
        }
        let was_known = std::mem::replace(&mut lock(&self.state).knows_of_kill, true);
        self.ask_inside(KILLS, user, INSPECT_TIMEOUT)
            .and_then(|answer| {
                let text = String::from_utf8(answer.stdout).ok()?;
                let mut counts = text.split_whitespace().map(str::parse::<u64>);
                Some(counts.next()?.ok()? < counts.next()?.ok()?)
            })
            .unwrap_or(!was_known)
    }
}

impl Tried {
    fn told(self, line: &str) -> (Option<i32>, String, u64) {
        let output = format!("{line}\n{}", self.output);
        (self.exit_code, output, self.left_out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_a_larger_share_can_help_is_tried_again() {
        let kill = |was_alone, was_kept_alone, seen_mb| {
            Kill {
                was_alone,
                was_kept_alone,
                seen_mb,
            }
            .may_fit_alone(4_096)
        };
        assert!(kill(false, false, Some(4_000)) && kill(false, false, None));
        assert!(kill(true, false, Some(2_000)) && kill(true, false, None));
        assert!(!kill(true, false, Some(4_000)));
        assert!(!kill(true, true, Some(100)));
    }

    #[test]
    fn what_reaches_others_is_never_done_twice() {
        for outside in ["curl -d x https://a", "git push", "npm run deploy"] {
            assert!(speaks_outside(outside), "{outside}");
        }
        for inside in ["npm test", "cargo test --workspace", "tsc --noEmit"] {
            assert!(!speaks_outside(inside), "{inside}");
        }
    }
}
