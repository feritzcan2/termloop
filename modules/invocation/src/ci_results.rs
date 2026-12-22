//! The CI results an unattended evaluator is given with its Task context.
//!
//! Check names, URLs, and log text are written by whoever controls the
//! repository or the pull request. Each check is one JSON object on its own
//! line, cleaned and bounded, so no value can end its line, leave the block
//! the context asset puts around it, or pose as TermLoop's instructions.
//! States and counts are TermLoop's own fixed words and numbers.

use serde::Serialize;

/// How many failed GitHub Actions jobs come with a log excerpt.
pub const PLAYBOOK_EVALUATOR_CI_LOG_JOBS_MAX: usize = 3;
/// One job's log excerpt, as JSON text.
pub const PLAYBOOK_EVALUATOR_CI_LOG_MAX_BYTES: usize = 4 * 1024;
/// All log excerpts together, shared evenly between the jobs that have one.
pub const PLAYBOOK_EVALUATOR_CI_LOGS_TOTAL_MAX_BYTES: usize = 8 * 1024;
/// The whole block of checks, log excerpts included. The prompt is one
/// command-line argument, whose length the operating system bounds.
pub const PLAYBOOK_EVALUATOR_CI_BLOCK_MAX_BYTES: usize = 16 * 1024;
const CHECK_NAME_MAX_BYTES: usize = 200;
/// A longer URL is left out: cut short it would lead somewhere else.
const CHECK_URL_MAX_BYTES: usize = 500;

/// What GitHub said about CI for the commit being judged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybookEvaluatorCiResults {
    /// They could not be read; nothing is known about CI.
    Unavailable,
    /// They were read, and no CI has reported on this commit.
    NoneReported,
    Reported {
        checks: Vec<PlaybookEvaluatorCiCheck>,
        /// False when GitHub holds more checks than TermLoop read.
        complete: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookEvaluatorCiCheck {
    pub name: String,
    pub state: PlaybookEvaluatorCiState,
    pub url: Option<String>,
    pub log: PlaybookEvaluatorCiLog,
}

/// In the order the evaluator reads them: what stands in the way first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlaybookEvaluatorCiState {
    Failed,
    TimedOut,
    ActionRequired,
    Cancelled,
    Running,
    Queued,
    Pending,
    Unknown,
    Stale,
    Neutral,
    Skipped,
    Passed,
}

impl PlaybookEvaluatorCiState {
    fn wire(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::TimedOut => "timedOut",
            Self::ActionRequired => "actionRequired",
            Self::Cancelled => "cancelled",
            Self::Running => "running",
            Self::Queued => "queued",
            Self::Pending => "pending",
            Self::Unknown => "unknown",
            Self::Stale => "stale",
            Self::Neutral => "neutral",
            Self::Skipped => "skipped",
            Self::Passed => "passed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybookEvaluatorCiLog {
    /// Not a failed GitHub Actions job: there is no log to give.
    NotApplicable,
    /// Reading it failed.
    Unavailable,
    /// Other failed jobs already used the allowance.
    NotRead,
    Excerpt(String),
}

#[derive(Serialize)]
struct CheckLine<'a> {
    name: String,
    state: &'static str,
    url: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "logState")]
    log_state: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "logEnd")]
    log_end: Option<String>,
}

/// The CI values of the Task context, in the asset's order.
pub(super) fn ci_bindings(results: &PlaybookEvaluatorCiResults) -> [(&'static str, String); 5] {
    let null = || "null".to_owned();
    let (status, counts, listed, all_read, block) = match results {
        PlaybookEvaluatorCiResults::Unavailable => {
            ("notRead", null(), null(), null(), String::new())
        }
        PlaybookEvaluatorCiResults::NoneReported => {
            ("noneReported", null(), null(), null(), String::new())
        }
        PlaybookEvaluatorCiResults::Reported { checks, complete } => {
            let mut checks = checks.iter().collect::<Vec<_>>();
            checks.sort_by_key(|check| check.state);
            let (listed, block) = check_block(&checks);
            (
                "reported",
                state_counts(&checks),
                format!("{listed} of {}", checks.len()),
                complete.to_string(),
                block,
            )
        }
    };
    [
        ("ci_results", format!("`{status}`")),
        ("ci_counts", counts),
        ("ci_listed", listed),
        ("ci_all_read", all_read),
        ("ci_checks", block),
    ]
}

/// `failed 1, passed 12`, over every check read, listed or not. `checks` is
/// sorted by state.
fn state_counts(checks: &[&PlaybookEvaluatorCiCheck]) -> String {
    checks
        .chunk_by(|left, right| left.state == right.state)
        .map(|same| format!("{} {}", same[0].state.wire(), same.len()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// One line per check while they fit, and how many did.
fn check_block(checks: &[&PlaybookEvaluatorCiCheck]) -> (usize, String) {
    let excerpts = checks
        .iter()
        .filter(|check| matches!(check.log, PlaybookEvaluatorCiLog::Excerpt(_)))
        .count()
        .min(PLAYBOOK_EVALUATOR_CI_LOG_JOBS_MAX);
    let log_max_bytes = PLAYBOOK_EVALUATOR_CI_LOG_MAX_BYTES
        .min(PLAYBOOK_EVALUATOR_CI_LOGS_TOTAL_MAX_BYTES / excerpts.max(1));
    let mut excerpts_left = excerpts;
    let mut lines: Vec<String> = Vec::new();
    let mut used = 0;
    for check in checks {
        let (log_state, log_end) = match &check.log {
            PlaybookEvaluatorCiLog::NotApplicable => (None, None),
            PlaybookEvaluatorCiLog::Unavailable => (Some("notAvailable"), None),
            PlaybookEvaluatorCiLog::Excerpt(log) if excerpts_left > 0 => {
                excerpts_left -= 1;
                (Some("excerpt"), Some(clean_tail(log, log_max_bytes)))
            }
            PlaybookEvaluatorCiLog::Excerpt(_) | PlaybookEvaluatorCiLog::NotRead => {
                (Some("notRead"), None)
            }
        };
        let line = serde_json::to_string(&CheckLine {
            name: clean_name(&check.name),
            state: check.state.wire(),
            url: check.url.as_deref().filter(|url| plain_web_url(url)),
            log_state,
            log_end,
        })
        .expect("strings serialize");
        used += line.len() + 1;
        if used > PLAYBOOK_EVALUATOR_CI_BLOCK_MAX_BYTES {
            break;
        }
        lines.push(line);
    }
    (lines.len(), lines.join("\n"))
}

fn unsafe_character(character: char) -> bool {
    termloop_domain::is_unsafe_display_character(character)
}

fn clean_name(name: &str) -> String {
    let name = name
        .chars()
        .map(|character| {
            if unsafe_character(character) {
                ' '
            } else {
                character
            }
        })
        .collect::<String>();
    super::playbook_evaluation::bounded(name.trim(), CHECK_NAME_MAX_BYTES).to_owned()
}

fn plain_web_url(url: &str) -> bool {
    url.len() <= CHECK_URL_MAX_BYTES
        && (url.starts_with("https://") || url.starts_with("http://"))
        && url.bytes().all(|byte| byte.is_ascii_graphic())
}

/// The end of `text` without control and invisible characters other than
/// line breaks, at most `max_bytes` long once written as a JSON string.
pub(super) fn clean_tail(text: &str, max_bytes: usize) -> String {
    let mut used = 0;
    let mut kept = text
        .chars()
        .rev()
        .filter_map(|character| match character {
            '\n' => Some('\n'),
            '\t' => Some(' '),
            character if unsafe_character(character) => None,
            character => Some(character),
        })
        .take_while(|character| {
            used += match character {
                '\n' | '"' | '\\' => 2,
                character => character.len_utf8(),
            };
            used <= max_bytes
        })
        .collect::<Vec<_>>();
    kept.reverse();
    kept.into_iter().collect::<String>().trim().to_owned()
}
