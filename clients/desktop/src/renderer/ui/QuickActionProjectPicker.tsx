import type { Ref } from "react";
import type { KeyboardPlatform } from "../command-surface.js";
import type { Project } from "../model.js";

/// The Project a Quick Action runs in, shown as a chip like the Agent profile
/// beside it rather than as a line of header text: when the sidebar shows every
/// Project, the Project selected underneath is only a guess, so the choice has
/// to look like one. The chip carries the Project's name and nothing else, so
/// the name is what fits; where it runs (folder, worktree, shortcut) is in its
/// tooltip. The native select stays laid over the chip for keyboard,
/// accessibility, and the themed picker popup.

type KeyShape = { key: string; code?: string; metaKey: boolean; ctrlKey: boolean; altKey: boolean; shiftKey: boolean };

/// ⌘P on macOS, Ctrl+P elsewhere, opens the picker from anywhere in the composer.
export function matchesQuickActionProjectShortcut(event: KeyShape, platform: KeyboardPlatform): boolean {
  const primary = platform === "mac" ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
  return primary && !event.altKey && !event.shiftKey && (event.code === "KeyP" || event.key.toLowerCase() === "p");
}

export function quickActionProjectShortcutLabel(platform: KeyboardPlatform): string {
  return platform === "mac" ? "⌘P" : "Ctrl+P";
}

/// Opens the select's popup where the platform allows it; focus alone still
/// lets arrow keys and type-ahead choose.
export function openQuickActionProjectPicker(select: HTMLSelectElement | null): void {
  if (!select || select.disabled) return;
  select.focus();
  try { select.showPicker?.(); } catch { /* not user-activated or unsupported: focus is enough */ }
}

export function QuickActionProjectPicker({ projects, projectId, location, select, confirm, platform, selectRef }: {
  projects: readonly Project[];
  projectId: string;
  /// The folder the Agent starts in: the Project's, or a Task worktree's.
  location?: string | undefined;
  select(projectId: string): void;
  /// The Project was not chosen by looking at it (the sidebar shows every
  /// Project), so the chip asks to be checked until the user picks one.
  confirm: boolean;
  platform: KeyboardPlatform;
  selectRef?: Ref<HTMLSelectElement> | undefined;
}) {
  const project = projects.find((candidate) => candidate.id === projectId);
  const shortcut = quickActionProjectShortcutLabel(platform);
  return (
    <div
      className={`quick-action-project${confirm ? " confirm" : ""}`}
      title={[location, confirm ? `Check the Project this runs in (${shortcut})` : `Change Project (${shortcut})`].filter(Boolean).join("\n")}
      data-quick-action-project-confirm={confirm ? "true" : undefined}
    >
      <span className="project-avatar" aria-hidden="true">{project?.name.slice(0, 1).toUpperCase() ?? "–"}</span>
      <strong>{project?.name ?? "No Project"}</strong>
      <b aria-hidden="true"><svg viewBox="0 0 12 12"><path d="M2.5 4.5 6 8l3.5-3.5" /></svg></b>
      <select
        ref={selectRef}
        aria-label="Run in Project"
        aria-keyshortcuts={platform === "mac" ? "Meta+P" : "Control+P"}
        value={projectId}
        disabled={projects.length === 0}
        onChange={(event) => select(event.target.value)}
      >
        {projects.map((candidate) => <option key={candidate.id} value={candidate.id}>{candidate.name}</option>)}
      </select>
    </div>
  );
}
