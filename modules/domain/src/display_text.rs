//! Display text that people name things with: Project, Task Source, Task,
//! Session, device, Playbook, and similar names and titles.
//!
//! A name is one line a person reads, so it must not carry characters that
//! act on the terminal or the text around it instead of being read: C0 and C1
//! controls, the line and paragraph
//! separators, bidirectional embeddings, overrides, isolates and marks, and
//! invisible formatting characters. Everything else is kept, including
//! non-ASCII letters, combining marks, emoji, and the zero-width joiner and
//! non-joiner that emoji sequences and several scripts need. Tabs, line
//! breaks, and separators are refused as characters, but a name written by a
//! command may normalise them to a space first ([`normalize_display_name`]).

/// Whether `character` is refused in a name.
pub fn is_unsafe_display_character(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            // Line and paragraph separators.
            '\u{2028}' | '\u{2029}'
            // Bidirectional marks, embeddings, overrides, and isolates.
            | '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            // Invisible formatting: zero-width space, word joiner, invisible
            // operators, deprecated format characters, byte-order mark,
            // Mongolian vowel separator, interlinear annotation.
            | '\u{200b}'
            | '\u{2060}'..='\u{2064}'
            | '\u{206a}'..='\u{206f}'
            | '\u{feff}'
            | '\u{180e}'
            | '\u{fff9}'..='\u{fffb}'
        )
}

/// The first refused character in `value`, if any.
pub fn first_unsafe_display_character(value: &str) -> Option<char> {
    value
        .chars()
        .find(|character| is_unsafe_display_character(*character))
}

/// Whether `character` is a tab, line break, or line or paragraph separator:
/// whitespace a pasted or generated name can honestly carry, which becomes a
/// space instead of being refused.
fn is_name_breaking_whitespace(character: char) -> bool {
    matches!(character, '\t' | '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Each run of tabs, line breaks, and separators becomes a single space;
/// every other character is kept for the caller to judge.
fn normalized_name_whitespace(value: &str) -> impl Iterator<Item = char> + '_ {
    let mut previous_was_break = false;
    value.chars().filter_map(move |character| {
        let is_break = is_name_breaking_whitespace(character);
        let keep = !(is_break && previous_was_break);
        previous_was_break = is_break;
        keep.then_some(if is_break { ' ' } else { character })
    })
}

/// A name written by a command: each run of tabs, line breaks, and line or
/// paragraph separators becomes a single space, and any other refused
/// character is returned as the error. Trimming and length stay the caller's
/// rules, applied to the result.
pub fn normalize_display_name(value: &str) -> Result<String, char> {
    normalized_name_whitespace(value)
        .map(|character| {
            if is_unsafe_display_character(character) {
                Err(character)
            } else {
                Ok(character)
            }
        })
        .collect()
}

/// Display text from outside TermLoop (a pull request title, a Jira summary)
/// made safe to store as a name: the same whitespace normalisation as
/// [`normalize_display_name`], every other refused character dropped, and the
/// result trimmed.
pub fn clean_display_text(value: &str) -> String {
    let cleaned = normalized_name_whitespace(value)
        .filter(|character| !is_unsafe_display_character(*character))
        .collect::<String>();
    cleaned.trim().to_owned()
}

/// The leading part of `text` within `max_bytes`, ending on a character
/// boundary and marked when something was left out.
pub fn bounded_excerpt(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes.saturating_sub('…'.len_utf8());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", text[..end].trim_end())
}

/// `text` without line breaks, control, or invisible characters.
pub fn one_line(text: &str, max_bytes: usize) -> String {
    let mut line = String::new();
    for word in text
        .split(|character: char| character.is_whitespace() || character.is_control())
        .filter(|word| !word.is_empty())
    {
        let word = word
            .chars()
            .filter(|character| {
                !matches!(character,
                    '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                    | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e0fff}')
            })
            .collect::<String>();
        for character in std::iter::once(' ')
            .filter(|_| !line.is_empty() && !word.is_empty())
            .chain(word.chars())
            .collect::<Vec<_>>()
        {
            if line.len() + character.len_utf8() > max_bytes {
                return line.trim_end().to_owned();
            }
            line.push(character);
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receipt_excerpt_stays_bounded_on_a_char_boundary() {
        assert_eq!(bounded_excerpt("short", 10), "short");
        let long = "ğ".repeat(40);
        let excerpt = bounded_excerpt(&long, 21);
        assert!(excerpt.len() <= 21);
        assert!(excerpt.ends_with('…'));
        assert!(excerpt.starts_with("ğğ"));
    }

    #[test]
    fn legitimate_non_ascii_names_are_kept() {
        for name in [
            "Çalışma alanı İğdır ğüşöç",
            "项目 プロジェクト 프로젝트",
            "Release 🚀 team 👨\u{200d}👩\u{200d}👧 ok 👍🏽",
            "e\u{301}te\u{301} Zoë",
            "نیم\u{200c}فاصله",
            "עברית ومرحبا",
            "flag 🏳\u{fe0f}\u{200d}🌈",
        ] {
            assert_eq!(first_unsafe_display_character(name), None, "{name}");
            assert_eq!(clean_display_text(name), name);
        }
    }

    #[test]
    fn controls_bidi_and_invisible_formatting_are_refused() {
        for (name, character) in [
            ("a\u{1b}[31mred", '\u{1b}'),
            ("tab\there", '\t'),
            ("line\nbreak", '\n'),
            ("del\u{7f}", '\u{7f}'),
            ("c1\u{9b}31m", '\u{9b}'),
            ("evil\u{202e}gpj.exe", '\u{202e}'),
            ("iso\u{2066}late", '\u{2066}'),
            ("mark\u{200f}", '\u{200f}'),
            ("zero\u{200b}width", '\u{200b}'),
            ("bom\u{feff}", '\u{feff}'),
            ("sep\u{2028}", '\u{2028}'),
            ("arabic\u{061c}mark", '\u{061c}'),
        ] {
            assert_eq!(
                first_unsafe_display_character(name),
                Some(character),
                "{name:?}"
            );
        }
    }

    #[test]
    fn imported_text_is_cleaned_not_refused() {
        assert_eq!(
            clean_display_text("  Fix\u{1b}[2J the\u{202e} build\n\tnow\u{200b}  "),
            "Fix[2J the build now"
        );
        assert_eq!(clean_display_text("\u{202e}\u{200b}"), "");
        assert_eq!(clean_display_text("Türkçe 🚀"), "Türkçe 🚀");
    }

    #[test]
    fn command_names_normalise_pasted_whitespace_and_refuse_the_rest() {
        assert_eq!(
            normalize_display_name("Fix login\r\n\tnow\u{2028}ok\n").as_deref(),
            Ok("Fix login now ok ")
        );
        assert_eq!(normalize_display_name("a  b").as_deref(), Ok("a  b"));
        assert_eq!(
            normalize_display_name("Çağrı 项目 👩\u{200d}💻").as_deref(),
            Ok("Çağrı 项目 👩\u{200d}💻")
        );
        for (name, character) in [
            ("a\u{1b}[31m", '\u{1b}'),
            ("a\nb\u{202e}", '\u{202e}'),
            ("a\u{200b}", '\u{200b}'),
            ("a\u{85}", '\u{85}'),
            ("a\u{b}b", '\u{b}'),
        ] {
            assert_eq!(normalize_display_name(name), Err(character), "{name:?}");
        }
    }
}
