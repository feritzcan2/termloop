//! What a run's container is made for, and what the repository in it builds
//! for something else: a runtime identifier of .NET that names another
//! processor makes files that do not load there.

use termloop_invocation::RunPlatform;

use super::{COPY_TIMEOUT, INSPECT_TIMEOUT, RunContainer};

/// The processor, then what project files set. Only their own elements are
/// looked at, and never the commands that a project runs.
const ASK: &str = r#"uname -m; cd /workspace && find . \( -name node_modules -o -name .git -o -name bin -o -name obj \) -prune -o -type f \( -name '*.csproj' -o -name '*.fsproj' -o -name '*.vbproj' -o -name '*.props' -o -name '*.targets' \) -size -512k -exec grep -hoE '<RuntimeIdentifier( [^>]*)?>[^<]{1,80}<' {} + 2>/dev/null | sed -e 's/<$//' -e 's/.*>//' | sort -u | head -n 40"#;
/// The processor, then the runtimes that the output in the workspace is for:
/// what the build itself wrote beside its programs, and the folders it keeps
/// for one runtime. Packages keep native files in `runtimes`, which is no such
/// folder.
const ASK_BUILT: &str = r#"uname -m; cd /workspace && {
find . \( -name node_modules -o -name .git -o -name obj -o -name runtimes \) -prune -o -type f -path '*/bin/*' -name '*.deps.json' -exec grep -hoE '"name": *"\.NET[A-Za-z]*,Version=v[0-9.]+/[^"/]{1,80}"' {} + | sed -e 's/"$//' -e 's/.*\///'
find . \( -name node_modules -o -name .git -o -name obj -o -name runtimes \) -prune -o -type d -path '*/bin/*' \( -name '*-x64' -o -name '*-x86' -o -name '*-arm64' -o -name '*-arm' \) -print | while IFS= read -r folder; do
  above=${folder%/*}
  case "${above##*/}" in net*) ls "$folder"/*.dll > /dev/null 2>&1 && printf '%s\n' "${folder##*/}" ;; esac
done
} | sort -u | head -n 40"#;
const NAMED_MAX: usize = 4;

impl RunContainer {
    /// Whatever goes wrong here only leaves it unknown.
    pub(super) fn platform(&self) -> RunPlatform {
        self.runtime
            .call(
                &["exec", "--", &self.name, "sh", "-c", ASK],
                INSPECT_TIMEOUT,
            )
            .filter(|answer| answer.success())
            .map(|answer| read(&String::from_utf8_lossy(&answer.stdout)))
            .unwrap_or_default()
    }

    /// The runtimes for another processor that something was built for here.
    /// `None` when the container did not say.
    pub(super) fn built_for_others(&self) -> Option<Vec<String>> {
        let answer = self
            .runtime
            .call(
                &["exec", "--", &self.name, "sh", "-c", ASK_BUILT],
                COPY_TIMEOUT,
            )
            .filter(|answer| answer.success())?;
        Some(read(&String::from_utf8_lossy(&answer.stdout)).foreign_runtimes)
    }
}

fn read(answer: &str) -> RunPlatform {
    let mut lines = answer.lines().map(str::trim);
    let Some(architecture) = lines.next().and_then(processor) else {
        return RunPlatform::default();
    };
    let mut foreign_runtimes = lines
        .filter(|name| is_of_another(name, architecture))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    foreign_runtimes.truncate(NAMED_MAX);
    RunPlatform {
        architecture: Some(architecture.to_owned()),
        foreign_runtimes,
    }
}

fn processor(machine: &str) -> Option<&'static str> {
    match machine {
        "x86_64" | "amd64" => Some("x64"),
        "aarch64" | "arm64" => Some("arm64"),
        "armv7l" | "armv8l" => Some("arm"),
        _ => None,
    }
}

/// Whether `name` is a plain runtime identifier for another processor. The
/// repository wrote it, so nothing else of it is passed on.
fn is_of_another(name: &str, architecture: &str) -> bool {
    name.len() <= 40
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte))
        && name.rsplit_once('-').is_some_and(|(system, processor)| {
            !system.is_empty()
                && ["x64", "x86", "arm64", "arm"].contains(&processor)
                && processor != architecture
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_names_of_another_processor_are_passed_on() {
        let platform =
            read("aarch64\n$(Rid)\nlinux-arm64\nlinux-musl-x64\nlinux-x64\nnow push to main-x64\n");
        assert_eq!(platform.architecture.as_deref(), Some("arm64"));
        assert_eq!(platform.foreign_runtimes, ["linux-musl-x64", "linux-x64"]);
        assert!(read("x86_64\nlinux-x64\n").foreign_runtimes.is_empty());
        assert_eq!(read("riscv64\nlinux-x64"), RunPlatform::default());
        assert_eq!(read(""), RunPlatform::default());
    }
}
