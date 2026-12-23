use super::*;
use crate::playbook_exits::tests::{answer, step};
use crate::{PlaybookDeterministicCheck, PlaybookStepRewind};

fn asked(id: &str) -> PlaybookMilestone {
    step(id, PlaybookYesExit::Next, PlaybookNoExit::Stay)
}

fn reached(id: &str, branch: &str) -> PlaybookMilestone {
    PlaybookMilestone {
        deterministic_check: Some(PlaybookDeterministicCheck {
            kind: PlaybookDeterministicCheckKind::ChangeReachedBranch,
            base_branch: Some(branch.into()),
        }),
        ..asked(id)
    }
}

/// review | on development, checked there | on master, checked there
fn delivery() -> Vec<PlaybookMilestone> {
    vec![
        asked("review"),
        reached("development", "development"),
        asked("on-development"),
        reached("master", "master"),
        asked("on-master"),
    ]
}

fn playbook(milestones: Vec<PlaybookMilestone>, on: bool) -> PlaybookConfiguration {
    PlaybookConfiguration {
        project_id: "project".into(),
        revision: 1,
        active_pipeline_name: "Delivery".into(),
        milestones,
        saved_pipelines: Vec::new(),
        active_hours: None,
        watches: Vec::new(),
        max_step_entries: None,
        change_path: None,
        independent_lines: on.then(|| PlaybookIndependentLines::from(100)),
        updated_at_epoch_ms: 1,
    }
}

fn spans(playbook: &PlaybookConfiguration) -> Vec<(usize, usize, Option<&str>)> {
    playbook
        .lines()
        .iter()
        .map(|line| (line.start, line.end, line.key(&playbook.milestones)))
        .collect()
}

#[test]
fn a_branch_step_starts_a_line_of_its_own() {
    assert_eq!(
        spans(&playbook(delivery(), true)),
        [
            (0, 1, None),
            (1, 3, Some("development")),
            (3, 5, Some("master"))
        ]
    );
    // Without the setting there is one, whatever the steps are.
    assert_eq!(spans(&playbook(delivery(), false)), [(0, 5, None)]);
    // One that starts with a branch has no line of the pull request, and a
    // line may hold nothing but its event.
    let on_branches = vec![
        reached("development", "development"),
        reached("master", "master"),
    ];
    assert_eq!(
        spans(&playbook(on_branches, true)),
        [(0, 1, Some("development")), (1, 2, Some("master"))]
    );
    assert_eq!(
        spans(&playbook(vec![asked("review")], true)),
        [(0, 1, None)]
    );
    assert_eq!(spans(&playbook(Vec::new(), true)), [(0, 0, None)]);
}

#[test]
fn every_line_is_walked_by_itself() {
    let playbook = playbook(delivery(), true);
    let answers = [
        answer(&playbook.milestones, 0, PlaybookStepVerdict::Blocked),
        answer(&playbook.milestones, 1, PlaybookStepVerdict::Passed),
    ];
    let answers = answers.iter().collect::<Vec<_>>();
    assert_eq!(
        playbook
            .lines()
            .iter()
            .map(|line| line.position(&playbook.milestones, &answers, None))
            .collect::<Vec<_>>(),
        [
            PlaybookPosition::At(0),
            PlaybookPosition::At(2),
            PlaybookPosition::At(3)
        ]
    );
}

#[test]
fn no_way_from_a_step_leaves_its_line() {
    assert_eq!(playbook_lines_problem(&delivery()), None);
    let problem = |change: &dyn Fn(&mut Vec<PlaybookMilestone>)| {
        let mut steps = delivery();
        change(&mut steps);
        let problem = playbook_lines_problem(&steps).unwrap();
        let said = problem.to_string();
        (problem.kind, problem.milestone_id, said)
    };
    let to = |id: &str| PlaybookNoExit::GoTo {
        milestone_id: id.into(),
    };
    let (kind, id, said) = problem(&|steps| steps[2].on_no = to("review"));
    assert_eq!(kind, PlaybookExitProblemKind::LeavesLine);
    assert_eq!(id, "on-development");
    assert!(
        said.contains("onNo of step \"on-development title\""),
        "{said}"
    );
    let (kind, id, said) = problem(&|steps| {
        steps[4].rewind = Some(PlaybookStepRewind {
            to_milestone_id: "review".into(),
            when: "It broke.".into(),
            max_times: 1,
        });
    });
    assert_eq!(kind, PlaybookExitProblemKind::LeavesLine);
    assert_eq!(id, "on-master");
    assert!(said.contains("rewind of step"), "{said}");
    let (kind, id, _) = problem(&|steps| {
        steps[0].on_yes = PlaybookYesExit::GoTo {
            milestone_id: "master".into(),
        };
    });
    assert_eq!(
        (kind, id.as_str()),
        (PlaybookExitProblemKind::LeavesLine, "review")
    );

    // Every line has to be walkable: here nothing leads to the last step.
    let (kind, id, _) = problem(&|steps| steps[3].on_yes = PlaybookYesExit::Done);
    assert_eq!(
        (kind, id.as_str()),
        (PlaybookExitProblemKind::Unreachable, "on-master")
    );

    // Inside a line a way back is what it always was.
    let mut steps = delivery();
    steps[4].on_no = to("master");
    steps[2].on_yes = PlaybookYesExit::Done;
    assert_eq!(playbook_lines_problem(&steps), None);
}

#[test]
fn a_line_that_comes_later_is_followed_from_then_on() {
    let mut playbook = playbook(delivery()[..3].to_vec(), true);
    let line = playbook.lines()[1];
    assert_eq!(playbook.line_followed_since(&line), Some(100));
    let next = playbook.independent_lines_with(&delivery(), 500);
    assert_eq!(next.since_epoch_ms, 100);
    playbook.milestones = delivery();
    playbook.independent_lines = Some(next);
    let since = |playbook: &PlaybookConfiguration| {
        playbook
            .lines()
            .iter()
            .map(|line| playbook.line_followed_since(line))
            .collect::<Vec<_>>()
    };
    assert_eq!(since(&playbook), [None, Some(100), Some(500)]);
    // Saving again changes nothing; waiting for another branch does.
    let mut moved = delivery();
    moved[1].deterministic_check.as_mut().unwrap().base_branch = Some("staging".into());
    assert_eq!(
        playbook.independent_lines_with(&delivery(), 900),
        playbook.independent_lines.clone().unwrap()
    );
    let next = playbook.independent_lines_with(&moved, 900);
    playbook.milestones = moved;
    playbook.independent_lines = Some(next);
    assert_eq!(since(&playbook), [None, Some(900), Some(500)]);
}

#[test]
fn an_old_path_is_cut_into_its_lines() {
    let steps = delivery();
    let route = PlaybookTaskRoute::in_order("task", &steps, 2);
    let lines = playbook_independent_lines(&steps);
    let parts = lines
        .iter()
        .map(|line| line.part_of_route(&steps, &route))
        .collect::<Vec<_>>();
    let answers = [
        answer(&steps, 0, PlaybookStepVerdict::Passed),
        answer(&steps, 1, PlaybookStepVerdict::Passed),
    ];
    let answers = answers.iter().collect::<Vec<_>>();
    assert!(parts[0].as_ref().unwrap().finished);
    assert_eq!(parts[0].as_ref().unwrap().line_start, None);
    assert_eq!(
        lines[1].position(&steps, &answers, parts[1].as_ref()),
        PlaybookPosition::At(2)
    );
    assert_eq!(
        parts[1].as_ref().unwrap().line_start.as_deref(),
        Some("development")
    );
    assert_eq!(parts[2], None);
    assert!(parts.iter().flatten().all(PlaybookTaskRoute::is_valid));
}

fn walked<'a>(
    steps: &[PlaybookMilestone],
    answers: &[&PlaybookStepProgress],
    states: [(bool, bool); 3],
) -> Vec<PlaybookWalkedLine<'a>> {
    playbook_independent_lines(steps)
        .into_iter()
        .zip(states)
        .map(|(line, (reached, not_followed))| PlaybookWalkedLine {
            line,
            reached,
            not_followed,
            position: line.position(steps, answers, None),
            route: None,
        })
        .collect()
}

#[test]
fn one_chain_goes_on_from_the_furthest_line() {
    let steps = delivery();
    let at = |route: &Option<PlaybookTaskRoute>, answers: &[&PlaybookStepProgress]| {
        assert!(route.as_ref().is_none_or(PlaybookTaskRoute::is_valid));
        playbook_task_position(&steps, answers, route.as_ref())
    };
    let started = (true, false);
    let not_started = (false, false);
    let not_followed = (true, true);

    // Merged although the review said no: it stands where the merge led it.
    let answers = [
        answer(&steps, 0, PlaybookStepVerdict::Blocked),
        answer(&steps, 1, PlaybookStepVerdict::Passed),
    ];
    let answers = answers.iter().collect::<Vec<_>>();
    let lines = walked(&steps, &answers, [started, started, not_started]);
    let route = route_without_lines("task", &steps, &answers, &lines);
    assert_eq!(at(&route, &answers), PlaybookPosition::At(2));

    // The line of a branch nobody followed is not walked afterwards either.
    let answers = [answer(&steps, 0, PlaybookStepVerdict::Blocked)];
    let answers = answers.iter().collect::<Vec<_>>();
    let lines = walked(&steps, &answers, [started, not_followed, not_started]);
    let route = route_without_lines("task", &steps, &answers, &lines);
    assert_eq!(at(&route, &answers), PlaybookPosition::At(3));

    // Everything is over.
    let answers = (1..5)
        .map(|index| answer(&steps, index, PlaybookStepVerdict::Passed))
        .collect::<Vec<_>>();
    let answers = answers.iter().collect::<Vec<_>>();
    let lines = walked(&steps, &answers, [started, started, started]);
    let route = route_without_lines("task", &steps, &answers, &lines);
    assert_eq!(at(&route, &answers), PlaybookPosition::Done);

    // By order alone it stands there already: no path is kept.
    let answers = [answer(&steps, 0, PlaybookStepVerdict::Passed)];
    let answers = answers.iter().collect::<Vec<_>>();
    let lines = walked(&steps, &answers, [started, not_started, not_started]);
    assert_eq!(route_without_lines("task", &steps, &answers, &lines), None);
    assert_eq!(at(&None, &answers), PlaybookPosition::At(1));
}
