import type { AllProjectsGrouping } from "../all-projects-view-memory.js";
import { Icon } from "./Icon.js";

/// "All Projects" is a scope, not a view of one Project, so it is chosen where
/// the Project is chosen: in the Project switcher, above the Projects. While it
/// is the scope, the switcher names it instead of a Project the list below
/// does not limit itself to, and the view bar's Project tabs give way to the
/// one choice this scope has, how to group its agents.

/// The line under "All Projects" in the switcher.
export function allProjectsScopeSummary(counts: { agents: number; waiting: number }): string {
  const agents = counts.agents === 1 ? "1 agent" : `${counts.agents} agents`;
  return counts.waiting > 0 ? `${agents} · ${counts.waiting} need you` : agents;
}

/// The switcher's trigger while the scope is every Project.
export function AllProjectsTriggerCopy({ summary }: { summary: string }) {
  return <>
    <span className="project-avatar all-projects-avatar" aria-hidden="true"><Icon name="layers" /></span>
    <span className="project-trigger-copy">
      <strong id="project-title">All Projects</strong>
      <small>{summary}</small>
    </span>
  </>;
}

/// The switcher menu's first entry. It carries the same waiting dot as the
/// trigger, so the menu still says where someone waits once it is open.
export function AllProjectsMenuItem({ selected, waitingCount, shortcut, select }: {
  selected: boolean;
  /// Agents waiting in Projects other than the one selected.
  waitingCount: number;
  /// Shown like the Projects' Cmd+1…Cmd+9 hints below it.
  shortcut?: string;
  select(): void;
}) {
  return <button
    type="button"
    role="menuitem"
    className="all-projects-menu-item"
    aria-current={selected ? "true" : undefined}
    data-project-selected={selected ? "true" : undefined}
    data-all-projects-option="true"
    onClick={select}
  >
    <span className="project-avatar all-projects-avatar" aria-hidden="true"><Icon name="layers" /></span>
    <span className="project-menu-project-copy"><strong>All Projects</strong></span>
    <span className="all-projects-menu-trailing">
      {waitingCount > 0
        ? <span className="workspace-view-attention" role="img" aria-label={`${waitingCount} agents in other Projects need you`} />
        : null}
      {shortcut ? <kbd className="project-shortcut-hint">{shortcut}</kbd> : null}
    </span>
    <span className="project-selected-mark" aria-hidden="true">{selected ? "✓" : ""}</span>
  </button>;
}

/// Takes the Project tabs' place in the view bar while the scope is every
/// Project: grouping is the only way to look at it differently.
export function AllProjectsGroupingSwitch({ groupBy, select }: {
  groupBy: AllProjectsGrouping;
  select(groupBy: AllProjectsGrouping): void;
}) {
  return (
    <div className="workspace-view-switch all-projects-grouping-switch" role="radiogroup" aria-label="Group agents by">
      {(["project", "state"] as const).map((option) => (
        <button
          key={option}
          type="button"
          role="radio"
          aria-checked={groupBy === option}
          className={groupBy === option ? "selected" : undefined}
          data-all-projects-grouping={option}
          title={option === "project" ? "One heading per Project" : "One heading per state, most urgent first"}
          onClick={() => select(option)}
        ><Icon name={option === "project" ? "layers" : "agent"} /><span className="workspace-view-label">{option === "project" ? "By Project" : "By State"}</span></button>
      ))}
    </div>
  );
}
