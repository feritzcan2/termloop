import { useEffect } from "react";
import type { FileEditor, FileEditorSnapshot } from "../file-editor.js";
import type { ChangeEntry } from "./ChangeFileTree.js";

/// Editor tabs for the reviewed Project checkout or Task worktree.
export type ChangesEditing = { editor: FileEditor; snapshot: FileEditorSnapshot; readOnly: boolean };

/// The worktree path a local change can be edited at. Committed and pull
/// request changes, deletions, and paths shown through an opaque identifier
/// have no working-tree file to open.
export function editableChangePath(entry: ChangeEntry | undefined): string | undefined {
  if (!entry || !("side" in entry) || entry.kind === "deleted" || entry.path_encoding !== "utf8") return undefined;
  return entry.display_path;
}

/// Viewing a change opens its file only for as long as it is shown, unless
/// it was already open or still holds unsaved edits. A tab that was already
/// open may hold content from before the change was made (an agent edited
/// the file since), so a clean one re-reads the file. Opened while the
/// pre-image is still on its way, so both reads run at once.
export function useEditableChangeFile(editor: FileEditor | undefined, path: string | undefined): void {
  useEffect(() => {
    if (!editor || path === undefined) return;
    const alreadyOpen = editor.tab(path) !== undefined;
    editor.open(path);
    if (alreadyOpen) editor.revalidate(path);
    return () => { if (!alreadyOpen && !editor.tab(path)?.dirty) editor.close(path); };
  }, [editor, path]);
}
