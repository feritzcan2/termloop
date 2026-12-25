//! What a command printed, as bounded text an agent may read. The output is
//! written by the pull request's own code, so terminal sequences, control
//! characters, and invisible characters never pass through.

use termloop_domain::may_not_be_public;
use termloop_platform::CommandOutputTail;

/// The start and the end of `head` + `tail` as text of at most `max_bytes`,
/// and how many bytes of the original between them were left out. A quarter
/// is kept from the start, the rest from the end, where a build says why it
/// failed.
pub(super) fn bounded_output(
    head: &[u8],
    tail: &CommandOutputTail,
    max_bytes: usize,
) -> (String, u64) {
    let (head_max, tail_max) = split(max_bytes);
    if tail.dropped == 0 && head.len() + tail.bytes.len() <= max_bytes {
        let mut whole = head.to_vec();
        whole.extend_from_slice(&tail.bytes);
        return (clean(&whole), 0);
    }
    let mut end = Vec::new();
    let mut dropped = tail.dropped;
    if tail.dropped == 0 {
        end.extend_from_slice(head.get(head_max..).unwrap_or_default());
    } else {
        dropped += head.len().saturating_sub(head_max) as u64;
    }
    end.extend_from_slice(&tail.bytes);
    let excess = end.len().saturating_sub(tail_max);
    dropped += excess as u64;
    (
        format!(
            "{}\n[... {dropped} bytes left out ...]\n{}",
            clean(&head[..head.len().min(head_max)]),
            clean(&end[excess..])
        ),
        dropped,
    )
}

/// How much of `max_bytes` is for the start and for the end of the output.
pub(super) fn split(max_bytes: usize) -> (usize, usize) {
    (max_bytes / 4, max_bytes - max_bytes / 4)
}

const LINE_MAX_BYTES: usize = 500;
const LEFT_OUT: &str = "[...]";

/// What a person reads of a failed command's output, in at most `max_bytes`:
/// its first line, the first errors, each once, and the end. Lines that say
/// the same but for a number count as one.
pub(super) fn condensed(output: &str, max_bytes: usize) -> String {
    let mut seen = std::collections::HashSet::new();
    let lines = output
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .filter(|(_, line)| {
            let mut same = String::with_capacity(line.len());
            for character in line.trim().chars() {
                match character.is_ascii_digit() {
                    true if same.ends_with('0') => {}
                    true => same.push('0'),
                    false => same.push(character),
                }
            }
            seen.insert(same)
        })
        .map(|(at, line)| (at, bounded_line(line)))
        .collect::<Vec<_>>();
    // A gap can be before every line that is kept.
    let cost = |line: &str| line.len() + LEFT_OUT.len() + 2;
    let mut kept = std::collections::BTreeSet::new();
    let mut left = max_bytes.saturating_sub(LEFT_OUT.len() + 1);
    let mut take = |index: usize, left: &mut usize| {
        let cost = cost(lines[index].1);
        let fits = kept.contains(&index) || cost <= *left;
        if fits && kept.insert(index) {
            *left -= cost;
        }
        fits
    };
    let mut for_errors = left / 2;
    left -= for_errors;
    for (index, (_, line)) in lines.iter().enumerate() {
        if (index == 0 || is_error(line)) && !take(index, &mut for_errors) {
            break;
        }
    }
    left += for_errors;
    for index in (0..lines.len()).rev() {
        if !take(index, &mut left) {
            break;
        }
    }
    let mut text = String::new();
    let mut next = 0;
    for index in kept {
        let (at, line) = lines[index];
        // Blank lines alone are no gap worth a mark.
        if output
            .lines()
            .skip(next)
            .take(at - next)
            .any(|line| !line.trim().is_empty())
        {
            text.push_str(LEFT_OUT);
            text.push('\n');
        }
        text.push_str(line);
        text.push('\n');
        next = at + 1;
    }
    text.truncate(text.trim_end().len());
    text
}

fn bounded_line(line: &str) -> &str {
    let mut end = line.len().min(LINE_MAX_BYTES);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    &line[..end]
}

fn is_error(line: &str) -> bool {
    const SAID: [&str; 14] = [
        "error",
        "err!",
        "fail",
        "fatal",
        "exception",
        "panicked",
        "denied",
        "unauthorized",
        "forbidden",
        "not found",
        "no such file",
        "cannot ",
        "could not",
        "unable to",
    ];
    let line = line.to_ascii_lowercase();
    SAID.iter().any(|said| line.contains(said))
}

const WITHHELD_LINE: &str = "[a line that may hold a secret was left out]";

/// `text` without the lines that look like they hold a secret. It says where
/// one was, so that nobody looks for a reason that is not there. `None` when
/// a secret may go over several lines, like a private key.
pub(crate) fn without_secrets(text: &str) -> Option<String> {
    let mut lines = text
        .lines()
        .map(|line| {
            if may_not_be_public(line) {
                WITHHELD_LINE
            } else {
                line
            }
        })
        .collect::<Vec<_>>();
    lines.dedup_by(|later, earlier| *later == WITHHELD_LINE && later == earlier);
    let kept = lines.join("\n");
    (!may_not_be_public(&kept) && !text.contains("-----BEGIN ")).then_some(kept)
}

pub(crate) fn clean_text(text: &str) -> String {
    clean(text.as_bytes())
}

/// `bytes` as text without terminal sequences; every other control, bidi, or
/// invisible character, and every byte that is no UTF-8, becomes `?`. The
/// text is never longer than `bytes`.
fn clean(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut cleaned = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\n' | '\t' => cleaned.push(character),
            '\r' => {
                if characters.peek() != Some(&'\n') {
                    cleaned.push('\n');
                }
            }
            '\u{1b}' => match characters.next_if(|next| matches!(next, '[' | ']')) {
                Some('[') => {
                    while characters
                        .next_if(|next| matches!(next, ' '..='?'))
                        .is_some()
                    {}
                    characters.next_if(|next| matches!(next, '@'..='~'));
                }
                Some(_) => {
                    while characters
                        .next_if(|next| !matches!(next, '\u{7}' | '\u{1b}' | '\n'))
                        .is_some()
                    {}
                    characters.next_if_eq(&'\u{7}');
                }
                None => cleaned.push('?'),
            },
            '\u{fffd}' => cleaned.push('?'),
            character if termloop_domain::is_unsafe_display_character(character) => {
                cleaned.push('?');
            }
            character => cleaned.push(character),
        }
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_that_fits_is_whole() {
        assert_eq!(
            bounded_output(b"one\ntwo\n", &CommandOutputTail::default(), 64),
            ("one\ntwo\n".into(), 0)
        );
        let tail = CommandOutputTail {
            bytes: b" and more".to_vec(),
            dropped: 0,
        };
        assert_eq!(
            bounded_output(b"start", &tail, 64),
            ("start and more".into(), 0)
        );
    }

    #[test]
    fn long_output_keeps_both_ends_and_says_how_much_is_missing() {
        let tail = CommandOutputTail {
            bytes: b"ERROR: it failed".to_vec(),
            dropped: 1_000,
        };
        let (text, dropped) = bounded_output(b"0123456789", &tail, 16);
        assert_eq!(dropped, 1_000 + 6 + 4);
        assert_eq!(text, "0123\n[... 1010 bytes left out ...]\nR: it failed");
        // Nothing dropped while reading, but more than the cap.
        let (text, dropped) =
            bounded_output(b"abcdefghijklmnopqrst", &CommandOutputTail::default(), 8);
        assert_eq!(dropped, 12);
        assert_eq!(text, "ab\n[... 12 bytes left out ...]\nopqrst");
    }

    #[test]
    fn a_failure_is_told_by_its_first_errors_and_not_by_repetition() {
        let mut output = String::from("dotnet restore\nDetermining projects\n");
        output.push_str("src/A.csproj : error NU1301: https://nuget.acme.example/v3 said 401\n");
        for index in 0..400 {
            output.push_str(&format!("  Retrying package {index} after 1.{index} s\n"));
        }
        output.push_str("src/B.csproj : error NU1301: https://nuget.acme.example/v3 said 401\n");
        output.push_str("Restore stopped.\n");
        assert_eq!(
            condensed(&output, 4_096),
            "dotnet restore\nDetermining projects\n\
             src/A.csproj : error NU1301: https://nuget.acme.example/v3 said 401\n  \
             Retrying package 0 after 1.0 s\n[...]\n\
             src/B.csproj : error NU1301: https://nuget.acme.example/v3 said 401\nRestore stopped."
        );

        // Too much that differs: the first errors and the end.
        let word = |index: usize| "abcdefghij".chars().cycle().skip(index).take(index + 5);
        let mut output = String::from("make\nfirst error: no ruby\n");
        for index in 0..200 {
            output.extend(word(index));
            output.push('\n');
        }
        output.push_str("make: *** [all] stopped");
        let text = condensed(&output, 1_000);
        assert!(text.starts_with("make\nfirst error: no ruby\n[...]\n"));
        assert!(text.ends_with("\nmake: *** [all] stopped"));
        assert!(text.len() <= 1_000);

        assert_eq!(condensed("", 100), "");
        assert_eq!(condensed("one\n\ntwo", 100), "one\ntwo");
        assert!(condensed(&"é".repeat(9_000), 700).len() <= LINE_MAX_BYTES);
    }

    #[test]
    fn control_characters_and_terminal_sequences_never_pass() {
        for (raw, expected) in [
            (&b"\x1b[31mred\x1b[0m\r\nnext"[..], "red\nnext"),
            (b"50%\r100%", "50%\n100%"),
            (b"\x1b]0;title\x07text", "text"),
            (b"\x1b]52;c;AAAA\x1b\\text", "?\\text"),
            (b"\x00\x07\x08tab\tkept", "???tab\tkept"),
            (b"\xff\xfebytes", "??bytes"),
            ("a\u{202e}b\u{200b}c".as_bytes(), "a?b?c"),
        ] {
            let (text, _) = bounded_output(raw, &CommandOutputTail::default(), 1_024);
            assert_eq!(text, expected);
            assert!(text.len() <= raw.len());
        }
    }
}
