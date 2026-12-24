use super::*;

const NOW: u64 = 1_800_000_000_000;
const DAY_MS: u64 = 24 * 60 * MINUTE_MS;

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "termloop-timeline-{}",
            termloop_platform::generate_uuid_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn file(&self) -> PathBuf {
        self.0.join("samples.jsonl")
    }

    fn open(&self, now: u64) -> ServerTimeline {
        ServerTimeline::open(&self.file(), now)
    }

    fn lines(&self) -> usize {
        std::fs::read(self.file())
            .unwrap()
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .count()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sample(at: u64, started: u64, memory: u64) -> ServerSample {
    let mut measures = ServerMeasures::default();
    measures.set(ServerMeasure::ServerMemory, Some(memory));
    measures.set(ServerMeasure::DiskFree, Some(1_000_000 - memory));
    ServerSample {
        at_epoch_ms: at,
        server_started_at_epoch_ms: started,
        measures,
    }
}

#[test]
fn samples_outlive_the_server_and_what_is_not_known_stays_so() {
    let folder = Folder::new();
    let mut timeline = folder.open(NOW);
    assert_eq!(timeline.view(DAY_MS, NOW).latest, None);
    assert!(timeline.add(sample(NOW, NOW - 5, 10)));
    drop(timeline);

    let later = NOW + 2 * MINUTE_MS;
    let mut timeline = folder.open(later);
    assert!(timeline.add(sample(later, later - 9, 20)));
    let view = timeline.view(DAY_MS, later);
    // One stretch of time, but two servers.
    assert_eq!(view.points.len(), 2);
    assert_eq!(view.restarts, [later - 9]);
    assert_eq!(view.latest, Some(sample(later, later - 9, 20)));
    let known = view.points[0].measures;
    assert_eq!(known.get(ServerMeasure::ServerMemory), Some(10));
    assert_eq!(known.get(ServerMeasure::AgentMemory), None);
    assert_eq!(
        timeline.newest(ServerMeasure::DiskFree),
        Some((later, 999_980))
    );
    assert_eq!(timeline.newest(ServerMeasure::OpenFiles), None);
    assert_eq!(folder.lines(), 2);
}

#[test]
fn a_damaged_file_costs_only_what_cannot_be_read() {
    let folder = Folder::new();
    let good = String::from_utf8(sample(NOW, NOW, 10).line()).unwrap();
    // A line of a later version, others that are none, and one cut off.
    let later = "[1799999940000,1,7,null,null,null,null,null,null,99]";
    std::fs::write(
        folder.file(),
        format!("{good}\n{later}\nrubbish\n[1]\n[null,1,2]\n{{}}\n[1799999"),
    )
    .unwrap();
    let mut timeline = folder.open(NOW);
    assert_eq!(timeline.view(DAY_MS, NOW).points.len(), 2);
    assert!(timeline.add(sample(NOW + MINUTE_MS, NOW, 11)));
    assert_eq!(folder.lines(), 3);

    for damaged in [vec![0xff; 5_000], vec![b'['; FILE_MAX_BYTES + 1]] {
        std::fs::write(folder.file(), damaged).unwrap();
        let mut timeline = folder.open(NOW);
        assert_eq!(timeline.view(DAY_MS, NOW).points, []);
        assert!(timeline.add(sample(NOW, NOW, 12)));
        assert_eq!(folder.lines(), 1);
    }

    // Not even a file: it goes on without one.
    std::fs::remove_file(folder.file()).unwrap();
    std::fs::create_dir(folder.file()).unwrap();
    let mut timeline = folder.open(NOW);
    assert!(!timeline.add(sample(NOW, NOW, 13)));
    assert_eq!(timeline.view(DAY_MS, NOW).points.len(), 1);
}

#[test]
fn keeps_seven_days_and_writes_the_file_anew_only_now_and_then() {
    let folder = Folder::new();
    let line = |at| String::from_utf8(sample(at, 1, 10).line()).unwrap();
    let week = KEPT_MS / MINUTE_MS;
    let lines = (0..=week + SPARE_LINES as u64 - 3)
        .map(|age| line(NOW - age * MINUTE_MS))
        .collect::<Vec<_>>();
    std::fs::write(folder.file(), lines.join("\n") + "\n").unwrap();
    let mut timeline = folder.open(NOW);
    assert_eq!(timeline.samples.len() as u64, week + 1);
    // What is too old stays in the file for a while.
    timeline.add(sample(NOW + MINUTE_MS, 1, 10));
    assert_eq!(folder.lines(), lines.len() + 1);
    for minute in 2..5 {
        timeline.add(sample(NOW + minute * MINUTE_MS, 1, 10));
    }
    let kept = folder.lines() as u64;
    assert!((week..=week + 2).contains(&kept), "{kept}");
    assert_eq!(timeline.samples.len() as u64, week + 1);
}

#[test]
fn a_view_is_thinned_but_keeps_every_peak() {
    let folder = Folder::new();
    let peak = NOW - 3 * DAY_MS;
    let text = (0..=KEPT_MS / MINUTE_MS)
        .rev()
        .map(|age| {
            let at = NOW - age * MINUTE_MS;
            let line = sample(at, 1, if at == peak { 5_000 } else { 100 }).line();
            String::from_utf8(line).unwrap() + "\n"
        })
        .collect::<String>();
    std::fs::write(folder.file(), text).unwrap();
    let timeline = folder.open(NOW);
    for (span, peaks) in [(KEPT_MS, 1), (DAY_MS, 0)] {
        let view = timeline.view(span, NOW);
        assert!((280..=290).contains(&view.points.len()));
        assert!(view.restarts.is_empty());
        let known = |measure| {
            view.points
                .iter()
                .filter_map(move |point| point.measures.get(measure))
                .collect::<Vec<_>>()
        };
        let memory = known(ServerMeasure::ServerMemory);
        let free = known(ServerMeasure::DiskFree);
        assert_eq!(
            memory.iter().filter(|value| **value == 5_000).count(),
            peaks
        );
        // The least free space is the one that matters.
        assert_eq!(
            free.iter().filter(|value| **value == 995_000).count(),
            peaks
        );
    }
}

#[test]
fn a_server_that_restarts_all_the_time_still_gives_a_bounded_view() {
    let folder = Folder::new();
    let mut timeline = folder.open(NOW);
    for minute in 0..1_440 {
        let at = NOW + minute * MINUTE_MS;
        timeline.samples.push(sample(at, at - 1, 10));
    }
    let view = timeline.view(DAY_MS, NOW + DAY_MS);
    assert_eq!(view.restarts.len(), RESTARTS_MAX);
    assert!(view.points.len() <= 400, "{}", view.points.len());
}

#[test]
fn a_clock_that_was_set_back_leaves_nothing_from_the_future() {
    let folder = Folder::new();
    let mut timeline = folder.open(NOW);
    timeline.add(sample(NOW + 30 * DAY_MS, 1, 10));
    timeline.add(sample(NOW, 1, 11));
    timeline.add(sample(NOW - MINUTE_MS, 1, 12));
    let view = timeline.view(DAY_MS, NOW);
    assert_eq!(timeline.samples.len(), 2);
    assert_eq!(view.latest, Some(sample(NOW, 1, 11)));
}
