//! The one comment TermLoop keeps on a pull request about its Task.
//!
//! Step titles and evidence are untrusted: evidence is agent output that the
//! pull request's own content may have steered. The comment must notify and
//! link nobody and must not let that text escape its container, so:
//!
//! - every untrusted string is cleaned first: control characters (except a
//!   newline in evidence), carriage returns, bidirectional overrides, and
//!   zero-width characters are removed, then it is bounded;
//! - `@`, `#`, `GH-<n>`, `://` and `www.` are broken with a zero-width space,
//!   so no mention, issue or pull request reference (also `owner/repo#1`),
//!   or autolink can form even if a renderer ignored the code container;
//! - a title is only ever inside an inline code span, and evidence only
//!   inside a fenced code block, each delimited by a backtick run longer than
//!   any run in its content. Markdown, HTML (including `<!--` comments and
//!   `</details>`), images, and links in them are shown as literal text;
//! - the whole body is bounded; steps that do not fit are counted, not shown.
//!
//! Nothing but the step titles, verdicts, commits, and recorded evidence the
//! caller passes in ever reaches the body.

/// GitHub accepts 65,536 characters; TermLoop stays far below.
pub const PULL_REQUEST_VERDICT_COMMENT_MAX_BYTES: usize = 32 * 1024;
const TITLE_MAX_CHARS: usize = 120;
const EVIDENCE_MAX_CHARS: usize = 1_000;
const ZERO_WIDTH_SPACE: char = '\u{200B}';
const AGENT_NAME_MAX_CHARS: usize = 80;
const FIX_TEXT_MAX_CHARS: usize = 300;
const FIX_COMMANDS_MAX_CHARS: usize = 80;
const FOOTER_RESERVE_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerdictCommentVerdict {
    Passed,
    Blocked,
    Waiting,
    /// The Task stands at this step and it has not been answered yet.
    NotCheckedYet,
}

impl VerdictCommentVerdict {
    fn label(self) -> &'static str {
        match self {
            Self::Passed => "Passed",
            Self::Blocked => "Blocked",
            Self::Waiting => "Waiting",
            Self::NotCheckedYet => "Not checked yet",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerdictCommentEvaluator {
    /// The Team agent the step names, by its untrusted name.
    TeamAgent(String),
    /// A temporary evaluator agent reviewed the step.
    Agent,
    /// A deterministic check read the host.
    Check,
    /// The Task's own agent reported it under a trusted step policy.
    TaskAgent,
    /// A person set the Task's position in TermLoop.
    Person,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerdictCommentStep {
    /// Untrusted display title.
    pub title: String,
    pub verdict: VerdictCommentVerdict,
    pub evaluator: Option<VerdictCommentEvaluator>,
    /// The commit the verdict is about; anything but a full lowercase id is
    /// shown as unknown.
    pub commit_oid: Option<String>,
    /// Untrusted recorded evidence.
    pub evidence: String,
    /// What the step's fixer did last about this pull request's head.
    pub fix: Option<VerdictCommentFix>,
}

/// The result of one fixer run. Every text is untrusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerdictCommentFix {
    pub agent_name: String,
    /// `None` when nothing was pushed.
    pub pushed_commit: Option<String>,
    /// What the agent says it changed, or why nothing was pushed.
    pub text: String,
    /// What the run's commands did, in a few words, when it is known.
    pub commands: Option<String>,
}

/// Renders the comment body for `steps`, in Playbook order.
pub fn render_verdict_comment(steps: &[VerdictCommentStep]) -> String {
    let mut body = String::from(
        "### TermLoop Playbook\n\n\
         Automated Playbook verdicts for this pull request. TermLoop updates this \
         comment in place. It is not a review and approves nothing.\n",
    );
    let budget = PULL_REQUEST_VERDICT_COMMENT_MAX_BYTES - FOOTER_RESERVE_BYTES;
    let mut omitted = 0usize;
    for (index, step) in steps.iter().enumerate() {
        let section = render_step(index + 1, step);
        if omitted > 0 || body.len() + section.len() > budget {
            omitted += 1;
            continue;
        }
        body.push_str(&section);
    }
    if omitted > 0 {
        body.push_str(&format!(
            "\n{omitted} more step{} not shown.\n",
            if omitted == 1 { " is" } else { "s are" }
        ));
    }
    if steps.is_empty() {
        body.push_str("\nNo step has a verdict yet.\n");
    }
    body
}

fn render_step(position: usize, step: &VerdictCommentStep) -> String {
    let title = code_span(&neutralized_text(&step.title, TITLE_MAX_CHARS, false));
    let by = match &step.evaluator {
        Some(VerdictCommentEvaluator::TeamAgent(name)) => format!(
            " by {}",
            code_span(&neutralized_text(name, AGENT_NAME_MAX_CHARS, false))
        ),
        Some(VerdictCommentEvaluator::Agent) => " by an evaluator agent".into(),
        Some(VerdictCommentEvaluator::Check) => " by a deterministic check".into(),
        Some(VerdictCommentEvaluator::TaskAgent) => " as reported by the Task's agent".into(),
        Some(VerdictCommentEvaluator::Person) => " as set by a person in TermLoop".into(),
        None => String::new(),
    };
    // A full commit id is hex only, so its short form is safe as-is; it is
    // still put in code so it never autolinks.
    let commit = match step.commit_oid.as_deref().filter(|oid| full_oid(oid)) {
        Some(oid) => format!("for commit `{}`", &oid[..7]),
        None => "for no known commit".to_owned(),
    };
    let mut section = format!(
        "\n**{position}. {title}**: {}{by}, {commit}\n",
        step.verdict.label()
    );
    let evidence = neutralized_text(&step.evidence, EVIDENCE_MAX_CHARS, true);
    if !evidence.trim().is_empty() {
        section.push('\n');
        section.push_str(&fenced_block(&evidence));
    }
    if let Some(fix) = &step.fix {
        section.push('\n');
        section.push_str(&render_fix(fix));
    }
    section
}

fn render_fix(fix: &VerdictCommentFix) -> String {
    let name = code_span(&neutralized_text(
        &fix.agent_name,
        AGENT_NAME_MAX_CHARS,
        false,
    ));
    let mut result = match fix.pushed_commit.as_deref().filter(|oid| full_oid(oid)) {
        Some(oid) => format!("pushed commit `{}`", &oid[..7]),
        None => "pushed nothing".to_owned(),
    };
    if let Some(commands) = &fix.commands {
        result.push_str(", ");
        result.push_str(&neutralized_text(commands, FIX_COMMANDS_MAX_CHARS, false));
    }
    let text = neutralized_text(&fix.text, FIX_TEXT_MAX_CHARS, false);
    if text.trim().is_empty() {
        return format!("Fix by {name}: {result}\n");
    }
    format!("Fix by {name}: {result}: {}\n", code_span(&text))
}

fn full_oid(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64)
        && oid
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Characters that never reach a comment: bidirectional controls and
/// zero-width characters that could hide or reorder text.
pub(crate) fn invisible(character: char) -> bool {
    matches!(
        character,
        '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{061C}'
            | '\u{FEFF}'
    )
}

/// Untrusted text made inert: cleaned, bounded to `max_chars`, and with
/// every mention, reference, and autolink trigger broken. `multiline` keeps
/// newlines (evidence); otherwise they become spaces (titles).
pub fn neutralized_text(text: &str, max_chars: usize, multiline: bool) -> String {
    let cleaned = text
        .chars()
        .filter(|character| *character != '\r' && !invisible(*character))
        .map(|character| match character {
            '\n' if multiline => '\n',
            '\t' => ' ',
            character if character.is_control() => ' ',
            character => character,
        })
        .collect::<String>();
    let mut bounded = cleaned.chars().take(max_chars).collect::<String>();
    if cleaned.chars().count() > max_chars {
        bounded.push('…');
    }
    let characters = bounded.chars().collect::<Vec<_>>();
    let mut output = String::with_capacity(bounded.len() + 16);
    for (index, &character) in characters.iter().enumerate() {
        output.push(character);
        let next = characters.get(index + 1).copied();
        let breaks = match character {
            // `@user`, `@org/team`, `#12`, `owner/repo#12`.
            '@' | '#' | '＠' | '＃' => true,
            // `https://`, `ftp://`.
            ':' => next == Some('/') && characters.get(index + 2) == Some(&'/'),
            // `www.example.com` autolinks without a scheme.
            'w' | 'W' => {
                next == Some('.')
                    && index >= 2
                    && characters[index - 2..index]
                        .iter()
                        .all(|previous| previous.eq_ignore_ascii_case(&'w'))
            }
            // `GH-12` references an issue.
            'h' | 'H' => {
                next == Some('-')
                    && index >= 1
                    && characters[index - 1].eq_ignore_ascii_case(&'g')
                    && characters.get(index + 2).is_some_and(char::is_ascii_digit)
            }
            _ => false,
        };
        if breaks {
            output.push(ZERO_WIDTH_SPACE);
        }
    }
    output
}

fn longest_backtick_run(text: &str) -> usize {
    let mut longest = 0;
    let mut current = 0;
    for character in text.chars() {
        if character == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    longest
}

/// An inline code span no backtick run inside `text` can close early.
fn code_span(text: &str) -> String {
    let delimiter = "`".repeat(longest_backtick_run(text) + 1);
    let pad = text.starts_with('`') || text.ends_with('`') || text.trim().is_empty();
    let content = if text.is_empty() { " " } else { text };
    if pad {
        format!("{delimiter} {content} {delimiter}")
    } else {
        format!("{delimiter}{content}{delimiter}")
    }
}

/// A fenced code block whose fence is longer than any backtick run in
/// `text`, so no line of it can close the block.
fn fenced_block(text: &str) -> String {
    let fence = "`".repeat(longest_backtick_run(text).max(2) + 1);
    let mut block = format!("{fence}text\n");
    for line in text.trim_end_matches('\n').split('\n') {
        block.push_str(line);
        block.push('\n');
    }
    block.push_str(&fence);
    block.push('\n');
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    const OID: &str = "0123456789abcdef0123456789abcdef01234567";

    fn step(title: &str, evidence: &str) -> VerdictCommentStep {
        VerdictCommentStep {
            title: title.into(),
            verdict: VerdictCommentVerdict::Passed,
            evaluator: Some(VerdictCommentEvaluator::Agent),
            commit_oid: Some(OID.into()),
            evidence: evidence.into(),
            fix: None,
        }
    }

    /// Text outside every code span and fenced block of `body`, the part a
    /// Markdown renderer would interpret.
    fn outside_code(body: &str) -> String {
        let mut outside = String::new();
        let mut fence: Option<String> = None;
        for line in body.lines() {
            if let Some(open) = &fence {
                if line.trim_start().starts_with(open.as_str())
                    && line.trim().chars().all(|character| character == '`')
                    && line.trim().len() >= open.len()
                {
                    fence = None;
                }
                continue;
            }
            let trimmed = line.trim_start();
            if trimmed.starts_with("```") {
                let run = trimmed.chars().take_while(|c| *c == '`').count();
                fence = Some("`".repeat(run));
                continue;
            }
            // Drop inline code spans.
            let characters = line.chars().collect::<Vec<_>>();
            let mut index = 0;
            while index < characters.len() {
                if characters[index] == '`' {
                    let run = characters[index..]
                        .iter()
                        .take_while(|c| **c == '`')
                        .count();
                    let delimiter = "`".repeat(run);
                    let rest = characters[index + run..].iter().collect::<String>();
                    if let Some(end) = find_exact_run(&rest, &delimiter) {
                        index += run + rest[..end].chars().count() + run;
                        continue;
                    }
                }
                outside.push(characters[index]);
                index += 1;
            }
            outside.push('\n');
        }
        assert!(fence.is_none(), "every fenced block is closed");
        outside
    }

    fn find_exact_run(text: &str, delimiter: &str) -> Option<usize> {
        let bytes = text.as_bytes();
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] == b'`' {
                let run = bytes[index..].iter().take_while(|b| **b == b'`').count();
                if run == delimiter.len() {
                    return Some(index);
                }
                index += run;
            } else {
                index += 1;
            }
        }
        None
    }

    #[test]
    fn names_and_fixer_results_are_bounded_and_stay_inside_code() {
        let hostile = "`` @team <b>#1</b>\n**x** https://evil.example ".repeat(40);
        let mut judged = step("Review", "");
        judged.evaluator = Some(VerdictCommentEvaluator::TeamAgent(hostile.clone()));
        for pushed_commit in [Some(OID.to_owned()), None] {
            judged.fix = Some(VerdictCommentFix {
                agent_name: hostile.clone(),
                pushed_commit,
                text: hostile.clone(),
                commands: None,
            });
            let body = render_verdict_comment(std::slice::from_ref(&judged));
            let outside = outside_code(&body);
            for escaped in ["team", "<b>", "**x**", "evil"] {
                assert!(!outside.contains(escaped), "{outside}");
            }
            assert!(!body.contains("@team") && !body.contains("https://"));
            assert!(body.len() < 2_000);
        }
        judged.evaluator = Some(VerdictCommentEvaluator::TeamAgent("Reviewer".into()));
        judged.fix = Some(VerdictCommentFix {
            agent_name: "Mender".into(),
            pushed_commit: Some(OID.into()),
            text: "Check the bound".into(),
            commands: Some("ran 3 commands, last exit 0".into()),
        });
        let body = render_verdict_comment(&[judged]);
        assert!(body.contains("Passed by `Reviewer`, for commit `0123456`"));
        assert!(body.contains("Fix by `Mender`: pushed commit `0123456`, ran 3 commands, last exit 0: `Check the bound`\n"));
    }

    #[test]
    fn renders_steps_in_order_with_verdict_evaluator_and_short_commit() {
        let body = render_verdict_comment(&[
            step("Code review", "The change is small and tested."),
            VerdictCommentStep {
                title: "Tests".into(),
                verdict: VerdictCommentVerdict::Waiting,
                evaluator: Some(VerdictCommentEvaluator::Check),
                commit_oid: None,
                evidence: String::new(),
                fix: None,
            },
        ]);
        assert!(body.starts_with("### TermLoop Playbook\n"));
        assert!(body.contains(
            "**1. `Code review`**: Passed by an evaluator agent, for commit `0123456`\n"
        ));
        assert!(body.contains("\n```text\nThe change is small and tested.\n```\n"));
        assert!(
            body.contains(
                "**2. `Tests`**: Waiting by a deterministic check, for no known commit\n"
            )
        );
        assert!(body.contains("approves nothing"));
        let others = render_verdict_comment(&[
            VerdictCommentStep {
                evaluator: Some(VerdictCommentEvaluator::TaskAgent),
                ..step("Report", "")
            },
            VerdictCommentStep {
                evaluator: Some(VerdictCommentEvaluator::Person),
                verdict: VerdictCommentVerdict::Blocked,
                ..step("Sign-off", "")
            },
        ]);
        assert!(others.contains("Passed as reported by the Task's agent, for commit"));
        assert!(others.contains("Blocked as set by a person in TermLoop, for commit"));
    }

    #[test]
    fn mentions_and_references_are_broken_everywhere() {
        let hostile = "@octocat @acme/admins ＠wide #12 acme/widgets#7 GH-99 gh-3 \
                       https://github.com/acme/widgets/issues/1 www.example.com";
        let body = render_verdict_comment(&[step(hostile, hostile)]);
        let zw = ZERO_WIDTH_SPACE;
        for broken in [
            format!("@{zw}octocat"),
            format!("@{zw}acme/admins"),
            format!("#{zw}12"),
            format!("acme/widgets#{zw}7"),
            format!("GH{zw}-99"),
            format!("gh{zw}-3"),
            format!("https:{zw}//github.com"),
            format!("www{zw}.example.com"),
        ] {
            assert_eq!(body.matches(broken.as_str()).count(), 2, "{broken}");
        }
        for intact in ["@octocat", "#12", "#7", "GH-99", "://", "www."] {
            assert!(!body.contains(intact), "{intact} survived");
        }
        // Only TermLoop's own fixed heading uses `#` unbroken.
        let unbroken_hashes = body
            .char_indices()
            .filter(|(index, character)| *character == '#' && !body[index + 1..].starts_with(zw))
            .count();
        assert_eq!(unbroken_hashes, 3, "the `###` heading only");
    }

    #[test]
    fn evidence_cannot_close_its_fence_or_open_html_links_or_images() {
        let evidence = "```\n</details>\n<!-- hidden\n````\n![x](https://evil.test/p.png)\n\
                        [click](javascript:alert(1)) <img src=x onerror=alert(1)>\n**bold**";
        let title = "`a` ``b`` <script>alert(1)</script> [t](http://x)";
        let body = render_verdict_comment(&[step(title, evidence)]);
        // The evidence fence is longer than any run inside it.
        assert!(body.contains("\n`````text\n```\n</details>\n"));
        assert!(body.contains("\n`````\n"));
        let outside = outside_code(&body);
        for leaked in [
            "<",
            ">",
            "![",
            "](",
            "**bold",
            "<!--",
            "script",
            "javascript",
            "evil",
        ] {
            assert!(
                !outside.contains(leaked),
                "{leaked:?} outside code:\n{outside}"
            );
        }
        // The title stays in one code span delimited past its longest run.
        assert!(body.contains("```"));
        assert!(outside.contains("**1. **"));
    }

    #[test]
    fn hidden_and_control_characters_are_removed() {
        let text = neutralized_text("a\u{202e}b\u{200b}c\u{0007}d\re\tf\ng", 100, false);
        assert_eq!(text, "abc de f g");
        let text = neutralized_text("line one\r\nline two", 100, true);
        assert_eq!(text, "line one\nline two");
    }

    #[test]
    fn every_field_and_the_whole_body_are_bounded() {
        let title = neutralized_text(&"t".repeat(500), TITLE_MAX_CHARS, false);
        assert_eq!(
            title.chars().count(),
            TITLE_MAX_CHARS + 1,
            "bounded plus an ellipsis"
        );
        let long = step(&"t".repeat(5_000), &"e\n".repeat(50_000));
        let rendered = render_step(1, &long);
        assert!(rendered.len() < 4_000, "{}", rendered.len());
        let steps = vec![step(&"x".repeat(120), &"@#".repeat(2_000)); 200];
        let body = render_verdict_comment(&steps);
        assert!(body.len() <= PULL_REQUEST_VERDICT_COMMENT_MAX_BYTES);
        assert!(body.contains("more steps are not shown."));
        outside_code(&body);
    }

    #[test]
    fn a_bad_commit_is_shown_as_unknown_and_no_steps_says_so() {
        let mut bad = step("Review", "ok");
        bad.commit_oid = Some("HEAD`; rm".into());
        let body = render_verdict_comment(&[bad]);
        assert!(body.contains("for no known commit"));
        assert!(!body.contains("HEAD"));
        assert!(render_verdict_comment(&[]).contains("No step has a verdict yet."));
    }
}
