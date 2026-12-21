import { agentReasoningOptions } from "../agent-reasoning.js";
import type { AgentAccountDto } from "@termloop/contract/current";
import { useEffect, useMemo, useRef, useState, type ClipboardEvent, type DragEvent, type FormEvent, type KeyboardEvent, type ReactNode } from "react";
import type { AgentCapabilityDto, AgentLibraryEntry, AgentProfileDto, QuickActionParams, QuickActionPreviewResult, WorkflowConfigurationDto } from "@termloop/contract/current";
import type { QuickActionImageHandle } from "../../quick-action-image.js";
import type { Project, Task } from "../model.js";
import { connectionProfileIdOf } from "../../connection-scope.js";
import { droppedPathsText, dropTargetShell, insertDroppedText } from "../terminal-file-drop.js";
import {
  defaultAgentPermission,
  permissionLabel,
  readQuickActionDraft,
  readQuickActionMemory,
  QUICK_ACTION_IMAGE_LIMIT,
  rememberQuickActionAttachments,
  rememberQuickActionDraft,
  rememberQuickActionRun,
  QUICK_ACTION_AGENT_MODELS,
  QUICK_ACTION_AGENT_PERMISSIONS,
  QUICK_ACTION_AGENT_REASONING,
  type QuickActionAgentId as AgentId,
  type QuickActionPermission as Permission,
  type QuickActionReasoning as Reasoning,
} from "../quick-action-memory.js";
import { readQuickActionProfileSelection, rememberQuickActionProfileSelection } from "../quick-action-profile-memory.js";
import { AgentProfilePicker } from "./AgentProfilePicker.js";
import { requireQuickActionPreview } from "../quick-action-result.js";
import { quickActionShortcutUnavailable, type QuickActionShortcutDraft } from "../quick-action-shortcuts.js";
import { QuickActionShortcutEditor } from "./QuickActionShortcutEditor.js";
import { Icon } from "./Icon.js";
import { QuickActionJiraImport, type QuickActionJiraImportActions } from "./QuickActionJiraImport.js";
import { QuickActionProjectPicker, matchesQuickActionProjectShortcut, openQuickActionProjectPicker } from "./QuickActionProjectPicker.js";
import { keyboardPlatform } from "../command-surface.js";
import { agentCliProblem, launchErrorMessage, type AgentCliProblem } from "../control-error.js";

const IMAGE_LIMIT_MESSAGE = `Quick Action supports up to ${QUICK_ACTION_IMAGE_LIMIT} image attachments.`;

export const QUICK_ACTION_MODELS = QUICK_ACTION_AGENT_MODELS;
export const QUICK_ACTION_PERMISSIONS = QUICK_ACTION_AGENT_PERMISSIONS;
export const QUICK_ACTION_REASONING = QUICK_ACTION_AGENT_REASONING;
export const FREE_PROMPT_TEMPLATE_REF: QuickActionParams["templateRef"] = "builtin.quick-action.free-prompt";

const modelLabel = (agentId: AgentId, model: string) => agentId === "claude" ? ({
  default: "Default (recommended)",
  "opus[1m]": "Opus (1M context)",
  fable: "Fable",
  sonnet: "Sonnet",
  haiku: "Haiku",
  opus: "Opus",
}[model] ?? model) : model;

// The legacy panel truncates the run folder in the middle so the project root
// and the leaf directory both stay readable. The budget is the widest path the
// header keeps on one line at 11px monospaced.
// The tail keeps the leaf directory whole; the head takes whatever the budget
// has left once the ellipsis is paid for, so the result always fits the budget.
const PATH_BUDGET = 38;
const PATH_TAIL = 15;
const middleTruncate = (path: string) => path.length <= PATH_BUDGET
  ? path
  : `${path.slice(0, PATH_BUDGET - PATH_TAIL - 1)}…${path.slice(-PATH_TAIL)}`;

const FolderGlyph = () => <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M1.9 4.3c0-.6.4-1 1-1h3l1.3 1.5h5c.5 0 1 .4 1 1v6c0 .6-.5 1-1 1H2.9c-.6 0-1-.4-1-1V4.3Z" /></svg>;
const PuzzleGlyph = () => <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M6.1 2.7a1.7 1.7 0 0 1 3.4 0v1h2.3c.4 0 .7.3.7.7v2.3h1a1.7 1.7 0 0 1 0 3.4h-1v2.3c0 .4-.3.7-.7.7H9.5v-1a1.7 1.7 0 0 0-3.4 0v1H3.8a.7.7 0 0 1-.7-.7V4.4c0-.4.3-.7.7-.7h2.3v-1Z" /></svg>;

const profileSupportsCapability = (profile: AgentProfileDto, capability: AgentCapabilityDto) =>
  profile.agent_ids.includes(capability.agent_id) && capability.permissions.length > 0;

export function QuickActionComposer({ projects, selectedProject, confirmProject = false, tasks = [], loadTasks, capabilities, profiles, libraryProfiles = [], initialTemplateRef, manageAgents, openAgentAccounts, initialAgent, loadAccounts, jiraTaskSourceAvailable, jiraImport, droppedFilePath, pasteImage, restoreImage, discardImage, preview, launch, createShortcut, close }: {
  projects: readonly Project[];
  selectedProject: Project | undefined;
  /** Opened while the sidebar shows every Project: the selected Project is only
   *  where the user last looked, so the picker asks to be checked. */
  confirmProject?: boolean | undefined;
  /** Tasks of the selected Project; another Project's come from loadTasks. */
  tasks?: readonly Task[];
  loadTasks?: ((projectId: string) => Promise<readonly Task[]>) | undefined;
  capabilities: readonly AgentCapabilityDto[];
  profiles: readonly AgentProfileDto[];
  libraryProfiles?: readonly AgentLibraryEntry[];
  initialTemplateRef?: string | undefined;
  manageAgents?: (() => void) | undefined;
  /** Opens Settings → Agent accounts, where a missing Claude or Codex CLI can be installed. */
  openAgentAccounts?: (() => void) | undefined;
  initialAgent?: AgentId;
  createShortcut?: ((draft: QuickActionShortcutDraft) => void) | undefined;
  loadAccounts?: ((projectId: string) => Promise<AgentAccountDto[]>) | undefined;
  /** Whether the Project has an enabled Jira Task Source; the intake option is hidden otherwise. */
  jiraTaskSourceAvailable?: ((projectId: string) => Promise<boolean>) | undefined;
  /** Imports a waiting Jira issue as a Task from the Jira target; offered only with an enabled Jira Task Source. */
  jiraImport?: {
    actions: QuickActionJiraImportActions;
    workflows?: readonly WorkflowConfigurationDto[] | undefined;
    openTask(taskId: string): void;
  } | undefined;
  droppedFilePath?: ((file: File) => string) | undefined;
  pasteImage(projectId: string): Promise<QuickActionImageHandle>;
  restoreImage(attachmentId: string): Promise<QuickActionImageHandle>;
  discardImage(attachmentId: string): Promise<void>;
  preview(projectId: string, agentId: AgentId, model: string, permission: Permission, reasoning: Reasoning, templateRef: QuickActionParams["templateRef"], prompt: string, attachmentIds: string[], accountId?: string, taskId?: string, jiraTaskIntake?: boolean): Promise<QuickActionPreviewResult>;
  launch(projectId: string, agentId: AgentId, model: string, permission: Permission, reasoning: Reasoning, templateRef: QuickActionParams["templateRef"], prompt: string, attachmentIds: string[], launchTicket: string, accountId?: string, taskId?: string, jiraTaskIntake?: boolean): Promise<string | undefined>;
  close(): void;
}) {
  const [templateRef, setTemplateRef] = useState<QuickActionParams["templateRef"]>(initialTemplateRef ?? FREE_PROMPT_TEMPLATE_REF);
  const selectedProfile = profiles.find((profile) => profile.id === templateRef);
  const savedProfile = libraryProfiles.find((profile) => profile.id === templateRef);
  const availableCapabilities = useMemo(() => capabilities
    .filter((capability) => capability.available && capability.quick_action_supported), [capabilities]);
  const launchableProfiles = useMemo(() => profiles.filter((profile) => profile.user_invocable
    && availableCapabilities.some((capability) => profileSupportsCapability(profile, capability))), [availableCapabilities, profiles]);
  const profileUnavailable = templateRef !== FREE_PROMPT_TEMPLATE_REF && !launchableProfiles.some((profile) => profile.id === templateRef);
  const availableAgents = useMemo(() => availableCapabilities
    .filter((capability) => !selectedProfile || profileSupportsCapability(selectedProfile, capability))
    .map((capability) => capability.agent_id as AgentId), [availableCapabilities, selectedProfile]);
  const capabilityByAgent = useMemo(() => new Map(availableCapabilities
    .map((capability) => [capability.agent_id, capability] as const)), [availableCapabilities]);
  const memory = useMemo(readQuickActionMemory, []);
  const restoredAgent = initialAgent && availableAgents.includes(initialAgent) ? initialAgent
    : memory.lastAgentId && availableAgents.includes(memory.lastAgentId) ? memory.lastAgentId : undefined;
  // A profile reopens with the selection it last ran with; its saved library
  // defaults apply only until it has run once.
  const initialProfileRun = useMemo(() => initialTemplateRef && initialTemplateRef !== FREE_PROMPT_TEMPLATE_REF
    ? readQuickActionProfileSelection(initialTemplateRef) : undefined, []);
  const rememberedInitial = initialProfileRun && availableAgents.includes(initialProfileRun.agentId) ? initialProfileRun : undefined;
  const initialAgentId = rememberedInitial?.agentId
    ?? (savedProfile && availableAgents.includes(savedProfile.default_agent_id) ? savedProfile.default_agent_id : undefined) ?? restoredAgent ?? availableAgents[0] ?? "codex";
  const initialPreset = rememberedInitial
    ?? (savedProfile ? { model: savedProfile.default_model, permission: savedProfile.permission, reasoning: savedProfile.default_reasoning } : memory.presets[initialAgentId]);
  const initialCapability = capabilityByAgent.get(initialAgentId);
  // Quick Action opens against the Project the user is looking at. The last-run
  // Project is only a fallback for the no-selection case; letting it win sent
  // prompts typed in one Project to whichever Project ran last.
  const [projectId, setProjectId] = useState(() => selectedProject?.id
    ?? (projects.some((project) => project.id === memory.projectId) ? memory.projectId : undefined)
    ?? projects[0]?.id ?? "");
  const [projectChosen, setProjectChosen] = useState(false);
  const projectSelectRef = useRef<HTMLSelectElement>(null);
  const platform = useMemo(() => keyboardPlatform(typeof navigator === "undefined" ? "" : navigator.userAgent), []);
  const [agentId, setAgentId] = useState<AgentId>(initialAgentId);
  const [requestedTarget, setTarget] = useState<"run" | "worktree" | "jira">("run");
  const [jiraSource, setJiraSource] = useState<{ projectId: string; available: boolean }>();
  const [jiraTaskRequested, setJiraTaskRequested] = useState(false);
  const jiraAvailable = jiraSource?.projectId === projectId && jiraSource.available;
  // A Project without an enabled Jira source falls back to Run.
  const target = requestedTarget === "jira" && !(jiraAvailable && jiraImport) ? "run" : requestedTarget;
  useEffect(() => {
    if (!jiraTaskSourceAvailable || !projectId) return;
    let live = true;
    void jiraTaskSourceAvailable(projectId)
      .then((available) => { if (live) setJiraSource({ projectId, available }); })
      .catch(() => { if (live) setJiraSource({ projectId, available: false }); });
    return () => { live = false; };
  }, [jiraTaskSourceAvailable, projectId]);
  const [selectedTaskId, setSelectedTaskId] = useState<string>();
  // The Tasks handed in are the selected Project's; a Project chosen here
  // loads its own so its worktrees can be picked too.
  const [otherProjectTasks, setOtherProjectTasks] = useState<{ projectId: string; tasks: readonly Task[] }>();
  const projectTasks = projectId === selectedProject?.id || !loadTasks ? tasks
    : otherProjectTasks?.projectId === projectId ? otherProjectTasks.tasks : undefined;
  useEffect(() => {
    if (!loadTasks || !projectId || projectId === selectedProject?.id) return;
    let live = true;
    void loadTasks(projectId)
      .then((loaded) => { if (live) setOtherProjectTasks({ projectId, tasks: loaded }); })
      .catch(() => { if (live) setOtherProjectTasks({ projectId, tasks: [] }); });
    return () => { live = false; };
  }, [loadTasks, projectId, selectedProject?.id]);
  const worktreeTasks = useMemo(() => (projectTasks ?? []).filter((task) => task.project_id === projectId && task.worktree && task.archived_at_epoch_ms === null), [projectId, projectTasks]);
  const worktreeTask = worktreeTasks.find((task) => task.id === selectedTaskId) ?? worktreeTasks[0];
  // Run mode launches in the Project folder; Worktree mode launches in the
  // selected Task's managed worktree, resolved again by the main process.
  const taskId = target === "worktree" ? worktreeTask?.id : undefined;
  // The Jira target imports an issue instead of launching, so no preview runs there.
  const targetUnavailable = (target === "worktree" && !taskId) || target === "jira";
  const [accountChoices, setAccountChoices] = useState<{ projectId: string; accounts: AgentAccountDto[] }>();
  const [selectedAccount, setSelectedAccount] = useState<{ projectId: string; agentId: string; accountId: string }>();
  const [accountError, setAccountError] = useState<string>();
  const [accountReload, setAccountReload] = useState(0);
  const accounts = accountChoices?.projectId === projectId ? accountChoices.accounts.filter((account) => account.agentId === agentId) : [];
  // The daemon resolves its configured default unless the user selects an account.
  // An unavailable metadata read must never become a launch prerequisite.
  const accountId = selectedAccount?.projectId === projectId && selectedAccount.agentId === agentId
    ? selectedAccount.accountId : undefined;
  useEffect(() => {
    if (!loadAccounts || !projectId) return;
    let live = true;
    setAccountError(undefined);
    void loadAccounts(projectId).then((accounts) => { if (live) setAccountChoices({ projectId, accounts }); }).catch((cause) => { if (live) setAccountError(cause instanceof Error ? cause.message : "Could not load server accounts"); });
    return () => { live = false; };
  }, [accountReload, loadAccounts, projectId]);
  // The approved proposal moves this Agent into a new Task worktree, which
  // only a free-prompt Agent started in the Project folder can do.
  const jiraTaskOffered = jiraAvailable
    && templateRef === FREE_PROMPT_TEMPLATE_REF && target === "run";
  const jiraTaskIntake = jiraTaskOffered && jiraTaskRequested ? true : undefined;
  const [model, setModel] = useState(() => initialPreset?.model && initialCapability?.models.includes(initialPreset.model)
    ? initialPreset.model : "default");
  const [permission, setPermission] = useState<Permission>(initialPreset?.permission
    && initialCapability?.permissions.includes(initialPreset.permission)
    ? initialPreset.permission : selectedProfile?.permission ?? defaultAgentPermission(initialAgentId));
  const [reasoning, setReasoning] = useState<Reasoning>(initialPreset?.reasoning
    && agentReasoningOptions(initialCapability, model).includes(initialPreset.reasoning)
    ? initialPreset.reasoning : "default");
  // Each Project keeps its own unsent draft; switching Projects shows that Project's.
  const [draftProjectId, setDraftProjectId] = useState(projectId);
  const [savedAttachmentIds, setSavedAttachmentIds] = useState(() => readQuickActionDraft(projectId).attachmentIds ?? []);
  const [prompt, setPrompt] = useState(() => readQuickActionDraft(projectId).text ?? "");
  const [attachments, setAttachments] = useState<QuickActionImageHandle[]>([]);
  const [attachmentReady, setAttachmentReady] = useState(() => !savedAttachmentIds.length);
  const [previewResult, setPreviewResult] = useState<QuickActionPreviewResult>();
  const [error, setError] = useState<string>();
  const [running, setRunning] = useState(false);
  const submittingRef = useRef(false);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [shortcutOpen, setShortcutOpen] = useState(false);
  const [shortcutCreated, setShortcutCreated] = useState(false);
  const shortcutTriggerRef = useRef<HTMLButtonElement>(null);
  const [inspectorTab, setInspectorTab] = useState<"preview" | "raw">("preview");
  const promptRef = useRef<HTMLTextAreaElement>(null);
  const attachmentsRef = useRef<QuickActionImageHandle[]>([]);
  const projectIdRef = useRef(projectId);
  projectIdRef.current = projectId;
  const updateAttachments = (owner: string, next: QuickActionImageHandle[]) => {
    attachmentsRef.current = next;
    setAttachments(next);
    rememberQuickActionAttachments(owner, next.map((image) => image.id));
    setPreviewResult(undefined);
  };
  // Leaving a Project keeps its draft saved and loads the next Project's draft.
  if (draftProjectId !== projectId) {
    const draft = readQuickActionDraft(projectId);
    attachmentsRef.current = [];
    setDraftProjectId(projectId);
    setPrompt(draft.text ?? "");
    setAttachments([]);
    setSavedAttachmentIds(draft.attachmentIds ?? []);
    setAttachmentReady(!draft.attachmentIds?.length);
    setPreviewResult(undefined);
    setError(undefined);
  }
  const priorAgentRef = useRef(agentId);
  const applyingProfile = useRef(false);
  const selectedCapability = capabilityByAgent.get(agentId);
  const models = selectedCapability?.models ?? ["default"];
  const permissions = selectedCapability?.permissions ?? ["default"];
  const reasoningOptions = agentReasoningOptions(selectedCapability, model);
  useEffect(() => {
    if (!agentReasoningOptions(selectedCapability, model).includes(reasoning)) setReasoning("default");
  }, [selectedCapability, model, reasoning]);
  const attachmentIds = useMemo(() => attachments.map((image) => image.id), [attachments]);
  const shortcutSelection = { agentId, model, permission, reasoning };
  const shortcutDisabled = running || Boolean(quickActionShortcutUnavailable(shortcutSelection, capabilities));
  const closeShortcut = () => { setShortcutOpen(false); shortcutTriggerRef.current?.focus(); };

  useEffect(() => { requestAnimationFrame(() => promptRef.current?.focus()); }, []);
  useEffect(() => { rememberQuickActionDraft(draftProjectId, prompt); }, [draftProjectId, prompt]);
  // Restores a Project's saved images once each time its draft is loaded; later pastes
  // own the list. The port is read through a ref because callers pass a fresh function
  // on every render: rerunning would restore images a launch already consumed.
  const restoreImageRef = useRef(restoreImage);
  restoreImageRef.current = restoreImage;
  useEffect(() => {
    if (!savedAttachmentIds.length) return;
    let live = true;
    void Promise.allSettled(savedAttachmentIds.map((id) => restoreImageRef.current(id))).then((results) => {
      if (!live) return;
      const restored = results.flatMap((result) => result.status === "fulfilled" ? [result.value] : []);
      const failure = results.find((result): result is PromiseRejectedResult => result.status === "rejected");
      updateAttachments(draftProjectId, restored);
      setAttachmentReady(true);
      if (failure) setError(failure.reason instanceof Error ? failure.reason.message : String(failure.reason));
    });
    return () => { live = false; };
  }, [draftProjectId, savedAttachmentIds]);
  useEffect(() => {
    if (priorAgentRef.current === agentId) return;
    priorAgentRef.current = agentId;
    if (applyingProfile.current) { applyingProfile.current = false; return; }
    const preset = memory.presets[agentId];
    const capability = capabilityByAgent.get(agentId);
    setModel(preset?.model && capability?.models.includes(preset.model) ? preset.model : "default");
    setPermission((current) => capability?.permissions.includes(current)
      ? current
      : preset?.permission && capability?.permissions.includes(preset.permission)
        ? preset.permission
        : defaultAgentPermission(agentId));
    setReasoning(preset?.reasoning && agentReasoningOptions(capability, preset.model).includes(preset.reasoning)
      ? preset.reasoning : "default");
    setPreviewResult(undefined);
  }, [agentId, capabilityByAgent, memory.presets, selectedProfile]);
  useEffect(() => {
    if (!projectId || !prompt || !attachmentReady || profileUnavailable || targetUnavailable) { setPreviewResult(undefined); if (attachmentReady) setError(undefined); return; }
    let live = true;
    const timer = window.setTimeout(() => {
      // A submit owns preview and launch; a successful launch consumes the attachment, so a
      // background preview racing it would report quickActionImageNotFound before close.
      if (submittingRef.current) return;
      void preview(projectId, agentId, model, permission, reasoning, templateRef, prompt, attachmentIds, accountId, taskId, jiraTaskIntake)
        .then((value) => {
          const result = requireQuickActionPreview(value);
          if (live && !submittingRef.current) { setPreviewResult(result); setError(undefined); }
        })
        .catch((cause) => { if (live && !submittingRef.current) { setPreviewResult(undefined); setError(cause instanceof Error ? cause.message : String(cause)); } });
    }, 180);
    return () => { live = false; window.clearTimeout(timer); };
  }, [accountId, agentId, attachmentIds, attachmentReady, jiraTaskIntake, model, permission, preview, profileUnavailable, projectId, prompt, reasoning, selectedProfile?.version, targetUnavailable, taskId, templateRef]);

  const submit = async (event?: FormEvent) => {
    event?.preventDefault();
    if (!projectId || !prompt || !attachmentReady || running || profileUnavailable || targetUnavailable || shortcutOpen) return;
    setRunning(true);
    submittingRef.current = true;
    try {
      const inspected = requireQuickActionPreview(await preview(projectId, agentId, model, permission, reasoning, templateRef, prompt, attachmentIds, accountId, taskId, jiraTaskIntake));
      setPreviewResult(inspected);
      const message = await launch(projectId, agentId, model, permission, reasoning, templateRef, prompt, attachmentIds, inspected.launch_ticket, accountId, taskId, jiraTaskIntake);
      if (message) setError(message); else {
        rememberQuickActionRun(projectId, agentId, { model, permission, reasoning });
        if (templateRef !== FREE_PROMPT_TEMPLATE_REF && (agentId === "claude" || agentId === "codex")) {
          rememberQuickActionProfileSelection(templateRef, { agentId, model, permission, reasoning });
        }
        close();
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      submittingRef.current = false;
      setRunning(false);
    }
  };
  const keyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (event.key === "Escape") { event.preventDefault(); close(); }
    if (matchesQuickActionProjectShortcut(event, platform)) { event.preventDefault(); openQuickActionProjectPicker(projectSelectRef.current); }
    if (event.key === "Enter" && (event.metaKey || event.ctrlKey) && target !== "jira") { event.preventDefault(); setAdvancedOpen((open) => !open); }
  };
  const acceptsDroppedFiles = (event: DragEvent<HTMLTextAreaElement>) => (
    droppedFilePath !== undefined && event.dataTransfer.types.includes("Files")
  );
  // Dropped files are paths on this computer, so they are written into the
  // prompt only for a project on the local daemon, like a terminal drop.
  const dropFiles = (event: DragEvent<HTMLTextAreaElement>) => {
    if (!droppedFilePath || !acceptsDroppedFiles(event)) return;
    event.preventDefault();
    const project = projects.find((candidate) => candidate.id === projectId);
    if (!project || connectionProfileIdOf(project) !== "local") {
      setError("Dropped files can only be added for a project on this computer.");
      return;
    }
    const paths = [...event.dataTransfer.files].map(droppedFilePath).filter((path) => path.length > 0);
    const { text, skipped } = droppedPathsText(paths, dropTargetShell(navigator.userAgent));
    if (skipped > 0) setError(`${skipped} dropped ${skipped === 1 ? "path was" : "paths were"} not added because ${skipped === 1 ? "it" : "they"} cannot be pasted safely.`);
    if (!text) return;
    const field = event.currentTarget;
    const next = insertDroppedText(prompt, field.selectionStart, field.selectionEnd, text);
    setPrompt(next.value);
    requestAnimationFrame(() => { field.focus(); field.setSelectionRange(next.caret, next.caret); });
  };
  const paste = async (event: ClipboardEvent<HTMLTextAreaElement>) => {
    if (event.clipboardData.getData("text/plain")) return;
    if (![...event.clipboardData.items].some((item) => item.kind === "file" && item.type.startsWith("image/"))) return;
    event.preventDefault();
    if (!attachmentReady) return;
    if (attachmentsRef.current.length >= QUICK_ACTION_IMAGE_LIMIT) {
      setError(IMAGE_LIMIT_MESSAGE);
      return;
    }
    const owner = projectId;
    try {
      const staged = await pasteImage(owner);
      // The image was staged for the Project that was showing; a switch meanwhile drops it.
      if (projectIdRef.current !== owner) { await discardImage(staged.id); return; }
      if (attachmentsRef.current.length >= QUICK_ACTION_IMAGE_LIMIT) {
        await discardImage(staged.id);
        setError(IMAGE_LIMIT_MESSAGE);
        return;
      }
      updateAttachments(owner, [...attachmentsRef.current, staged]);
      setPrompt((current) => current || "Inspect the attached image.");
      setError(undefined);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };
  const removeAttachment = async (id: string) => {
    if (!attachmentsRef.current.some((image) => image.id === id)) return;
    updateAttachments(projectId, attachmentsRef.current.filter((image) => image.id !== id));
    await discardImage(id);
  };
  const selectTemplate = (nextTemplateRef: QuickActionParams["templateRef"]) => {
    const profile = profiles.find((candidate) => candidate.id === nextTemplateRef);
    setTemplateRef(nextTemplateRef);
    if (profile) {
      const saved = libraryProfiles.find((entry) => entry.id === profile.id);
      const lastRun = readQuickActionProfileSelection(profile.id);
      const lastRunAgent = lastRun && availableCapabilities.find((capability) => capability.agent_id === lastRun.agentId && profileSupportsCapability(profile, capability));
      const nextAgent = lastRunAgent
        ?? availableCapabilities.find((capability) => capability.agent_id === saved?.default_agent_id && profileSupportsCapability(profile, capability))
        ?? (selectedCapability && profileSupportsCapability(profile, selectedCapability) ? selectedCapability : undefined)
        ?? availableCapabilities.find((capability) => profileSupportsCapability(profile, capability));
      if (nextAgent) {
        const defaults = lastRunAgent && lastRun ? lastRun
          : { model: saved?.default_model, permission: profile.permission, reasoning: saved?.default_reasoning };
        applyingProfile.current = nextAgent.agent_id !== agentId;
        setAgentId(nextAgent.agent_id as AgentId);
        setModel(defaults.model && nextAgent.models.includes(defaults.model) ? defaults.model : "default");
        setPermission(nextAgent.permissions.includes(defaults.permission) ? defaults.permission : "default");
        setReasoning(defaults.reasoning && nextAgent.reasoning.includes(defaults.reasoning) ? defaults.reasoning as Reasoning : "default");
      }
    } else {
      const preset = memory.presets[agentId];
      setPermission(preset?.permission && selectedCapability?.permissions.includes(preset.permission)
        ? preset.permission : defaultAgentPermission(agentId));
    }
    setPreviewResult(undefined);
  };

  return (
    <div className="quick-action-layer" onKeyDown={keyDown}>
      <button className="quick-action-backdrop" type="button" aria-label="Dismiss Quick Action" onClick={close} />
      <form className={`quick-action${advancedOpen ? " advanced-open" : ""}`} role="dialog" aria-modal="true" aria-labelledby="quick-action-title" onSubmit={submit}>
        <header className="quick-action-header">
          <div className="quick-action-kind-slot">
            <AgentProfilePicker profiles={launchableProfiles} entries={libraryProfiles} value={templateRef} select={selectTemplate} manage={manageAgents} />
          </div>
          <div className="quick-action-run-in">
            <span>Run in</span>
            <QuickActionProjectPicker
              projects={projects}
              projectId={projectId}
              select={(next) => { setProjectChosen(true); setProjectId(next); }}
              confirm={confirmProject && !projectChosen}
              platform={platform}
              selectRef={projectSelectRef}
            />
            <code><FolderGlyph />{middleTruncate((target === "worktree" ? worktreeTask?.worktree?.path : undefined) ?? projects.find((project) => project.id === projectId)?.folder_path ?? "")}</code>
          </div>
        </header>
        <div className="quick-action-target">
          <div className="quick-action-segmented">
            <button type="button" className={target === "run" ? "active" : undefined} aria-pressed={target === "run"} onClick={() => setTarget("run")}>Run</button>
            <button type="button" className={target === "worktree" ? "active" : undefined} aria-pressed={target === "worktree"} onClick={() => setTarget("worktree")}>Worktree</button>
            {jiraAvailable && jiraImport ? <button type="button" className={target === "jira" ? "active" : undefined} aria-pressed={target === "jira"} onClick={() => setTarget("jira")}>Jira</button> : null}
          </div>
          {target === "worktree" ? worktreeTasks.length > 0
            ? <select className="quick-action-worktree" aria-label="Task worktree" value={worktreeTask?.id ?? ""} disabled={running} onChange={(event) => setSelectedTaskId(event.target.value)}>
              {worktreeTasks.map((task) => <option key={task.id} value={task.id}>{task.title}{task.branch ? ` · ${task.branch.name}` : ""}</option>)}
            </select>
            : <span className="quick-action-worktree-empty" role="status">{projectTasks ? "No Task worktree in this Project" : "Loading Task worktrees…"}</span> : null}
          {shortcutCreated ? <span className="shortcut-created" role="status">Shortcut created</span> : null}
          {createShortcut && target !== "jira" ? <button ref={shortcutTriggerRef} className="create-shortcut" type="button" disabled={shortcutDisabled} aria-expanded={shortcutOpen} onClick={() => { setShortcutCreated(false); setShortcutOpen((open) => !open); }}><Icon name="star" />Create shortcut</button> : null}
        </div>
        {target === "jira" && jiraImport ? <QuickActionJiraImport
          key={projectId}
          projectId={projectId}
          actions={jiraImport.actions}
          agentCapabilities={capabilities}
          workflows={jiraImport.workflows}
          imported={(taskId) => { close(); jiraImport.openTask(taskId); }}
        /> : <>
        <main className="quick-action-body">
          <label htmlFor="quick-action-prompt">{selectedProfile ? "Scope / task" : "Prompt"}</label>
          <textarea ref={promptRef} id="quick-action-prompt" value={prompt} onChange={(event) => setPrompt(event.target.value)} onPaste={(event) => { void paste(event); }} onDragOver={(event) => { if (acceptsDroppedFiles(event)) { event.preventDefault(); event.dataTransfer.dropEffect = "copy"; } }} onDrop={dropFiles} onKeyDown={(event) => { if (event.key === "Enter" && !event.shiftKey && !event.metaKey && !event.ctrlKey) { event.preventDefault(); void submit(); } }} placeholder={selectedProfile?.description ?? "What would you like to run? Paste an image with ⌘V."} spellCheck={false} />
          {attachments.length ? <div className="quick-action-attachments">
            {attachments.map((image, index) => <div key={image.id} className="quick-action-attachment">
              <img src={image.previewDataUrl} alt={`Pasted Quick Action attachment ${index + 1}`} />
              <span><strong>Image {index + 1}</strong><small>{image.width}×{image.height} · {formatBytes(image.byteLength)}</small></span>
              <button type="button" aria-label={`Remove pasted image ${index + 1}`} onClick={() => { void removeAttachment(image.id); }}>×</button>
            </div>)}
          </div> : null}
        </main>
        <div className="quick-action-options">
          <label className="agent"><span>PROVIDER</span><em aria-hidden="true">{agentId}</em><select aria-label="Provider" value={agentId} onChange={(event) => setAgentId(event.target.value as AgentId)}>{availableAgents.map((agent) => <option key={agent} value={agent}>{agent}</option>)}</select></label>
          <label className={permission === "bypassPermissions" ? "danger" : permission === "plan" ? "plan" : permission === "acceptEdits" ? "accept" : undefined}><span>PERM</span><em aria-hidden="true">{permissionLabel(agentId, permission)}</em><select aria-label="Permission" value={permission} onChange={(event) => setPermission(event.target.value as Permission)}>{permissions.map((value) => <option key={value} value={value}>{permissionLabel(agentId, value as Permission)}</option>)}</select></label>
          <label><span>MODEL</span><em aria-hidden="true">{modelLabel(agentId, model)}</em><select aria-label="Model" value={model} onChange={(event) => setModel(event.target.value)}>{models.map((value) => <option key={value} value={value}>{modelLabel(agentId, value)}</option>)}</select></label>
          <label><span>REASON</span><em aria-hidden="true">{reasoning}</em><select aria-label="Reasoning" value={reasoning} onChange={(event) => setReasoning(event.target.value as Reasoning)}>{reasoningOptions.map((value) => <option key={value} value={value}>{value}</option>)}</select></label>
          {jiraTaskOffered ? <div className="quick-action-jira-task">
            <label>
              <input type="checkbox" checked={jiraTaskRequested} disabled={running} onChange={(event) => setJiraTaskRequested(event.target.checked)} />
              Create Jira issue and task
            </label>
            <span className="quick-action-help" tabIndex={0} role="img" aria-label="What Create Jira issue and task does" aria-describedby="quick-action-jira-task-help">?</span>
            <span id="quick-action-jira-task-help" role="tooltip">The agent first works out the request, finds the Jira project and epic with its own Jira tools, and proposes an issue. You review, edit, or send feedback on the proposal. When you approve, TermLoop creates the Jira issue and a linked Task, then moves the agent into the Task worktree to start the work.</span>
          </div> : null}
        </div>
        {loadAccounts && ['codex', 'claude'].includes(agentId) ? <div className="quick-action-account">
          <label htmlFor="quick-action-account">Account</label>
          <select id="quick-action-account" value={accountId ?? ""} disabled={running} onChange={(event) => setSelectedAccount(event.target.value ? { projectId, agentId, accountId: event.target.value } : undefined)}>
            <option value="">Server default</option>
            {accounts.map((account) => <option key={account.accountId} value={account.accountId}>{account.name}{account.isDefault ? " · Server default" : ""}</option>)}
          </select><small>Manage accounts in Settings → Servers</small>
          {accountError ? <p role="status">Accounts could not be loaded. You can still run with {accountId ? "the selected account" : "the server default"}. <button type="button" aria-label="Retry loading accounts" onClick={() => setAccountReload((value) => value + 1)}>Retry</button></p> : null}
        </div> : null}
        {shortcutOpen && createShortcut ? <QuickActionShortcutEditor
          selection={shortcutSelection}
          disabled={shortcutDisabled}
          save={(draft) => { createShortcut(draft); setShortcutCreated(true); }}
          close={closeShortcut}
        /> : null}
        <button className="quick-action-advanced-row" type="button" onClick={() => setAdvancedOpen((open) => !open)} aria-expanded={advancedOpen}><span aria-hidden="true"><PuzzleGlyph /></span><strong>Advanced {attachments.length}</strong><small>· project</small><i /> <em>{attachments.length ? `${attachments.length} image attachment${attachments.length === 1 ? "" : "s"} ·` : "No project rules ·"}</em><b>Advanced</b></button>
        {advancedOpen || error || profileUnavailable ? <section className="quick-action-preview">
          {profileUnavailable ? <p role="alert">This agent is unavailable on the current connection. Choose another agent or Free prompt.</p> : error ? <QuickActionError error={error} openAgentAccounts={openAgentAccounts} /> : <>
            <nav className="quick-action-inspector-tabs" aria-label="Launch inspector views">
              <button type="button" className={inspectorTab === "preview" ? "active" : undefined} onClick={() => setInspectorTab("preview")}>Preview</button>
              <button type="button" className={inspectorTab === "raw" ? "active" : undefined} onClick={() => setInspectorTab("raw")}>Raw</button>
              {previewResult ? <code>{previewResult.manifest.digest.slice(0, 19)}…</code> : null}
            </nav>
            {previewResult
              ? inspectorTab === "preview" ? <LaunchPreview result={previewResult} /> : <LaunchRaw result={previewResult} />
              : <pre>Enter a prompt to inspect the exact launch manifest.</pre>}
          </>}
        </section> : null}
        </>}
        <footer><strong>termloop</strong>{running ? <em>launching…</em> : null}{target === "jira" ? null : <><span><kbd>↵</kbd> run</span><span><kbd>⌘↵</kbd> advanced</span></>}<span><kbd>esc</kbd> dismiss</span></footer>
      </form>
    </div>
  );
}

/** Each provider's CLI command is named after its agent id. */
const AGENT_CLI_NAMES: Record<string, string> = { claude: "Claude Code", codex: "Codex CLI", gemini: "Gemini CLI", opencode: "OpenCode" };

/** Settings → Agent accounts installs only these providers' official CLIs. */
const ACCOUNT_INSTALLABLE_AGENTS = new Set(["claude", "codex"]);

function QuickActionError({ error, openAgentAccounts }: { error: string; openAgentAccounts?: (() => void) | undefined }) {
  const cli = agentCliProblem(error);
  if (!cli) {
    return <div className="quick-action-error" role="alert"><p>{launchErrorMessage(error)}</p></div>;
  }
  return <AgentCliProblemNotice problem={cli} openAgentAccounts={openAgentAccounts} />;
}

function AgentCliProblemNotice({ problem, openAgentAccounts }: { problem: AgentCliProblem; openAgentAccounts?: (() => void) | undefined }) {
  const command = problem.agentId;
  const name = AGENT_CLI_NAMES[command] ?? command;
  const installable = ACCOUNT_INSTALLABLE_AGENTS.has(problem.agentId);
  const missing = problem.problem === "missing";
  return <div className="quick-action-error" role="alert">
    <strong>{missing ? `${name} isn’t installed` : `${name} can’t be started`}</strong>
    <p>
      {missing
        ? <>TermLoop couldn’t find the <code>{command}</code> command on the computer this Project runs on. </>
        : <>TermLoop found the <code>{command}</code> command but couldn’t launch it. </>}
      {installable
        ? missing ? "Install it from Agent accounts, then run again." : "Reinstall it from Agent accounts, then run again."
        : missing ? "Install it, then run again." : "Reinstall it, then run again."}
    </p>
    {installable && openAgentAccounts
      ? <button type="button" onClick={openAgentAccounts}>{missing ? `Install ${name}` : `Reinstall ${name}`}…</button>
      : null}
  </div>;
}

function formatBytes(bytes: number): string {
  return bytes < 1024 * 1024 ? `${Math.max(1, Math.round(bytes / 1024))} KB` : `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function LaunchPreview({ result }: { result: QuickActionPreviewResult }) {
  const manifest = result.manifest;
  return <div className="launch-inspector-grid">
    <InspectorBlock title="Launch settings"><dl>
      <dt>Agent</dt><dd>{manifest.target.agent_id}</dd>{manifest.target.account_name ? <><dt>Account</dt><dd>{manifest.target.account_name}</dd></> : null}<dt>Model</dt><dd>{manifest.target.model}</dd>
      <dt>Permission</dt><dd>{manifest.target.permission}</dd><dt>Reasoning</dt><dd>{manifest.target.reasoning}</dd>
      <dt>Directory</dt><dd>{manifest.target.cwd}</dd><dt>Conversation</dt><dd>{manifest.target.conversation}</dd>
    </dl></InspectorBlock>
    <InspectorBlock title="Provenance"><dl>
      <dt>Template</dt><dd>{manifest.provenance.template_ref}@{manifest.provenance.template_version}</dd>
      <dt>Delivery</dt><dd>{manifest.transport.kind}</dd><dt>Bytes</dt><dd>{manifest.transport.byte_length}</dd>
    </dl></InspectorBlock>
    <InspectorBlock title={`Sent content · ${manifest.content_parts.length}`} wide>{manifest.content_parts.length
      ? manifest.content_parts.map((part) => <article key={part.id}><header><strong>{part.kind}</strong><span>{part.source} · {part.delivery} · {part.byte_length} bytes</span></header><pre>{part.content}</pre></article>)
      : <p>No TermLoop-authored message or system instruction is delivered.</p>}</InspectorBlock>
    <InspectorBlock title={`Arguments · ${manifest.arguments.length}`}>{manifest.arguments.length
      ? <ol>{manifest.arguments.map((argument) => <li key={argument.position}><code>{argument.display}</code><small>{argument.classification} · {argument.purpose}</small></li>)}</ol>
      : <p>No agent arguments.</p>}</InspectorBlock>
    <InspectorBlock title={`Environment · ${manifest.environment.length}`}><ul>{manifest.environment.map((entry) => <li key={entry.key}><code>{entry.key}={entry.display_value}</code><small>{entry.classification} · {entry.source} · {entry.purpose}</small></li>)}</ul></InspectorBlock>
    <InspectorBlock title="Provider visibility" wide><ul>{manifest.limitations.map((limitation) => <li key={limitation.kind}><strong>{limitation.kind}</strong><span>{limitation.description}</span></li>)}</ul></InspectorBlock>
  </div>;
}

function LaunchRaw({ result }: { result: QuickActionPreviewResult }) {
  const manifest = result.manifest;
  const command = [manifest.target.executable, ...manifest.arguments.map((argument) => argument.display)].join(" ");
  return <div className="launch-inspector-raw">
    <InspectorBlock title="Full command" wide><pre>{command}</pre></InspectorBlock>
    <InspectorBlock title="Environment" wide><pre>{manifest.environment.map((entry) => `${entry.key}=${entry.display_value}`).join("\n") || "(none)"}</pre></InspectorBlock>
    <InspectorBlock title="Generated files" wide><pre>{manifest.generated_files.length ? manifest.generated_files.map((file) => `${file.purpose} · ${file.delivery}\n${file.content}`).join("\n\n") : "(none)"}</pre></InspectorBlock>
    <InspectorBlock title="Initial terminal input (escaped)" wide><pre>{manifest.transport.delivered_content ? JSON.stringify(manifest.transport.delivered_content) : "(none)"}</pre></InspectorBlock>
  </div>;
}

function InspectorBlock({ title, wide, children }: { title: string; wide?: boolean; children: ReactNode }) {
  return <section className={wide ? "wide" : undefined}><h3>{title}</h3>{children}</section>;
}
