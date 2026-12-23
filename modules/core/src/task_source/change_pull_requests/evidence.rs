//! What proves that two pull requests are one change. Pure, except for the
//! patch ids, which a caller reads through [`Reads`].

use std::collections::HashSet;

use termloop_providers::{
    ChangeCommit, ChangeDiffOf, ChangePullRequestFacts, MAX_CHANGE_DIFF_FILES,
    MAX_CHANGE_DIFF_LINES,
};

use super::reads::{NotRead, Reads};

/// Most commits compared one by one.
const MAX_COMPARED_COMMITS: usize = 10;
/// Standards and formats people write like a ticket.
const NOT_TICKETS: [&str; 8] = ["UTF", "SHA", "ISO", "RFC", "CVE", "MD", "HTTP", "TLS"];

/// What the trailers of `second` say about `first`. Anybody can write one,
/// and a pick may have been changed: they say whose change it is, never that
/// it is the same code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Trailers {
    None,
    /// They name some of its commits.
    Part,
    /// They name all of them, or the commit it was merged as.
    Whole,
}

fn own_commits(facts: &ChangePullRequestFacts) -> Vec<&ChangeCommit> {
    facts
        .commits
        .iter()
        .filter(|commit| commit.parent_count <= 1)
        .collect()
}

/// The commits a rebase merge left on the base branch, in the order of the
/// pull request's own. It gives them new ids but keeps their message and
/// author date. `None` for a merge commit and for a squash of several.
fn rebased<'a>(
    facts: &'a ChangePullRequestFacts,
    own: &[&ChangeCommit],
) -> Option<Vec<&'a ChangeCommit>> {
    if !facts.all_commits_read || own.is_empty() || facts.merged.len() < own.len() {
        return None;
    }
    let landed = facts.merged[..own.len()].iter().rev().collect::<Vec<_>>();
    landed
        .iter()
        .zip(own)
        .all(|(landed, own)| {
            landed.parent_count <= 1
                && landed.headline == own.headline
                && landed.authored_at == own.authored_at
        })
        .then_some(landed)
}

/// How many commits its merge left on the base branch: more than one only for
/// a rebase merge. `None` when it has more than were read.
pub(super) fn landed_commits(facts: &ChangePullRequestFacts) -> Option<usize> {
    let own = own_commits(facts);
    if !facts.all_commits_read || facts.merged.len() < own.len() {
        return None;
    }
    Some(rebased(facts, &own).map_or(1, |landed| landed.len()))
}

/// Whether every commit of `first` is, with the same id, one of `second`.
pub(super) fn same_commits(
    first: &ChangePullRequestFacts,
    second: &ChangePullRequestFacts,
) -> bool {
    let own = own_commits(first);
    first.all_commits_read
        && !own.is_empty()
        && own
            .iter()
            .all(|commit| second.commits.iter().any(|other| other.oid == commit.oid))
}

pub(super) fn trailers(
    first: &ChangePullRequestFacts,
    second: &ChangePullRequestFacts,
) -> Trailers {
    let named = named_commits(second);
    if named.is_empty() {
        return Trailers::None;
    }
    let own = own_commits(first);
    let rebased = rebased(first, &own);
    let covered = own
        .iter()
        .enumerate()
        .filter(|(index, commit)| {
            named.contains(commit.oid.as_str())
                || rebased
                    .as_ref()
                    .is_some_and(|landed| named.contains(landed[*index].oid.as_str()))
        })
        .count();
    let merge_named = first
        .merged
        .first()
        .is_some_and(|merge| named.contains(merge.oid.as_str()));
    if covered == 0 && !merge_named {
        return Trailers::None;
    }
    // The last commit of a rebase merge is only that commit; a merge commit
    // or a squash commit is the whole change.
    let merge_is_whole = merge_named && rebased.as_ref().is_none_or(|landed| landed.len() == 1);
    let all_covered = first.all_commits_read && covered == own.len();
    // What it took and then took back again is not there.
    let takes_back = second.commits.iter().any(|commit| commit.reverts);
    if (all_covered || merge_is_whole) && second.all_commits_read && !takes_back {
        Trailers::Whole
    } else {
        Trailers::Part
    }
}

/// Every commit the cherry-pick trailers of `facts` name.
pub(super) fn named_commits(facts: &ChangePullRequestFacts) -> HashSet<&str> {
    facts
        .commits
        .iter()
        .flat_map(|commit| commit.picked_from.iter().map(String::as_str))
        .collect()
}

/// Whether two changes are the same code, by their stable patch ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Code {
    Same,
    Differs,
    /// A patch id could not be computed: too large, too many commits, or a
    /// diff that does not show the whole change. Never taken for the same.
    Unknown,
}

/// Which commits are compared one by one when the whole diffs differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CommitsCompared {
    /// Only when their first lines are the same: cheap enough to ask about
    /// every change there is.
    Alike,
    /// Always: for two pull requests something else already connects.
    All,
}

/// Whether the whole diff, or every commit on its own, has the same stable
/// patch id in both.
pub(super) fn same_code(
    first: &ChangePullRequestFacts,
    second: &ChangePullRequestFacts,
    compared: CommitsCompared,
    reads: &mut Reads<'_>,
) -> Result<Code, NotRead> {
    let whole = same_whole(first, second, reads)?;
    if whole == Code::Same {
        return Ok(Code::Same);
    }
    let (one, other) = (own_commits(first), own_commits(second));
    if !first.all_commits_read || !second.all_commits_read {
        return Ok(Code::Unknown);
    }
    if one.is_empty()
        || one.len() != other.len()
        || (compared == CommitsCompared::Alike
            && sorted(one.iter().map(|commit| commit.headline.clone()))
                != sorted(other.iter().map(|commit| commit.headline.clone())))
    {
        return Ok(whole);
    }
    if one.len() > MAX_COMPARED_COMMITS {
        return Ok(Code::Unknown);
    }
    let mut patches = |commits: &[&ChangeCommit]| {
        commits
            .iter()
            .map(|commit| commit_patch(&commit.oid, reads))
            .collect::<Result<Option<Vec<_>>, _>>()
            .map(|patches| patches.map(|patches| sorted(patches.into_iter())))
    };
    let Some(one) = patches(&one)? else {
        return Ok(Code::Unknown);
    };
    Ok(match patches(&other)? {
        None => Code::Unknown,
        Some(other) if other == one => Code::Same,
        Some(_) => whole,
    })
}

/// Whether every commit of `second` is a clean pick: the same patch as the
/// one commit its trailer names. Then it holds exactly what its trailers say,
/// also when it brings several changes at once.
pub(super) fn clean_picks(
    second: &ChangePullRequestFacts,
    reads: &mut Reads<'_>,
) -> Result<Code, NotRead> {
    if !second.all_commits_read || second.commits.len() > MAX_COMPARED_COMMITS {
        return Ok(Code::Unknown);
    }
    let mut picks = Vec::new();
    for commit in &second.commits {
        // A merge, a commit of its own, or several picked into one.
        let [named] = commit.picked_from.as_slice() else {
            return Ok(Code::Differs);
        };
        if commit.parent_count > 1 {
            return Ok(Code::Differs);
        }
        picks.push((named, &commit.oid));
    }
    for (named, pick) in picks {
        match (commit_patch(named, reads)?, commit_patch(pick, reads)?) {
            (Some(named), Some(pick)) if named == pick => {}
            (Some(_), Some(_)) => return Ok(Code::Differs),
            _ => return Ok(Code::Unknown),
        }
    }
    Ok(Code::Same)
}

fn same_whole(
    first: &ChangePullRequestFacts,
    second: &ChangePullRequestFacts,
    reads: &mut Reads<'_>,
) -> Result<Code, NotRead> {
    if first.additions != second.additions
        || first.deletions != second.deletions
        || first.changed_files != second.changed_files
    {
        return Ok(Code::Differs);
    }
    if first.changed_files > MAX_CHANGE_DIFF_FILES
        || first.additions.saturating_add(first.deletions) > MAX_CHANGE_DIFF_LINES
    {
        return Ok(Code::Unknown);
    }
    let Some(one) = whole_patch(first, reads)? else {
        return Ok(Code::Unknown);
    };
    match whole_patch(second, reads)? {
        None => Ok(Code::Unknown),
        Some(other) if other != one => Ok(Code::Differs),
        // The diffs were read after the facts. A commit pushed in between
        // would have been compared under the older head.
        Some(_) if reads.still_at_head(first)? && reads.still_at_head(second)? => Ok(Code::Same),
        Some(_) => Ok(Code::Unknown),
    }
}

fn commit_patch(oid: &str, reads: &mut Reads<'_>) -> Result<Option<String>, NotRead> {
    reads.patch_id(&ChangeDiffOf::Commit(oid.to_owned()), oid)
}

fn sorted(values: impl Iterator<Item = String>) -> Vec<String> {
    let mut values = values.collect::<Vec<_>>();
    values.sort_unstable();
    values
}

fn whole_patch(
    facts: &ChangePullRequestFacts,
    reads: &mut Reads<'_>,
) -> Result<Option<String>, NotRead> {
    reads.patch_id(&ChangeDiffOf::PullRequest(facts.number), &facts.head_oid)
}

/// The tickets a pull request's branch and title name.
pub(super) fn ticket_keys(facts: &ChangePullRequestFacts) -> HashSet<String> {
    let mut keys = tickets_in(&facts.head_branch);
    keys.extend(tickets_in(&facts.title));
    keys
}

/// Tickets like `PAY-79`: two or more letters, `-` or `_`, a number, in any
/// case.
pub(in crate::task_source) fn tickets_in(text: &str) -> HashSet<String> {
    let mut keys = HashSet::new();
    let bytes = text.as_bytes();
    for (at, separator) in bytes.iter().enumerate() {
        if !matches!(separator, b'-' | b'_') {
            continue;
        }
        let start = bytes[..at]
            .iter()
            .rposition(|byte| !byte.is_ascii_alphanumeric())
            .map_or(0, |before| before + 1);
        let digits = bytes[at + 1..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        let end = at + 1 + digits;
        let project = &bytes[start..at];
        let letters_first = project.len() >= 2 && project.iter().all(u8::is_ascii_alphabetic);
        let ends_there = !text[end..]
            .chars()
            .next()
            .is_some_and(char::is_alphanumeric);
        let starts_there = !text[..start]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric);
        if letters_first
            && starts_there
            && ends_there
            && (1..=9).contains(&digits)
            && bytes[at + 1] != b'0'
        {
            let project = text[start..at].to_ascii_uppercase();
            if !NOT_TICKETS.contains(&project.as_str()) {
                keys.insert(format!("{project}-{}", &text[at + 1..end]));
            }
        }
    }
    keys
}

/// A pull request that takes something back is never the change it names.
pub(super) fn is_revert(facts: &ChangePullRequestFacts) -> bool {
    facts.head_branch.starts_with("revert-")
        || facts.title.starts_with("Revert \"")
        || (!facts.commits.is_empty() && facts.commits.iter().all(|commit| commit.reverts))
}
