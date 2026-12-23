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

/// What the trailers of `second` say about `first`.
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

/// Whether the whole diff, or every commit on its own, has the same stable
/// patch id in both.
pub(super) fn same_code(
    first: &ChangePullRequestFacts,
    second: &ChangePullRequestFacts,
    reads: &mut Reads<'_>,
) -> Result<bool, NotRead> {
    if same_size(first, second)
        && let Some(one) = whole_patch(first, reads)?
        && whole_patch(second, reads)? == Some(one)
        // The diffs were read after the facts. A commit pushed in between
        // would have been compared under the older head.
        && reads.still_at_head(first)?
        && reads.still_at_head(second)?
    {
        return Ok(true);
    }
    let (one, other) = (own_commits(first), own_commits(second));
    if !first.all_commits_read
        || !second.all_commits_read
        || one.is_empty()
        || one.len() != other.len()
        || one.len() > MAX_COMPARED_COMMITS
        || sorted(one.iter().map(|commit| commit.headline.clone()))
            != sorted(other.iter().map(|commit| commit.headline.clone()))
    {
        return Ok(false);
    }
    let mut patches = |commits: &[&ChangeCommit]| {
        commits
            .iter()
            .map(|commit| reads.patch_id(&ChangeDiffOf::Commit(commit.oid.clone()), &commit.oid))
            .collect::<Result<Option<Vec<_>>, _>>()
            .map(|patches| patches.map(|patches| sorted(patches.into_iter())))
    };
    let Some(one) = patches(&one)? else {
        return Ok(false);
    };
    Ok(patches(&other)? == Some(one))
}

fn sorted(values: impl Iterator<Item = String>) -> Vec<String> {
    let mut values = values.collect::<Vec<_>>();
    values.sort_unstable();
    values
}

fn same_size(first: &ChangePullRequestFacts, second: &ChangePullRequestFacts) -> bool {
    first.additions == second.additions
        && first.deletions == second.deletions
        && first.changed_files == second.changed_files
        && first.changed_files <= MAX_CHANGE_DIFF_FILES
        && first.additions.saturating_add(first.deletions) <= MAX_CHANGE_DIFF_LINES
}

fn whole_patch(
    facts: &ChangePullRequestFacts,
    reads: &mut Reads<'_>,
) -> Result<Option<String>, NotRead> {
    reads.patch_id(&ChangeDiffOf::PullRequest(facts.number), &facts.head_oid)
}

/// The tickets a pull request's branch and title name, like `PAY-79`: two or
/// more letters, `-` or `_`, a number, in any case.
pub(super) fn ticket_keys(facts: &ChangePullRequestFacts) -> HashSet<String> {
    let mut keys = HashSet::new();
    for text in [&facts.head_branch, &facts.title] {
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
    }
    keys
}

/// A pull request that takes something back is never the change it names.
pub(super) fn is_revert(facts: &ChangePullRequestFacts) -> bool {
    facts.head_branch.starts_with("revert-")
        || facts.title.starts_with("Revert \"")
        || (!facts.commits.is_empty() && facts.commits.iter().all(|commit| commit.reverts))
}
