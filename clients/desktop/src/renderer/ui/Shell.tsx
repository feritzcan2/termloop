import { FileEditorOverlay } from "./FileEditorOverlay.js";
import { useOverlayLeaseCount } from "./overlay-lease.js";
import { FilesSidebar, FilesSidebarResizeHandle } from "./FilesSidebar.js";
import { RightActivityBar, rightSidebarLabel } from "./RightActivityBar.js";
import { SourceControlSidebar } from "./SourceControlSidebar.js";
import { readSourceControlAutoPull, writeSourceControlAutoPull } from "../source-control-auto-pull-preference.js";
import { PullRequestsSidebar } from "./PullRequestsSidebar.js";
import { useSourceControl } from "./use-source-control.js";
import type { SourceControlApi, SourceControlSubject } from "../source-control-status.js";
import { useFileBrowser } from "./use-file-browser.js";
import { useFileEditor } from "./use-file-editor.js";
import { useSidebarResizeDrag } from "./use-sidebar-resize-drag.js";
import type { WorkspaceFilesParams, WorkspaceDirectoryResult, WorkspaceFileReadResult, WorkspaceFileSearchParams, WorkspaceFileSearchResult, WorkspaceFileWriteParams, WorkspaceFileWriteResult } from "@termloop/contract/current";
import type { SshSetupActions } from "../../ssh-setup-types.js";
import type { AgentAccountDto } from "@termloop/contract/current";
import type { AgentConnectionActions } from "./AgentConnectionsPanel.js";
import { AgentAccountSwitcher } from "./AgentAccountSwitcher.js";
import { TerminalStatus } from "./TerminalStatus.js";
import type { TerminalPresentationPort } from "../terminal-presentation.js";
import type { AgentLibraryController } from "../agent-library.js";
import { AgentsRail } from "./AgentsRail.js";
import { AgentProfilePanel } from "./AgentProfilePanel.js";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ComponentProps, type CSSProperties, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";
import { useDroppable } from "@dnd-kit/core";
import { MAX_LAYOUT_PANES, panes, type AgentGroupLayout, type AgentPinAnchor, type AgentPinEdge, type AgentPinsLayout, type LayoutNode, type ProjectLayout, type SplitDirection, type SplitNode, type SplitPlacement } from "../../layout/model.js";
import type { AgentStatus, BranchCommitSummary, ConnectionState, GitHostProjection, Project, ProjectWorktreeSummary, RunConfiguration, RunRuntime, Session, Task, TaskDeleteWorktreeResult, TaskDeleteWorktreeReview, WorkflowConfiguration, WorkflowExecution } from "../model.js";
import { agentName, basename, isLiveSession, sessionDismissCommand, sessionIsImprover, sessionKeepsTerminalSurface, sessionLabel, sessionResumeActionLabel, taskJiraIssueKey } from "../model.js";
import { newestPullRequests, taskCardTitle } from "../task-card-copy.js";
import { agentActivityPriority, sessionState } from "../session-presentation.js";
import { DoubleShiftDetector, keyboardPlatform, matchesShellShortcut, shortcutLabel, nativeProjectShortcutIndex, nativeShellCommandId, projectShortcutIndex, projectShortcutLabel, shellShortcutsBlocked, showsWindowDragRegion, type ShellCommand, type ShellShortcutId } from "../command-surface.js";
import { Icon } from "./Icon.js";
import { SidebarFooterHoverCard } from "./SidebarFooterHoverCard.js";
import { ProjectCheckoutHeader } from "./ProjectCheckoutHeader.js";
import { ProjectSourceRefreshButton } from "./ProjectSourceRefreshButton.js";
import { SessionRail } from "./SessionRail.js";
import { ForkingSessionsContext, MuteWaitingContext, SessionContextMenu, type SessionAgentActions, type SessionMenuState, type SessionRunDevServer } from "./SessionRow.js";
import { TaskRail, askToHelpersForSources, taskAgentToOpen, taskAttachedSessionIds, taskSessions, withoutPlaybookEvaluators } from "./TaskRail.js";
import { TaskDetailPanel } from "./TaskDetailPanel.js";
import { OverlayPortal } from "./OverlayPortal.js";
import { DEV_SERVER_SEED, RunEditorDialog } from "./TaskRuns.js";
import type { RunImprovement } from "./TaskRuns.js";
import { useArchivedTasks } from "./ArchivedRail.js";
import { useDeletedSessions } from "./DeletedRail.js";
import { ChangesOverlay, type ChangesSubject } from "./ChangesOverlay.js";
import { taskReviewAgentSessions } from "../changes-review.js";
import type { AgentCapabilityDto, AgentProfileDto, AssistantPromptImproverTarget, GitHostPullRequestChangeListResult, GitHostPullRequestDiffResult, GitHostPullRequestIdentityDto, KeepAwakeSetParams, KeepAwakeStatusResult, McpToolDescriptionResetParams, McpToolDescriptionUpdateParams, McpToolSettingsResult, PlaybookRuntimeResult, ProjectLocalBranchListResult, ProjectWorktreeChangeListResult, ProjectWorktreeDiffResult, ProjectWorktreePreImageResult, QuickActionParams, QuickActionPreviewResult, RunConfigurationCreateParams, RunConfigurationDto, RunConfigurationImproverTarget, RunConfigurationUpdateParams, SessionRelocationPreviewDto, SettingsImproverTarget, TaskBranchCommitChangeListResult, TaskBranchCommitDiffResult, TaskBranchCommitListResult, TaskBranchCommitPreImageResult, TaskProvisionWorktreeParams, TaskRepairWorktreeParams, TaskWorktreeChangeListResult, TaskWorktreeCleanupPreviewDto, TaskWorktreeDiffResult, TaskWorktreePreImageResult, TaskWorktreeRepairPreviewDto, VoiceCredentialsSetParams, VoiceSettingsResult, WorkflowConfigurationCreateParams, WorkflowConfigurationDto, WorkflowConfigurationUpdateParams } from "@termloop/contract/current";
import type { DeletedSessionDto, SessionHistoryPreviewResult } from "@termloop/contract/current";
import type { ChangesOpenSource } from "../change-source.js";
import { CommandPalette, KeyboardShortcutsDialog } from "./CommandPalette.js";
import { selectedAgentForkCommand } from "./session-fork-command.js";
import { QuickActionComposer } from "./QuickActionComposer.js";
import { readProviderShortcuts, readQuickActionShortcuts, removeQuickActionShortcut, saveProviderShortcut, saveQuickActionShortcut, updateQuickActionShortcut, type QuickActionShortcut, type QuickActionShortcutSelection } from "../quick-action-shortcuts.js";
import { AgentShortcutSettings } from "./AgentShortcutSettings.js";
import { AgentSetupDialog } from "./AgentSetupDialog.js";
import type { QuickActionImageHandle } from "../../quick-action-image.js";
import { useSettingsLibrary } from "./settings-library.js";
import { StageEditorPlaceholder } from "./StageEditorPlaceholder.js";
import { defaultAgentPermission, readQuickActionPreset, type QuickActionAgentSelection } from "../quick-action-memory.js";
import { McpToolPanel } from "./McpToolPanel.js";
import { PromptPanel } from "./PromptPanel.js";
import { SkillEditorPanel } from "./SkillEditorPanel.js";
import { SkillsRail, type RemoteSkillComputer } from "./SkillsRail.js";
import { ContextBankEditorPanel } from "./ContextBankEditorPanel.js";
import { ContextBankRail } from "./ContextBankRail.js";
import { KeepAwakePanel, type KeepAwakeActions } from "./KeepAwakePanel.js";
import type { IntegrationActions } from "./IntegrationsSettings.js";
import type { AgentForkSettingsActions } from "./AgentForkSettings.js";
import { computerScopeName, hasRemoteComputers } from "../settings-scope.js";
import { LibraryScopeHeader } from "./LibraryScopeHeader.js";
import type { McpSettingsMutationResult } from "../mcp-settings.js";
import { AssistantRail, isAssistantSession, type AssistantSelection } from "./AssistantRail.js";
import { StewardPanel, type StewardPanelProps } from "./StewardPanel.js";
import { promptImprovementActionLabel } from "./PromptImprovement.js";
import { StewardPetHost } from "./StewardPetHost.js";
import { SessionRelocationDialog } from "./SessionRelocationDialog.js";
import { JiraTaskProposalCards, jiraTaskWorktreeParams, type JiraTaskProposalActions } from "./JiraTaskProposalCards.js";
import { SessionProjectRelocationDialog } from "./SessionProjectRelocationDialog.js";
import { ProviderHistoryRepairDialog } from "./ProviderHistoryRepairDialog.js";
import { WorkflowCloseDialog, type WorkflowCloseTarget } from "./WorkflowCloseDialog.js";
import { SidebarSessionDndProvider, isProjectRelocationDragCandidate, isTaskRelocationDragCandidate, useOptionalSidebarSessionDnd } from "./SidebarSessionDnd.js";
import { ActiveAgentRail, type ActiveAgentTaskIdentity } from "./ActiveAgentRail.js";
import { AllProjectsRail, agentsWaitingInOtherProjects, allProjectsAgentCounts } from "./AllProjectsRail.js";
import { AllProjectsMenuItem, AllProjectsTriggerCopy, allProjectsScopeSummary } from "./AllProjectsScope.js";
import { activeAgentWorkflows, workflowAgentGroups, workflowAgentLabels } from "./active-agent-workflows.js";
import { HistoryRail } from "./HistoryRail.js";
import { playbookBuilderSession } from "../prompt-improver-session-link.js";
import { WorkspaceViewSwitch } from "./WorkspaceViewSwitch.js";
import { WorkspaceRailCache } from "./WorkspaceRailCache.js";
import { SidebarShortcutTips } from "./SidebarShortcutTips.js";
import type { GhosttyShellShortcut } from "../../ghostty-shell-shortcut.js";
import { persistActiveAgentFavoriteToggle, readActiveAgentFavorites } from "../active-agent-favorites.js";
import { arrangeProjects, moveProject, moveProjectBy, readProjectOrder, writeProjectOrder, type ProjectOrder } from "../project-order-memory.js";
import { ProjectMenuList } from "./ProjectMenuList.js";
import { readActiveAgentActivityMemory, updateAllProjectsActivityMemory, writeActiveAgentActivityMemory } from "../active-agent-activity-memory.js";
import { readWorkspaceViewMemory, rememberWorkspaceView, workspaceViewForProject } from "../workspace-view-memory.js";
import {
  allProjectsViewAfterProjectChange,
  readAllProjectsViewMemory,
  sidebarViewFor,
  setAllProjectsGrouping,
  toggleAllProjectsGroup,
  toggleAllProjectsSection,
  writeAllProjectsViewMemory,
  type AllProjectsViewMemory,
  type SidebarView,
} from "../all-projects-view-memory.js";
import { SessionTabStrip } from "./SessionTabStrip.js";
import { TaskSourcesPanel, type TaskSourceActions } from "./TaskSourcesPanel.js";
import { WorkflowEditorPanel, type WorkflowEditorDraft } from "./WorkflowEditorPanel.js";
import { workflowCreatorSession, workflowCreatorUnavailableReason, type WorkflowCreatorActions, type WorkflowCreatorTarget } from "./WorkflowCreator.js";
import { WorkflowLaunchers } from "./TaskWorkflows.js";
import type { TaskCreateOutcome } from "./task-dialogs/task-editor.js";
import type { ErrorLogEntry } from "../state/projection-store.js";
import type { SessionHistoryListResult } from "@termloop/contract/current";
import { ErrorLogPanel } from "./ErrorLogPanel.js";
import type { MobileAccessPairingResult } from "../mobile-access.js";
import { SettingsDialog, type SettingsPage } from "./SettingsDialog.js";
import { UpdateNotice, type AppUpdateControls } from "./AppUpdate.js";
import type { NotificationPreferences } from "../../notification-preferences.js";
import type { LaunchAtLoginActions } from "./StartupSettings.js";
import type { TelemetryActions } from "./DiagnosticsSettings.js";
import type {
  ConnectionProfileConnectInput,
  ConnectionProfileConnectResult,
  ConnectionProfileSummary,
  ConnectionSourceSummary,
  RemoteHostStatus,
  RemoteHostTransport,
  TailscaleServerDiscovery,
} from "../../connection-profile-types.js";
import { ProjectDialog, ProjectDetailsDialog } from "./project-dialogs/project-dialogs.js";
import { DeleteProjectDialog } from "./project-dialogs/delete-project-dialog.js";
import { BackgroundSessionRelocation, type BackgroundSessionRelocationIntent } from "../background-session-relocation.js";
import { usePendingTaskAgentStarts } from "../pending-task-agent-start.js";
import { connectionStatusSuffix, isVersionMismatchMessage } from "../connection-source-status.js";
import {
  appearancePreference,
  setAppearancePreference,
  subscribeAppearancePreference,
} from "../appearance-theme.js";
import type { FolderPickerActions } from "./project-dialogs/folder-picker.js";
import brandMarkIcon from "../../assets/termloop-brand-mark.png";
import { connectionProfileIdOf } from "../../connection-scope.js";
import {
  SIDEBAR_MIN_WIDTH,
  clampSidebarWidth,
  clearSidebarWidth,
  readSidebarWidth,
  sidebarMaximumWidth,
  writeSidebarWidth,
} from "../sidebar-width.js";
import {
  FILES_SIDEBAR_DEFAULT_WIDTH,
  clampFilesSidebarWidth,
  filesSidebarMaximumWidth,
  readFilesSidebarPreference,
  writeFilesSidebarPreference,
  type FilesSidebarPreference,
  type RightSidebarView,
} from "../files-sidebar-preference.js";

type AssistantActions = Pick<StewardPanelProps,
  | "getConfiguration" | "setConfiguration" | "listTranscript" | "appendMessage"
  | "respondToProposal" | "acceptSuggestion" | "clearTranscript"
  | "listRoutines" | "createRoutine" | "updateRoutine" | "updateRoutineContext" | "deleteRoutine"
  | "listRoutineRuntime" | "runRoutineNow" | "getPlaybook" | "getPlaybookRuntime" | "getEvaluationHistory"
  | "promptImprovement"
> & Pick<ComponentProps<typeof AssistantRail>, "updatePlaybook" | "setPlaybookTaskPosition"> & {
  deleteConfiguration(expectedRevision: number): Promise<import("@termloop/contract/current").StewardConfigurationDeleteResult>;
  getPresence(): ReturnType<StewardPanelProps["getConfiguration"]>;
  restartSteward(): Promise<string | null>;
  getTaskTimeline(taskId: string): Promise<import("@termloop/contract/current").PlaybookTaskTimelineResult>;
};

type ImproverSetup =
  | { kind: "workflowCreator"; projectId: string; scopeKey: string; target: WorkflowCreatorTarget }
  | { kind: "agentCreator"; projectId: string }
  | { kind: "prompt"; projectId: string; target: AssistantPromptImproverTarget }
  | { kind: "run"; projectId: string; target: RunConfigurationImproverTarget }
  | { kind: "settings"; projectId: string; target: SettingsImproverTarget; subject: string };

function improverSetupTitle(setup: ImproverSetup): string {
  if (setup.kind === "workflowCreator") return "Workflow Creator settings";
  if (setup.kind === "agentCreator") return "Agent Creator settings";
  if (setup.kind === "run") return "Improve run with agent";
  if (setup.kind === "settings") return `Improve ${setup.subject} with agent`;
  return promptImprovementActionLabel(setup.target.surface);
}

function matchesInteractiveAgentProvider(session: Session): boolean {
  return typeof session.process.agent_id === "string"
    && session.process.agent_id.length <= 64
    && /^[a-z](?:[a-z0-9]|-[a-z0-9])*$/u.test(session.process.agent_id);
}

export type ShellProps = {
  listWorkspaceDirectory(params: WorkspaceFilesParams): Promise<WorkspaceDirectoryResult>;
  readWorkspaceFile(params: WorkspaceFilesParams): Promise<WorkspaceFileReadResult>;
  searchWorkspaceFiles(params: WorkspaceFileSearchParams): Promise<WorkspaceFileSearchResult>;
  writeWorkspaceFile(params: WorkspaceFileWriteParams): Promise<WorkspaceFileWriteResult>;
  projects: readonly Project[];
  projectTasks: readonly Task[];
  gitHostProjections: readonly GitHostProjection[];
  branchCommitSummaries: readonly BranchCommitSummary[];
  runConfigurations: readonly RunConfiguration[];
  workflowConfigurations: readonly WorkflowConfiguration[];
  workflowExecutions: readonly WorkflowExecution[];
  workflowStateRevision: number;
  runRuntimes: readonly RunRuntime[];
  runStateRevision: number;
  playbookRuntime: PlaybookRuntimeResult | null;
  projectSessions: readonly Session[];
  /// Every Session of every Project, for the cross-Project agent view. Absent
  /// hosts simply have no such view.
  allSessions?: readonly Session[] | undefined;
  projectWorktreeSummary?: ProjectWorktreeSummary | undefined;
  selectedProject: Project | undefined;
  selectedSession: Session | undefined;
  layout: ProjectLayout | undefined;
  visibleSessionIds: ReadonlySet<string>;
  reviewReadySessionIds: ReadonlySet<string>;
  deletingTaskIds: ReadonlySet<string>;
  agentStatuses: readonly AgentStatus[];
  agentCapabilities: readonly AgentCapabilityDto[];
  agentProfiles: readonly AgentProfileDto[];
  agentLibrary?: AgentLibraryController;
  startAgentCreator?(selection?: QuickActionAgentSelection, options?: { fresh?: boolean }): Promise<string | undefined>;
  workflowCreator?: WorkflowCreatorActions;
  connection: ConnectionState;
  connectionMessage: string | undefined;
  reconnectSource(profileId: string): Promise<void>;
  isPackaged: boolean;
  appUpdate?: AppUpdateControls | undefined;
  errorLog: readonly ErrorLogEntry[];
  clearErrorLog(): void;
  prepareMobileAccess(): Promise<MobileAccessPairingResult>;
  prepareRemoteMobileAccess?(profileId: string): Promise<MobileAccessPairingResult>;
  loadVoiceSettings(): Promise<VoiceSettingsResult>;
  saveVoiceCredentials(params: VoiceCredentialsSetParams): Promise<VoiceSettingsResult>;
  loadNotificationPreferences(): Promise<NotificationPreferences>;
  saveNotificationPreferences(preferences: NotificationPreferences): Promise<NotificationPreferences>;
  /** This app's own login item. Absent hosts simply omit the Startup page. */
  launchAtLogin?: LaunchAtLoginActions | undefined;
  /** This app's usage and error reporting. Absent hosts simply omit the Diagnostics page. */
  telemetry?: TelemetryActions | undefined;
  agentConnections?: AgentConnectionActions;
  /** Every Session of the selected computer, for moving running Agents to a new account. */
  computerSessions?: readonly Session[];
  switchAgentSessionAccount?(sessionId: string, accountId: string): Promise<string | undefined>;
  connectionProfiles: readonly ConnectionProfileSummary[];
  computerKeepAwake: KeepAwakeActions;
  integrationActions?: IntegrationActions | undefined;
  agentForkSettingsActions?: AgentForkSettingsActions | undefined;
  listConnectionProfiles(): Promise<ConnectionProfileSummary[]>;
  connectConnectionProfile(input: ConnectionProfileConnectInput): Promise<ConnectionProfileConnectResult>;
  sshSetup?: SshSetupActions;
  setConnectionProfileEnabled(profileId: string, enabled: boolean): Promise<ConnectionProfileSummary[]>;
  removeConnectionProfile(profileId: string): Promise<ConnectionProfileSummary[]>;
  subscribeConnectionStatus(listener: (summary: ConnectionSourceSummary) => void): () => void;
  discoverTailscaleServers(): Promise<TailscaleServerDiscovery>;
  remoteHostStatus(): Promise<RemoteHostStatus>;
  enableRemoteHost(transport: RemoteHostTransport): Promise<RemoteHostStatus>;
  disableRemoteHost(): Promise<RemoteHostStatus>;
  loadMcpToolSettings(): Promise<McpToolSettingsResult>;
  updateMcpToolDescription(params: McpToolDescriptionUpdateParams): Promise<McpSettingsMutationResult>;
  resetMcpToolDescription(params: McpToolDescriptionResetParams): Promise<McpSettingsMutationResult>;
  loadPromptAssets(): Promise<import("../prompt-settings.js").PromptAsset[]>;
  updatePromptAsset(id: string, body: string): Promise<import("../prompt-settings.js").PromptAsset[]>;
  resetPromptAsset(id: string): Promise<import("../prompt-settings.js").PromptAsset[]>;
  /// True only once the selected Project's checkout is known to have a
  /// GitHub or Azure DevOps remote.
  pullRequestsAvailable: boolean;
  loadRepositoryPullRequests(
    projectId: string,
    filter: import("@termloop/contract/current").GitHostRepositoryPullRequestFilter,
  ): Promise<import("@termloop/contract/current").GitHostRepositoryPullRequestListResult>;
  loadSkillCatalog(): Promise<import("@termloop/contract/current").SkillCatalogResult>;
  setSkillDeployment(
    skillId: string,
    agent: "claude" | "codex",
    deployed: boolean,
  ): Promise<import("@termloop/contract/current").SkillCatalogResult>;
  listRemoteSkillComputers(): Promise<RemoteSkillComputer[]>;
  loadRemoteSkillCatalog(profileId: string): Promise<import("@termloop/contract/current").SkillCatalogResult>;
  createRemoteSkill(
    profileId: string,
    sourceSkillId: string,
  ): Promise<import("@termloop/contract/current").SkillCatalogResult>;
  loadSkillDefinition(skillId: string): Promise<import("@termloop/contract/current").SkillDefinitionDto>;
  saveSkillDefinition(
    skillId: string,
    expectedContentSha256: string,
    content: string,
  ): Promise<import("@termloop/contract/current").SkillDefinitionDto>;
  loadContextBankCatalog(): Promise<import("@termloop/contract/current").ContextBankCatalogResult>;
  loadContextBankFile(fileId: string): Promise<import("@termloop/contract/current").ContextBankFileDto>;
  saveContextBankFile(
    fileId: string,
    expectedContentSha256: string,
    content: string,
  ): Promise<import("@termloop/contract/current").ContextBankFileDto>;
  resolveContextBankSiblingConflict(
    conflictId: string,
    sourceFileId: string,
  ): Promise<import("@termloop/contract/current").ContextBankCatalogResult>;
  loadKeepAwake(): Promise<KeepAwakeStatusResult>;
  setKeepAwake(params: KeepAwakeSetParams): Promise<KeepAwakeStatusResult>;
  keepAwakeRefreshToken: number;
  assistantActions: AssistantActions;
  assistantRefreshToken: number;
  taskSourceActions: TaskSourceActions;
  taskSourceRefreshToken: number;
  projectDialogOpen: boolean;
  selectProject(projectId: string): void;
  selectSession(sessionId: string): void;
  navigateSession(sessionId: string): void;
  /// Opens a Session in its own Project, selecting that Project first.
  openSessionInProject?: ((sessionId: string) => void) | undefined;
  openProjectDialog(): void;
  closeProjectDialog(): void;
  defaultProjectsRoot(profileId: string): Promise<{ path: string }>;
  browseDirectory(profileId: string, path: string): ReturnType<FolderPickerActions["browse"]>;
  createProject(profileId: string, name: string, folderPath: string): Promise<void>;
  pickLocalFolder(defaultPath?: string): Promise<string | null>;
  updateProject(projectId: string, name: string, folderPath: string): Promise<string | undefined>;
  deleteProject(projectId: string): Promise<string | undefined>;
  createTask(title: string, brief: string | null): Promise<TaskCreateOutcome>;
  updateTask(taskId: string, title: string, brief: string | null): Promise<string | undefined>;
  updateTaskDeveloperNotes(
    taskId: string,
    expectedDeveloperNotes: readonly import("@termloop/contract/current").TaskDeveloperNoteDto[],
    developerNotes: readonly import("@termloop/contract/current").TaskDeveloperNoteDto[],
  ): Promise<string | undefined>;
  bindTaskBranch(taskId: string, repositoryPath: string, branchName: string): Promise<string | undefined>;
  listProjectLocalBranches(projectId: string): Promise<ProjectLocalBranchListResult>;
  provisionTaskWorktree(params: TaskProvisionWorktreeParams): Promise<string | undefined>;
  dismissTaskWorktreeProvisioning(taskId: string, operationId: string): Promise<string | undefined>;
  revealTaskWorktree(projectId: string, taskId: string): Promise<void>;
  openTaskWorktreeFile(projectId: string, taskId: string, relativePath: string | null): Promise<string | null>;
  refreshTask(taskId: string): Promise<void>;
  inspectTaskWorktreeCleanup(taskId: string): Promise<TaskWorktreeCleanupPreviewDto>;
  listProjectWorktreeChanges(projectId: string): Promise<ProjectWorktreeChangeListResult>;
  sourceControlApi: SourceControlApi;
  getProjectWorktreeDiff(projectId: string, observationId: string, entryId: string): Promise<ProjectWorktreeDiffResult>;
  getProjectWorktreePreImage(projectId: string, observationId: string, entryId: string): Promise<ProjectWorktreePreImageResult>;
  listTaskWorktreeChanges(taskId: string): Promise<TaskWorktreeChangeListResult>;
  getTaskWorktreeDiff(taskId: string, observationId: string, entryId: string): Promise<TaskWorktreeDiffResult>;
  getTaskWorktreePreImage(taskId: string, observationId: string, entryId: string): Promise<TaskWorktreePreImageResult>;
  listTaskBranchCommits(taskId: string, branchId?: string): Promise<TaskBranchCommitListResult>;
  listTaskBranchCommitChanges(taskId: string, observationId: string, commitId: string): Promise<TaskBranchCommitChangeListResult>;
  getTaskBranchCommitDiff(taskId: string, observationId: string, commitId: string, entryId: string): Promise<TaskBranchCommitDiffResult>;
  getTaskBranchCommitPreImage(taskId: string, observationId: string, commitId: string, entryId: string): Promise<TaskBranchCommitPreImageResult>;
  listTaskPullRequestChanges(taskId: string, expectedFreshnessGeneration: number, pullRequest: GitHostPullRequestIdentityDto): Promise<GitHostPullRequestChangeListResult>;
  getTaskPullRequestDiff(taskId: string, observationId: string, entryId: string): Promise<GitHostPullRequestDiffResult>;
  sendTaskReviewNotes(taskId: string, sessionId: string, message: string): Promise<string | undefined>;
  sendProjectReviewNotes(projectId: string, sessionId: string, message: string): Promise<string | undefined>;
  setTaskClosed(taskId: string, closed: boolean): Promise<void>;
  listArchivedTasks(projectId: string): Promise<Task[]>;
  restoreTask(taskId: string): Promise<string | undefined>;
  listArchivedSessions(projectId: string): Promise<Session[]>;
  listDeletedSessions(projectId: string): Promise<DeletedSessionDto[]>;
  archiveSession(sessionId: string): Promise<string | undefined>;
  restoreArchivedSession(sessionId: string, cwd?: string): Promise<string | undefined>;
  deleteArchivedSession(sessionId: string): Promise<string | undefined>;
  restoreDeletedSession(sessionId: string, cwd?: string): Promise<string | undefined>;
  closeTaskAndWorktree(taskId: string, review?: TaskDeleteWorktreeReview): Promise<TaskDeleteWorktreeResult>;
  deleteTaskAndWorktree(taskId: string, review?: TaskDeleteWorktreeReview): Promise<TaskDeleteWorktreeResult>;
  deleteArchivedTaskAndWorktree(task: Task, review?: TaskDeleteWorktreeReview): Promise<TaskDeleteWorktreeResult>;
  openExternal(url: string, runSessionId?: string): Promise<void>;
  copySessionId(sessionId: string): Promise<void>;
  launchTerminal(): Promise<void>;
  launchAgent(agentId: string, preset?: QuickActionShortcutSelection): Promise<"configure" | undefined>;
  loadSessionHistory(projectId: string, force?: boolean, fillCache?: boolean): Promise<SessionHistoryListResult>;
  loadSessionHistoryPreview(projectId: string, sessionId: string): Promise<SessionHistoryPreviewResult>;
  resumeHistorySession(projectId: string, historyHandle: string): Promise<string | undefined>;
  droppedFilePath?(file: File): string;
  pasteQuickActionImage(projectId: string): Promise<QuickActionImageHandle>;
  restoreQuickActionImage(attachmentId: string): Promise<QuickActionImageHandle>;
  discardQuickActionImage(attachmentId: string): Promise<void>;
  loadAgentAccounts?(projectId: string): Promise<AgentAccountDto[]>;
  jiraTaskSourceAvailable?(projectId: string): Promise<boolean>;
  jiraTaskProposals?: JiraTaskProposalActions | undefined;
  reportMessage?(message: string): void;
  /** Tasks of any Project, for a Quick Action run in a Project other than the selected one. */
  loadProjectTasks?(projectId: string): Promise<readonly Task[]>;
  previewQuickAction(projectId: string, agentId: string, model: string, permission: "default" | "acceptEdits" | "plan" | "bypassPermissions", reasoning: QuickActionParams["reasoning"], templateRef: QuickActionParams["templateRef"], prompt: string, attachmentIds: string[], accountId?: string, taskId?: string, jiraTaskIntake?: boolean): Promise<QuickActionPreviewResult>;
  launchQuickAction(projectId: string, agentId: string, model: string, permission: "default" | "acceptEdits" | "plan" | "bypassPermissions", reasoning: QuickActionParams["reasoning"], templateRef: QuickActionParams["templateRef"], prompt: string, attachmentIds: string[], launchTicket: string, accountId?: string, taskId?: string, jiraTaskIntake?: boolean): Promise<string | undefined>;
  launchTaskTerminal(taskId: string): Promise<string | undefined>;
  launchTaskAgent(taskId: string, agentId: string, model?: string, permission?: AgentCapabilityDto["permissions"][number], reasoning?: AgentCapabilityDto["reasoning"][number], kickoffMessage?: string): Promise<string | undefined>;
  launchTaskWorkflow(taskId: string, workflowId: string, goal: string): Promise<string | undefined>;
  launchProjectWorkflow(projectId: string, workflowId: string, goal: string): Promise<string | undefined>;
  runImprovement: RunImprovement;
  settingsImprovement: {
    start(target: SettingsImproverTarget, selection?: QuickActionAgentSelection, options?: { fresh?: boolean }): Promise<string | undefined>;
  };
  saveRunConfiguration(params: RunConfigurationCreateParams | RunConfigurationUpdateParams): Promise<RunConfigurationDto | string>;
  deleteRunConfiguration(configurationId: string): Promise<string | undefined>;
  saveWorkflowConfiguration(params: WorkflowConfigurationCreateParams | WorkflowConfigurationUpdateParams): Promise<WorkflowConfigurationDto | string>;
  deleteWorkflowConfiguration(workflowId: string): Promise<string | undefined>;
  cancelWorkflowExecution(executionId: string): Promise<string | undefined>;
  closeWorkflowAgents?: ((projectId: string, executionId: string) => Promise<string | undefined>) | undefined;
  launchTaskRun(taskId: string, configurationId: string, restart: boolean, forceSetup?: boolean): Promise<string | undefined>;
  launchProjectRun(projectId: string, configurationId: string, restart: boolean, forceSetup?: boolean): Promise<string | undefined>;
  inspectTaskWorktreeRepair(taskId: string, candidatePath: string): Promise<TaskWorktreeRepairPreviewDto>;
  repairTaskWorktree(params: TaskRepairWorktreeParams): Promise<string | undefined>;
  dismissTaskWorktreeRepair(taskId: string, operationId: string): Promise<string | undefined>;
  renameSession(sessionId: string, name: string | null): Promise<string | undefined>;
  forkSession(sessionId: string): Promise<boolean>;
  /// Source Sessions whose fork request has not returned yet.
  forkingSessionIds: ReadonlySet<string>;
  muteWaiting(sessionId: string): void;
  repairProviderHistory(sessionId: string): Promise<string | undefined>;
  requestAgentAskTo(sessionId: string, targetAgentId: "claude" | "codex"): Promise<void>;
  requestAgentHandoverTo(sessionId: string, targetSessionId: string): Promise<void>;
  pasteSessionImage(sessionId: string): Promise<void>;
  dismissSession(sessionId: string): Promise<void>;
  resumeSession(sessionId: string): Promise<void>;
  restartAgent(sessionId: string): Promise<void>;
  previewSessionRelocation(sessionId: string, taskId: string, mode: "resume" | "fresh"): Promise<SessionRelocationPreviewDto>;
  relocateSession(sessionId: string, taskId: string, operationId: string, relocationTicket: string, mode: "resume" | "fresh", manifestDigest: string): Promise<boolean>;
  previewSessionProjectRelocation(sessionId: string, projectId: string): Promise<SessionRelocationPreviewDto>;
  relocateSessionToProject(sessionId: string, projectId: string, operationId: string, relocationTicket: string, manifestDigest: string): Promise<boolean>;
  closeSession(sessionId: string): Promise<void>;
  bindTerminalHost(sessionId: string, host: HTMLElement | null): void;
  setTerminalOccluded(occluded: boolean): void;
  subscribeNativeShellShortcut(listener: (shortcut: GhosttyShellShortcut) => void): () => void;
  setNativeOverlayOpen(open: boolean): void;
  overlayContainer: Element | undefined;
  openSessionInSplit(sessionId: string, direction: SplitDirection): void;
  openSessionInSplitAtPane(sessionId: string, paneId: string, direction: SplitDirection, placement: SplitPlacement): boolean;
  splitActivePane(direction: SplitDirection): void;
  focusPane(paneId: string): void;
  focusRelativePane(offset: -1 | 1): void;
  resizeLayoutSplit(splitId: string, ratio: number): void;
  closePane(paneId: string): void;
  clearPane(paneId: string): void;
  terminalResizeOwner(sessionId: string): boolean | undefined;
  terminalPresentation?: TerminalPresentationPort | undefined;
  reorderSession(sessionId: string, targetSessionId: string, placement: "before" | "after"): boolean;
  agentGroups: readonly AgentGroupLayout[];
  detachedRelationshipSessionIds?: ReadonlySet<string> | undefined;
  groupAgentSessions(sessionId: string, targetSessionId: string): boolean;
  agentPins: AgentPinsLayout;
  pinAgentSession(sessionId: string, edge: AgentPinEdge, anchor?: AgentPinAnchor): boolean;
  unpinAgentSession(sessionId: string): boolean;
  renameAgentGroup(sessionId: string, name: string): boolean;
  ungroupAgentGroup(sessionId: string): boolean;
  detachAgentRelationship?(sessionId: string): boolean;
};

export function dismissChangesBeforeNavigation<T>(
  dismissChanges: () => void,
  navigate: (target: T) => void,
  target: T,
): void {
  dismissChanges();
  navigate(target);
}

/// A Session's terminal and the pages that replace it — Steward details, Task
/// details — all want the same stage, so opening one has to clear the others
/// before it navigates. Otherwise the Session becomes selected behind a page
/// that is still covering it.
export function openWorkspaceSession(
  dismissChanges: () => void,
  dismissStagePages: () => void,
  navigate: (sessionId: string) => void,
  sessionId: string,
  preserveStagePage = false,
): void {
  dismissChanges();
  if (!preserveStagePage) dismissStagePages();
  navigate(sessionId);
}

export function resumeWorkspaceSession(
  selectSession: (sessionId: string) => void,
  resumeSession: (sessionId: string) => Promise<void>,
  sessionId: string,
): void {
  selectSession(sessionId);
  // Start recovery in the click itself. A delayed paint must not leave a
  // selected, exited Session waiting for another click on Retry.
  void resumeSession(sessionId);
}

/// An assistant page keeps the stage only for a Session it shows itself: the
/// Steward's terminal or the Playbook Builder's. Any other Session, a Task's
/// agent above all, sits behind the page, so opening it dismisses the page
/// even when it already is the selected Session; otherwise the click opens
/// nothing.
export function assistantPageKeepsStageFor(
  assistantSelection: AssistantSelection | undefined,
  selectedSessionId: string | undefined,
  session: Session | undefined,
  builderSessionId: string | undefined,
): boolean {
  if (!assistantSelection || !session || session.id !== selectedSessionId) return false;
  return isAssistantSession(session) || session.id === builderSessionId;
}

/// An improver chip lives inside an assistant page, but its destination is the
/// ordinary Session terminal. Unlike selecting that same Session again from
/// Workspace, this explicit terminal affordance must always replace the page
/// that currently covers the stage (for example, a Routine's step settings).
export function openImproverSession(
  dismissChanges: () => void,
  dismissStagePages: () => void,
  navigate: (sessionId: string) => void,
  sessionId: string,
): void {
  openWorkspaceSession(dismissChanges, dismissStagePages, navigate, sessionId);
}

/// The page currently covering the terminal stage, addressed by what it edits.
export type StagePage =
  | { kind: "agent"; id?: string; duplicate?: boolean }
  | { kind: "skill"; id: string; scope?: "project" | "computer" }
  | { kind: "contextFile"; id: string }
  | { kind: "mcpTool"; id: string }
  | { kind: "prompt"; id: string }
  | { kind: "taskSettings" }
  | { kind: "workflow"; id: string | null; taskId?: string; reviewDraft?: true };

export function stagePageAfterProjectChange(page: StagePage | undefined): StagePage | undefined {
  return page?.kind === "skill" || page?.kind === "contextFile" || page?.kind === "taskSettings" || page?.kind === "workflow" || (page?.kind === "prompt" && page.id.startsWith("runtime."))
    ? undefined
    : page;
}

/// The Steward detail replaces the stage only while the right sidebar shows
/// the Steward rail that selected it.
export function shellAssistantStageVisible(
  rightSidebarView: RightSidebarView | undefined,
  selection: AssistantSelection | undefined,
): boolean {
  return rightSidebarView === "steward" && selection !== undefined;
}

/// An activity bar click. Choosing the open view closes the sidebar. Opening
/// Steward only reveals its rail: the stage changes when the reader picks an
/// assistant there, so a pick left over from before must not reappear. A docked
/// Task detail covers the column, so every click then reveals its view.
export function rightSidebarToggle(
  current: Pick<FilesSidebarPreference, "open" | "view">,
  view: RightSidebarView,
  detailDocked = false,
): { update: Partial<FilesSidebarPreference>; clearAssistant: boolean } {
  if (!detailDocked && current.open && current.view === view) return { update: { open: false }, clearAssistant: false };
  return { update: { open: true, view }, clearAssistant: view === "steward" };
}

export function shellTerminalOccluded(
  changesOpen: boolean,
  sidebarDragging: boolean,
  sessionDragging = false,
  mobileConnectOpen = false,
): boolean {
  // Ghostty is a native child view above Chromium. It must yield for the whole
  // Session drag or it can intercept a quick pointer path into a terminal pane
  // before the DOM drop target sees that pointer.
  return changesOpen || sidebarDragging || sessionDragging || mobileConnectOpen;
}

export function shellNativeOverlayOpen(state: {
  projectDialog: boolean;
  projectMenu: boolean;
  editProject: boolean;
  deleteProject: boolean;
  connectionProfiles?: boolean;
  renameSession: boolean;
  commandPalette: boolean;
  shortcutSettings: boolean;
  quickAction: boolean;
  runEditor: boolean;
  sessionMenu: boolean;
  taskRelocation: boolean;
  projectRelocation: boolean;
  providerHistoryRepair: boolean;
  taskRail: boolean;
  projectWorkflow?: boolean;
  workflowClose?: boolean;
  historyRail?: boolean;
  playbook?: boolean;
  jiraTaskProposal?: boolean;
}): boolean {
  return Object.values(state).some(Boolean);
}

export function Shell(props: ShellProps) {
  const selectedAppearancePreference = useSyncExternalStore(
    subscribeAppearancePreference,
    appearancePreference,
    appearancePreference,
  );
  const [renameSessionId, setRenameSessionId] = useState<string>();
  const [projectMenuOpen, setProjectMenuOpen] = useState(false);
  const [editProjectOpen, setEditProjectOpen] = useState(false);
  const [deleteProjectOpen, setDeleteProjectOpen] = useState(false);
  /// "new" is the first-run offer; a configuration is the existing dev server
  /// opened for editing — the only Project-level way to reach its settings and
  /// its Improve-with-agent launcher.
  const [runEditor, setRunEditor] = useState<RunConfiguration | "new">();
  /// One page at a time replaces the terminal stage, so the settings editors
  /// share the single slot the Skill editor introduced.
  const [stagePage, setStagePage] = useState<StagePage>();
  const workflowDrafts = useRef(new Map<string, WorkflowEditorDraft>());
  const workflowDraftKey = `${props.selectedProject?.connectionProfileId}:${props.selectedProject?.id}:${stagePage?.kind === "workflow" ? stagePage.id ?? "new" : ""}`;
  const workflowEditorContext = useRef({ key: workflowDraftKey, page: stagePage });
  workflowEditorContext.current = { key: workflowDraftKey, page: stagePage };
  useEffect(() => {
    setStagePage(stagePageAfterProjectChange);
  }, [props.selectedProject?.id]);
  const runEditorOpen = Boolean(runEditor);
  /// The named offer is a first-run affordance: once the Project can actually
  /// run a dev server, the same slot becomes the button that starts it in the
  /// Project's own checkout — the one the Project points at, not a worktree.
  const devServerRun = props.runConfigurations.find((configuration) => configuration.kind === "devServer");
  const projectRunSessionId = devServerRun && props.runRuntimes.find(
    (runtime) => runtime.taskId === null && runtime.configurationId === devServerRun.id,
  )?.sessionId;
  const projectRunLive = Boolean(
    projectRunSessionId
    && props.projectSessions.some((session) => session.id === projectRunSessionId && isLiveSession(session)),
  );
  const [settingsPage, setSettingsPage] = useState<SettingsPage>();
  const [sessionMenu, setSessionMenu] = useState<SessionMenuState>();
  const [relocationSessionId, setRelocationSessionId] = useState<string>();
  const [relocationTaskId, setRelocationTaskId] = useState<string>();
  const [relocationMode, setRelocationMode] = useState<"resume" | "fresh">();
  const [backgroundRelocations, setBackgroundRelocations] = useState<ReadonlyMap<string, BackgroundSessionRelocationIntent>>(new Map());
  const [projectRelocationSessionId, setProjectRelocationSessionId] = useState<string>();
  const [providerHistoryRepairSessionId, setProviderHistoryRepairSessionId] = useState<string>();
  const [workflowCloseTarget, setWorkflowCloseTarget] = useState<WorkflowCloseTarget>();
  useEffect(() => { setWorkflowCloseTarget(undefined); }, [props.selectedProject?.id, props.selectedProject?.connectionProfileId]);
  const [provisionRequestedTaskId, setProvisionRequestedTaskId] = useState<string>();
  const backgroundRelocationIntents = useMemo(() => [...backgroundRelocations.values()], [backgroundRelocations]);
  const backgroundProvisioningTaskIds = useMemo(() => new Set(
    backgroundRelocationIntents.filter((intent) => intent.provisioning).map((intent) => intent.taskId),
  ), [backgroundRelocationIntents]);
  const finishBackgroundRelocation = useCallback((taskId: string) => {
    setBackgroundRelocations((current) => {
      if (!current.has(taskId)) return current;
      const next = new Map(current);
      next.delete(taskId);
      return next;
    });
  }, []);
  const reopenBackgroundRelocation = useCallback((intent: BackgroundSessionRelocationIntent) => {
    setRelocationSessionId(intent.sessionId);
    setRelocationTaskId(intent.taskId);
    setRelocationMode(intent.mode);
  }, []);
  const repairBackgroundRelocation = useCallback((sessionId: string) => {
    setProviderHistoryRepairSessionId(sessionId);
  }, []);
  const reportTaskAgentStartFailure = useCallback((issueKey: string, failure: string) => {
    props.reportMessage?.(`${issueKey} was created, but its agent could not start: ${failure}`);
  }, [props.reportMessage]);
  const taskAgentStarts = usePendingTaskAgentStarts(props.projectTasks, reportTaskAgentStartFailure);
  const beginBackgroundRelocation = useCallback((
    sessionId: string,
    params: TaskProvisionWorktreeParams,
    mode: "resume" | "fresh",
  ) => {
    const intent: BackgroundSessionRelocationIntent = { sessionId, taskId: params.taskId, mode, provisioning: true };
    setBackgroundRelocations((current) => new Map(current).set(params.taskId, intent));
    setRelocationSessionId(undefined);
    setRelocationTaskId(undefined);
    setRelocationMode(undefined);
    void props.provisionTaskWorktree(params).then((failure) => {
      setBackgroundRelocations((current) => {
        const pending = current.get(params.taskId);
        if (!pending) return current;
        const next = new Map(current);
        if (failure) next.delete(params.taskId);
        else next.set(params.taskId, { ...pending, provisioning: false });
        return next;
      });
    }).catch(() => finishBackgroundRelocation(params.taskId));
  }, [finishBackgroundRelocation, props.provisionTaskWorktree]);
  const [sidebarWidth, setSidebarWidth] = useState(() => readSidebarWidth(window.innerWidth));
  const [sidebarDragging, setSidebarDragging] = useState(false);
  const sidebarScrollRef = useRef<HTMLDivElement>(null);
  const [sessionDragging, setSessionDragging] = useState(false);
  const [filesPresentation, setFilesPresentation] = useState<{ projectId: string; taskId: string | null }>();
  const [storedFilesSidebar, setFilesSidebarState] = useState(readFilesSidebarPreference);
  // A Project without a GitHub or Azure DevOps repository has no Pull Requests
  // view; the remembered choice falls back to Files without being overwritten.
  const filesSidebar = storedFilesSidebar.view === "pullRequests" && !props.pullRequestsAvailable
    ? { ...storedFilesSidebar, view: "files" as const } : storedFilesSidebar;
  const stewardSidebarOpen = filesSidebar.open && filesSidebar.view === "steward";
  const updateFilesSidebar = useCallback((update: Partial<FilesSidebarPreference>) => {
    setFilesSidebarState((current) => {
      const next = { ...current, ...update };
      writeFilesSidebarPreference(next);
      return next;
    });
  }, []);
  const [changesPresentation, setChangesPresentation] = useState<
    | { kind: "task"; taskId: string; source: ChangesOpenSource }
    | { kind: "project"; source?: ChangesOpenSource }
  >();
  // Coarse tick so the pet can let observed activity go stale instead of latching on it.
  const [commandPaletteOpen, setCommandPaletteOpen] = useState(false);
  const [shortcutSettingsOpen, setShortcutSettingsOpen] = useState(false);
  const [quickActionOpen, setQuickActionOpen] = useState(false);
  const [quickActionShortcuts, setQuickActionShortcuts] = useState(readQuickActionShortcuts);
  const [providerShortcuts, setProviderShortcuts] = useState(readProviderShortcuts);
  const [agentShortcutEdit, setAgentShortcutEdit] = useState<{ kind: "provider" | "saved"; shortcut: QuickActionShortcut }>();
  const [quickActionAgent, setQuickActionAgent] = useState<string>();
  const [quickActionProfile, setQuickActionProfile] = useState<string>();
  useEffect(() => {
    setQuickActionOpen(false); setQuickActionProfile(undefined);
    setAgentShortcutEdit(undefined);
    setStagePage(undefined);
  }, [props.selectedProject?.connectionProfileId]);
  const [improverSetup, setImproverSetup] = useState<ImproverSetup>();
  const openPromptImproverSetup = useCallback((target: AssistantPromptImproverTarget) => {
    if (!props.selectedProject) return;
    setQuickActionOpen(false);
    setQuickActionAgent(undefined);
    setImproverSetup({ kind: "prompt", projectId: props.selectedProject.id, target });
  }, [props.selectedProject]);
  /// Improve-with-agent for one settings entry. The agent changes the entry
  /// itself, so this only picks which agent runs.
  const openSettingsImproverSetup = useCallback((target: SettingsImproverTarget, subject: string) => {
    if (!props.selectedProject) return;
    setImproverSetup({ kind: "settings", projectId: props.selectedProject.id, target, subject });
  }, [props.selectedProject]);
  const openRunImproverSetup = useCallback((projectId: string, target: RunConfigurationImproverTarget) => {
    setQuickActionOpen(false);
    setQuickActionAgent(undefined);
    setImproverSetup({ kind: "run", projectId, target });
  }, []);
  const [contextBankRefreshToken, setContextBankRefreshToken] = useState(0);
  const [workspaceViewMemory, setWorkspaceViewMemory] = useState(readWorkspaceViewMemory);
  /// The cross-Project agent view is one window-wide scope laid over each
  /// Project's remembered rail, chosen as "All Projects" in the Project
  /// switcher. Choosing a Project there, or a Project rail, leaves it. Opening
  /// one of its rows selects that row's Project but keeps the scope, so the
  /// user can move from agent to agent.
  const [allProjectsMemory, setAllProjectsMemory] = useState(readAllProjectsViewMemory);
  const updateAllProjectsMemory = useCallback((update: (current: AllProjectsViewMemory) => AllProjectsViewMemory) => {
    setAllProjectsMemory((current) => {
      const next = update(current);
      if (next !== current) writeAllProjectsViewMemory(next);
      return next;
    });
  }, []);
  const allProjectsAvailable = Boolean(props.allSessions && props.openSessionInProject) && props.projects.length > 1;
  const workspaceView: SidebarView = allProjectsAvailable
    ? sidebarViewFor(allProjectsMemory, props.projects.length, workspaceViewForProject(workspaceViewMemory, props.selectedProject?.id))
    : workspaceViewForProject(workspaceViewMemory, props.selectedProject?.id);
  const setWorkspaceView = useCallback((view: SidebarView) => {
    const open = view === "allProjects";
    updateAllProjectsMemory((current) => current.open === open ? current : { ...current, open });
    if (view !== "allProjects") {
      setWorkspaceViewMemory((current) => rememberWorkspaceView(current, props.selectedProject?.id, view));
    }
  }, [props.selectedProject?.id, updateAllProjectsMemory]);
  /// Choosing a Project in the switcher leaves the all-Projects scope even
  /// when it is the Project already selected underneath, which no Project
  /// change would report.
  const leaveAllProjects = useCallback(() => {
    updateAllProjectsMemory((current) => current.open ? { ...current, open: false } : current);
  }, [updateAllProjectsMemory]);
  const allProjectsSelectedProjectId = useRef(props.selectedProject?.id);
  /// The Project the view itself switched to, so that switch does not close it.
  const allProjectsOpenedProjectId = useRef<string | undefined>(undefined);
  useEffect(() => {
    const previous = allProjectsSelectedProjectId.current;
    const projectId = props.selectedProject?.id;
    const openedFromView = allProjectsOpenedProjectId.current;
    allProjectsSelectedProjectId.current = projectId;
    allProjectsOpenedProjectId.current = undefined;
    updateAllProjectsMemory((current) => allProjectsViewAfterProjectChange(current, previous, projectId, openedFromView));
  }, [props.selectedProject?.id, updateAllProjectsMemory]);
  const [activeAgentFavorites, setActiveAgentFavorites] = useState(readActiveAgentFavorites);
  const [activeAgentActivityMemory, setActiveAgentActivityMemory] = useState(readActiveAgentActivityMemory);
  /// User-arranged Project order. Cmd+1…Cmd+9, the Project menu, and the
  /// command palette all follow it; the daemon's list order is only the
  /// fallback for Projects the user never arranged. Projects on offline
  /// computers sink below reachable ones without changing that arrangement.
  const [projectOrder, setProjectOrder] = useState<ProjectOrder>(readProjectOrder);
  const orderedProjects = useMemo(() => arrangeProjects(props.projects, projectOrder), [props.projects, projectOrder]);
  const applyProjectOrder = useCallback((next: ProjectOrder) => {
    setProjectOrder((current) => {
      if (next === current) return current;
      writeProjectOrder(next);
      return next;
    });
  }, []);
  const reorderProject = useCallback((projectId: string, targetId: string) => {
    applyProjectOrder(moveProject(orderedProjects, projectOrder, projectId, targetId));
  }, [applyProjectOrder, orderedProjects, projectOrder]);
  const [assistantSelection, setAssistantSelection] = useState<AssistantSelection>();
  /// The Task whose detail page has the stage. Held by ID rather than by value
  /// so the page follows the live projection instead of a snapshot taken at the
  /// click, and drops itself when the Task leaves the Project.
  const [detailTaskId, setDetailTaskId] = useState<string>();
  /// Opened while terminal panes were showing, the Task detail docks in the
  /// right sidebar column, like Files, instead of taking the stage away.
  const [detailDocked, setDetailDocked] = useState(false);
  const terminalShowing = Boolean(props.layout);
  /// The Task last pointed at or clicked in the Task rail; while the Steward
  /// sidebar is open its Playbook highlights it, the pointed one first.
  const [hoveredRailTaskId, setHoveredRailTaskId] = useState<string>();
  const [clickedRailTaskId, setClickedRailTaskId] = useState<string>();
  /// The Task pointed at on the Steward's Playbook; its Task rail card looks
  /// pointed at too.
  const [hoveredPlaybookTaskId, setHoveredPlaybookTaskId] = useState<string>();
  /// Clicking a Task on the Steward's Playbook reveals its card in the Task
  /// rail and focuses its live agent instead of opening the Task detail.
  const [railRevealRequest, setRailRevealRequest] = useState<{ taskId: string; nonce: number }>();
  useEffect(() => {
    if (stewardSidebarOpen) return;
    setHoveredRailTaskId(undefined);
    setHoveredPlaybookTaskId(undefined);
  }, [stewardSidebarOpen]);
  const [taskRailOverlayOpen, setTaskRailOverlayOpen] = useOverlayLeaseCount();
  const [projectWorkflowOverlayOpen, setProjectWorkflowOverlayOpen] = useOverlayLeaseCount();
  /// Tab-bar state for the two rails that lost their title rows: the Agents
  /// search toggle and the Tasks create request both live beside the tabs.
  const [agentSearchOpen, setAgentSearchOpen] = useState(false);
  // Bumped to pull focus back into a search field that is already open.
  const [agentSearchFocusRequest, setAgentSearchFocusRequest] = useState(0);
  const [taskCreateRequested, setTaskCreateRequested] = useState(false);
  useEffect(() => {
    if (workspaceView !== "agents" && workspaceView !== "allProjects") setAgentSearchOpen(false);
  }, [workspaceView]);
  const [historyRailOverlayOpen, setHistoryRailOverlayOpen] = useOverlayLeaseCount();
  const [playbookOverlayOpen, setPlaybookOverlayOpen] = useOverlayLeaseCount();
  const [jiraProposalOverlayOpen, setJiraProposalOverlayOpen] = useOverlayLeaseCount();
  const howItWorksOverlay = useMemo(
    () => ({ container: props.overlayContainer, visibilityChanged: setPlaybookOverlayOpen }),
    [props.overlayContainer, setPlaybookOverlayOpen],
  );
  const projectTriggerRef = useRef<HTMLButtonElement>(null);
  const projectMenuRef = useRef<HTMLDivElement>(null);
  const commandInvokerRef = useRef<HTMLElement | null>(null);
  const commandsRef = useRef<readonly ShellCommand[]>([]);
  const projectsRef = useRef<readonly Project[]>([]);
  const selectProjectRef = useRef(props.selectProject);
  const doubleShiftRef = useRef(new DoubleShiftDetector());
  const platform = useMemo(() => keyboardPlatform(navigator.userAgent), []);
  const sessionsById = useMemo(() => new Map(props.projectSessions.map((session) => [session.id, session])), [props.projectSessions]);
  const taskRailSessionsById = useMemo(
    () => withoutPlaybookEvaluators(sessionsById, props.playbookRuntime?.evaluations ?? []),
    [props.playbookRuntime, sessionsById],
  );
  const statusesById = useMemo(() => new Map(props.agentStatuses.map((status) => [status.sessionId, status])), [props.agentStatuses]);
  useEffect(() => {
    setActiveAgentActivityMemory((current) => {
      const next = updateAllProjectsActivityMemory(current, props.allSessions ?? props.projectSessions, props.agentStatuses);
      if (next === current) return current;
      writeActiveAgentActivityMemory(next);
      return next;
    });
  }, [props.agentStatuses, props.allSessions, props.projectSessions]);
  const rememberedAgentActivityBySessionId = useMemo(
    () => new Map(Object.entries(props.selectedProject ? activeAgentActivityMemory[props.selectedProject.id] ?? {} : {})),
    [activeAgentActivityMemory, props.selectedProject?.id],
  );
  const favoriteAgentSessionIds = useMemo(
    () => new Set(props.selectedProject ? activeAgentFavorites[props.selectedProject.id] ?? [] : []),
    [activeAgentFavorites, props.selectedProject?.id],
  );
  const activeAgentAttentionCount = useMemo(
    () => props.projectSessions.filter((session) => session.kind === "Agent"
      && isLiveSession(session)
      && !isAssistantSession(session)
      && agentActivityPriority(
        session,
        statusesById.get(session.id),
        props.reviewReadySessionIds.has(session.id),
      ) <= 1).length,
    [props.projectSessions, props.reviewReadySessionIds, statusesById],
  );
  /// What the selected Project's own tabs cannot show: who waits elsewhere.
  const otherProjectsAttentionCount = useMemo(
    () => allProjectsAvailable
      ? agentsWaitingInOtherProjects(props.allSessions ?? [], props.selectedProject?.id, statusesById, props.reviewReadySessionIds)
      : 0,
    [allProjectsAvailable, props.allSessions, props.reviewReadySessionIds, props.selectedProject?.id, statusesById],
  );
  const allProjectsScope = workspaceView === "allProjects";
  const allProjectsSummary = useMemo(
    () => allProjectsScope
      ? allProjectsScopeSummary(allProjectsAgentCounts(props.allSessions ?? [], statusesById, props.reviewReadySessionIds))
      : "",
    [allProjectsScope, props.allSessions, props.reviewReadySessionIds, statusesById],
  );
  /// Favorites and remembered activity are kept per Project; across Projects
  /// they only order rows, so the cross-Project view reads them merged.
  const allProjectsFavoriteSessionIds = useMemo(
    () => new Set(Object.values(activeAgentFavorites).flat()),
    [activeAgentFavorites],
  );
  const allProjectsRememberedActivity = useMemo(
    () => new Map(Object.values(activeAgentActivityMemory).flatMap((activities) => Object.entries(activities))),
    [activeAgentActivityMemory],
  );
  const toggleFavoriteAgentSession = useCallback((sessionId: string) => {
    const projectId = props.selectedProject?.id;
    if (!projectId) return;
    setActiveAgentFavorites(persistActiveAgentFavoriteToggle(activeAgentFavorites, projectId, sessionId));
  }, [activeAgentFavorites, props.selectedProject?.id]);
  const attachedSessionIds = useMemo(
    () => taskAttachedSessionIds(props.projectTasks, sessionsById),
    [props.projectTasks, sessionsById],
  );
  /// The waiting agents that sit inside a Task, for the Tasks tab's marker.
  const taskAttentionCount = useMemo(
    () => props.projectSessions.filter((session) => session.kind === "Agent"
      && isLiveSession(session)
      && attachedSessionIds.has(session.id)
      && agentActivityPriority(
        session,
        statusesById.get(session.id),
        props.reviewReadySessionIds.has(session.id),
      ) <= 1).length,
    [attachedSessionIds, props.projectSessions, props.reviewReadySessionIds, statusesById],
  );
  const worktreeChangesBySessionId = useMemo(() => {
    const changes = new Map<string, { taskId: string; taskTitle: string; changeCount: number }>();
    for (const task of props.projectTasks) {
      const changeCount = task.worktree_health?.change_count;
      if (!task.worktree || changeCount === null || changeCount === undefined || changeCount < 0) continue;
      for (const sessionId of taskAttachedSessionIds([task], sessionsById)) {
        changes.set(sessionId, { taskId: task.id, taskTitle: task.title, changeCount });
      }
    }
    return changes;
  }, [props.projectTasks, sessionsById]);
  const taskIdentityBySessionId = useMemo(() => {
    const identities = new Map<string, ActiveAgentTaskIdentity>();
    const projections = new Map(props.gitHostProjections.map((projection) => [projection.task_id, projection]));
    for (const task of props.projectTasks) {
      if (task.status !== "open") continue;
      const { key, title } = taskCardTitle(task.title, task.jira_url ? taskJiraIssueKey(task.jira_url) : undefined);
      const projection = projections.get(task.id);
      const pullRequests = newestPullRequests(projection, 2);
      const identity: ActiveAgentTaskIdentity = {
        taskId: task.id,
        issueKey: key,
        issueUrl: task.jira_url ?? undefined,
        title,
        pullRequests,
        morePullRequests: (projection?.matches.length ?? 0) - pullRequests.length,
      };
      for (const sessionId of taskAttachedSessionIds([task], sessionsById)) identities.set(sessionId, identity);
    }
    return identities;
  }, [props.gitHostProjections, props.projectTasks, sessionsById]);
  const taskNestedHelperIds = useMemo(
    () => askToHelpersForSources(attachedSessionIds, sessionsById),
    [attachedSessionIds, sessionsById],
  );
  const workflowsBySessionId = useMemo(
    () => activeAgentWorkflows(props.workflowExecutions, props.projectSessions, props.projectTasks),
    [props.workflowExecutions, props.projectSessions, props.projectTasks],
  );
  const workflowAgentLabelsBySessionId = useMemo(
    () => workflowAgentLabels(props.workflowExecutions, props.projectSessions),
    [props.workflowExecutions, props.projectSessions],
  );
  const workflowGroupsBySessionId = useMemo(
    () => workflowAgentGroups(props.workflowExecutions, props.projectSessions, props.projectTasks, statusesById),
    [props.workflowExecutions, props.projectSessions, props.projectTasks, statusesById],
  );
  const looseSessions = useMemo(
    () => props.projectSessions.filter((session) => !attachedSessionIds.has(session.id) && !taskNestedHelperIds.has(session.id) && !isAssistantSession(session)),
    [attachedSessionIds, props.projectSessions, taskNestedHelperIds],
  );
  const agentGroupScopeBySessionId = useMemo(() => {
    const scopes = new Map(props.projectSessions.map((session) => [session.id, "project"]));
    for (const task of props.projectTasks) {
      for (const sessionId of taskAttachedSessionIds([task], sessionsById)) {
        scopes.set(sessionId, `task:${task.id}`);
      }
    }
    return scopes;
  }, [props.projectSessions, props.projectTasks, sessionsById]);
  const scopedAgentGroups = useMemo(() => props.agentGroups.filter((group) => {
    const scope = group.sessionIds[0] ? agentGroupScopeBySessionId.get(group.sessionIds[0]) : undefined;
    return scope !== undefined && group.sessionIds.every((sessionId) => agentGroupScopeBySessionId.get(sessionId) === scope);
  }), [agentGroupScopeBySessionId, props.agentGroups]);
  const groupAgentSessionsWithinScope = useCallback((sessionId: string, targetSessionId: string) => {
    const sourceScope = agentGroupScopeBySessionId.get(sessionId);
    return sourceScope !== undefined
      && sourceScope === agentGroupScopeBySessionId.get(targetSessionId)
      && props.groupAgentSessions(sessionId, targetSessionId);
  }, [agentGroupScopeBySessionId, props.groupAgentSessions]);
  /// A workflow member is listed inside its run, where a pin would not show.
  const pinAgentSession = useCallback<ShellProps["pinAgentSession"]>(
    (sessionId, edge, anchor) => !workflowGroupsBySessionId.has(sessionId) && props.pinAgentSession(sessionId, edge, anchor),
    [props.pinAgentSession, workflowGroupsBySessionId],
  );
  const openSessionMenu = useCallback(
    (sessionId: string, x: number, y: number, invoker: HTMLElement) => setSessionMenu({ sessionId, x, y, invoker }),
    [],
  );
  const dismissSession = useCallback((sessionId: string) => { void props.dismissSession(sessionId); }, [props.dismissSession]);
  const menuSession = sessionMenu ? sessionsById.get(sessionMenu.sessionId) : undefined;
  const layoutPanes = useMemo(() => props.layout ? panes(props.layout) : [], [props.layout]);
  const renameTarget = renameSessionId ? sessionsById.get(renameSessionId) : undefined;
  const relocationSession = relocationSessionId ? sessionsById.get(relocationSessionId) : undefined;
  const projectRelocationSession = projectRelocationSessionId ? sessionsById.get(projectRelocationSessionId) : undefined;
  const providerHistoryRepairSession = providerHistoryRepairSessionId
    ? sessionsById.get(providerHistoryRepairSessionId)
    : undefined;
  const projectSourceGroups = useMemo(() => {
    const groups = new Map<string, { name: string; projects: Project[] }>();
    for (const project of orderedProjects) {
      const profileId = project.connectionProfileId ?? "local";
      const group = groups.get(profileId) ?? {
        name: project.connectionProfileName ?? "This computer",
        projects: [],
      };
      group.projects.push(project);
      groups.set(profileId, group);
    }
    return [...groups.entries()].map(([profileId, group]) => ({ profileId, ...group }));
  }, [orderedProjects]);
  const showProjectSourceGroups = projectSourceGroups.length > 1
    || projectSourceGroups.some((group) => group.profileId !== "local");
  const filesTask = filesPresentation?.projectId === props.selectedProject?.id && filesPresentation?.taskId
    ? props.projectTasks.find((task) => task.id === filesPresentation.taskId && task.worktree) : undefined;
  const editorSubject = props.selectedProject && props.connection === "connected" && props.selectedProject.connectionState !== "offline"
    ? { projectId: props.selectedProject.id, taskId: filesTask?.id ?? null, title: filesTask?.title ?? props.selectedProject.name } : undefined;
  const filesSubject = filesSidebar.open ? editorSubject : undefined;
  const filesRootIdentity = `${props.selectedProject?.folder_path}:${filesTask?.worktree_generation ?? 0}`;
  const files = useFileBrowser(filesSubject, filesRootIdentity, props.listWorkspaceDirectory, props.searchWorkspaceFiles);
  // Editor tabs outlive the sidebar; hiding the editor keeps their drafts.
  const fileEditor = useFileEditor(editorSubject, filesRootIdentity, props.readWorkspaceFile, props.writeWorkspaceFile);
  const [editorShown, setEditorShown] = useState(false);
  const editorVisible = Boolean(editorSubject && editorShown && fileEditor.snapshot.tabs.length && !changesPresentation);
  const openFile = (path: string) => {
    setChangesPresentation(undefined);
    fileEditor.editor.open(path);
    setEditorShown(true);
  };
  const closeEditorTab = (path: string) => {
    const tab = fileEditor.editor.tab(path);
    if (tab?.dirty && !window.confirm(`Discard unsaved changes to ${path}?`)) return;
    fileEditor.editor.close(path);
  };
  const openFiles = (taskId: string | null, view: RightSidebarView = "files") => {
    if (!props.selectedProject) return;
    if ((editorSubject?.taskId ?? null) !== taskId && fileEditor.editor.dirty()
      && !window.confirm("Switching the file root discards unsaved editor changes. Continue?")) return;
    updateFilesSidebar({ open: true, view });
    if (detailDocked) setDetailTaskId(undefined);
    setChangesPresentation(undefined);
    setFilesPresentation({ projectId: props.selectedProject.id, taskId });
  };
  const toggleRightSidebar = (view: RightSidebarView) => {
    if (dockedDetailTask) setDetailTaskId(undefined);
    const toggle = rightSidebarToggle(filesSidebar, view, Boolean(dockedDetailTask));
    if (toggle.clearAssistant) setAssistantSelection(undefined);
    if (toggle.update.open && view === "agents") props.agentLibrary?.reload();
    updateFilesSidebar(toggle.update);
  };
  const toggleFilesSidebar = () => toggleRightSidebar("files");
  // Source Control shares the Files root: the Project checkout or one Task worktree.
  const sourceControlSubject: SourceControlSubject | undefined = filesSidebar.open && filesSidebar.view === "sourceControl" && editorSubject
    ? { projectId: editorSubject.projectId, taskId: editorSubject.taskId ?? null } : undefined;
  const [sourceControlAutoPull, setSourceControlAutoPullState] = useState(readSourceControlAutoPull);
  const setSourceControlAutoPull = (enabled: boolean) => {
    setSourceControlAutoPullState(enabled);
    writeSourceControlAutoPull(enabled);
  };
  const sourceControl = useSourceControl(
    sourceControlSubject,
    filesTask
      ? `${filesTask.worktree_health?.observation_sequence ?? ""}`
      : `${props.projectWorktreeSummary?.change_count ?? ""}:${props.projectWorktreeSummary?.checked_out_branch ?? ""}`,
    props.sourceControlApi,
    sourceControlAutoPull,
  );
  const openSourceControlChanges = (source: ChangesOpenSource) => setChangesPresentation(filesTask
    ? { kind: "task", taskId: filesTask.id, source }
    : { kind: "project", source });
  useEffect(() => { setEditorShown(false); }, [props.selectedSession?.id]);
  const changesTask = changesPresentation?.kind === "task"
    ? props.projectTasks.find((task) => task.id === changesPresentation.taskId)
    : undefined;
  const changesProject = changesPresentation?.kind === "project" ? props.selectedProject : undefined;
  const changesSubject: ChangesSubject | undefined = changesTask ? {
    id: changesTask.id,
    title: changesTask.title,
    branchName: changesTask.branch?.name,
    kind: "task",
    hasWorktree: Boolean(changesTask.worktree),
    hasBranch: Boolean(changesTask.branch),
    branches: changesTask.branches,
  } : changesProject ? {
    id: changesProject.id,
    title: changesProject.name,
    branchName: props.projectWorktreeSummary?.checked_out_branch ?? undefined,
    kind: "project",
    hasWorktree: true,
    hasBranch: false,
  } : undefined;
  const changesGitHostProjection = changesTask
    ? props.gitHostProjections.find((projection) => projection.task_id === changesTask.id)
    : undefined;
  const changesAgentSessions = useMemo(
    () => changesTask
      ? taskReviewAgentSessions(changesTask, props.projectSessions)
      : changesProject
        ? looseSessions.filter((session) => session.kind === "Agent" && isLiveSession(session))
        : [],
    [changesProject, changesTask, looseSessions, props.projectSessions],
  );
  // Review edits share the Files editor's tabs and drafts when both show the
  // same root; another Task's worktree gets its own tabs while it is reviewed.
  const reviewEditorSubject = props.selectedProject && editorSubject && (changesTask?.worktree || changesProject)
    ? { projectId: props.selectedProject.id, taskId: changesTask?.id ?? null, title: changesTask?.title ?? props.selectedProject.name } : undefined;
  const reviewSharesEditor = reviewEditorSubject?.taskId === (editorSubject?.taskId ?? null);
  const reviewOwnEditor = useFileEditor(
    reviewSharesEditor ? undefined : reviewEditorSubject,
    `${props.selectedProject?.folder_path}:${changesTask?.worktree_generation ?? 0}`,
    props.readWorkspaceFile,
    props.writeWorkspaceFile,
  );
  const reviewEditor = reviewSharesEditor ? fileEditor : reviewOwnEditor;
  const closeChanges = () => {
    if (!reviewSharesEditor && reviewOwnEditor.editor.dirty()
      && !window.confirm("Closing the review discards unsaved edits made in it. Continue?")) return;
    setChangesPresentation(undefined);
  };
  const dismissChanges = useCallback(() => { setChangesPresentation(undefined); setEditorShown(false); }, []);
  /// A docked Task detail sits beside the terminal rather than over it, so
  /// opening a Session leaves it in place.
  const dismissStagePages = useCallback(() => {
    setAssistantSelection(undefined);
    if (!detailDocked) setDetailTaskId(undefined);
    setStagePage(undefined);
  }, [detailDocked]);
  const detailTask = detailTaskId
    ? props.projectTasks.find((task) => task.id === detailTaskId)
    : undefined;
  const dockedDetailTask = detailDocked ? detailTask : undefined;
  const stageDetailTask = detailDocked ? undefined : detailTask;
  const rightColumnOpen = filesSidebar.open || Boolean(dockedDetailTask);
  const openTaskDetail = useCallback(
    (taskId: string) => {
      dismissChanges();
      setAssistantSelection(undefined);
      setStagePage(undefined);
      setDetailDocked(terminalShowing);
      setDetailTaskId(taskId);
    },
    [dismissChanges, terminalShowing],
  );
  const railRevealHandled = useCallback((nonce: number) => {
    setRailRevealRequest((previous) => (previous?.nonce === nonce ? undefined : previous));
  }, []);
  const openStagePage = useCallback(
    (page: StagePage) => {
      dismissChanges();
      setAssistantSelection(undefined);
      setDetailTaskId(undefined);
      setStagePage(page);
    },
    [dismissChanges],
  );
  const creatorUnavailableReason = workflowCreatorUnavailableReason(props.connection === "connected", props.agentCapabilities);
  const creatingWorkflow = useRef(false);
  /// A new workflow starts in the creator's conversation. The editor opens
  /// instead when it holds unsaved work or no creator can run.
  const createWorkflow = (taskId?: string) => {
    const project = props.selectedProject;
    if (!project || creatingWorkflow.current) return;
    if (!props.workflowCreator || creatorUnavailableReason
      || workflowDrafts.current.has(`${project.connectionProfileId}:${project.id}:new`)) {
      openStagePage({ kind: "workflow", id: null, ...(taskId ? { taskId } : {}) });
      return;
    }
    const context = workflowEditorContext.current;
    creatingWorkflow.current = true;
    void props.workflowCreator.start(project.id, { workflowId: null, taskId: taskId ?? null, draft: null })
      .then((failure) => {
        if (failure || workflowEditorContext.current.key !== context.key || workflowEditorContext.current.page !== context.page) return;
        dismissChanges();
        dismissStagePages();
      })
      .finally(() => { creatingWorkflow.current = false; });
  };
  const detailSessions = useMemo(
    () => detailTask ? taskSessions(detailTask, sessionsById, attachedSessionIds) : [],
    [detailTask, sessionsById, attachedSessionIds],
  );
  const selectProject = useCallback(
    (projectId: string) => dismissChangesBeforeNavigation(dismissChanges, props.selectProject, projectId),
    [dismissChanges, props.selectProject],
  );
  const builderSessionId = props.selectedProject
    ? playbookBuilderSession(props.selectedProject.id, props.projectSessions)?.id
    : undefined;
  const selectSession = useCallback(
    (sessionId: string) => openWorkspaceSession(
      dismissChanges,
      dismissStagePages,
      props.selectSession,
      sessionId,
      assistantPageKeepsStageFor(assistantSelection, props.selectedSession?.id, sessionsById.get(sessionId), builderSessionId),
    ),
    [assistantSelection, builderSessionId, dismissChanges, dismissStagePages, props.selectSession, props.selectedSession?.id, sessionsById],
  );
  /// Only open Tasks have a rail card to reveal. A closed Task the Playbook
  /// still shows opens its agent, else its detail page, directly, so its click
  /// never waits on a card that will not render.
  const revealTaskInRail = useCallback((taskId: string) => {
    const task = props.projectTasks.find((candidate) => candidate.id === taskId);
    if (task?.status === "open") {
      setWorkspaceView("overview");
      setRailRevealRequest((previous) => ({ taskId, nonce: (previous?.nonce ?? 0) + 1 }));
      return;
    }
    const sessions = task ? taskSessions(task, taskRailSessionsById, attachedSessionIds) : [];
    const agent = taskAgentToOpen(sessions);
    if (agent) selectSession(agent.id);
    else openTaskDetail(taskId);
  }, [attachedSessionIds, openTaskDetail, props.projectTasks, selectSession, setWorkspaceView, taskRailSessionsById]);
  /// Only an Agent inside a Task worktree offers a dev server from its own
  /// menu, and it runs in that worktree. An Agent in the Project checkout has
  /// the rail's own Run button for exactly that checkout, so repeating the
  /// offer here would only invite starting a server against source the user is
  /// not looking at. A run already live in the worktree is opened rather than
  /// started twice.
  const menuRunDevServer = useMemo((): SessionRunDevServer | undefined => {
    if (!menuSession || !devServerRun) return undefined;
    if (menuSession.kind !== "Agent" || isAssistantSession(menuSession)) return undefined;
    const task = props.projectTasks.find(
      (candidate) => candidate.worktree && taskAttachedSessionIds([candidate], sessionsById).has(menuSession.id),
    );
    if (!task) return undefined;
    const runSessionId = props.runRuntimes.find(
      (runtime) => runtime.taskId === task.id && runtime.configurationId === devServerRun.id,
    )?.sessionId;
    const running = Boolean(
      runSessionId && props.projectSessions.some((session) => session.id === runSessionId && isLiveSession(session)),
    );
    return {
      name: devServerRun.name,
      running,
      start: () => {
        if (running && runSessionId) {
          selectSession(runSessionId);
          return;
        }
        void props.launchTaskRun(task.id, devServerRun.id, false);
      },
    };
  }, [devServerRun, menuSession, props.launchTaskRun, props.projectSessions, props.projectTasks, props.runRuntimes, selectSession, sessionsById]);
  const menuAgentActions = useMemo((): SessionAgentActions | undefined => {
    if (!menuSession
      || menuSession.kind !== "Agent"
      || menuSession.lifecycle_state !== "running"
      || !matchesInteractiveAgentProvider(menuSession)
      || !props.agentCapabilities.some((capability) => capability.agent_id === menuSession.process.agent_id
        && capability.quick_action_supported)
      || isAssistantSession(menuSession)
      || sessionIsImprover(menuSession)
      || menuSession.run_configuration_id !== null) {
      return undefined;
    }
    const askTargets = props.agentCapabilities
      .filter((capability): capability is AgentCapabilityDto & { agent_id: "claude" | "codex" } =>
        capability.available
        && capability.tracked_helpers_supported
        && (capability.agent_id === "claude" || capability.agent_id === "codex"))
      .map((capability) => ({
        agentId: capability.agent_id,
        label: capability.agent_id === "claude" ? "Claude" : "Codex",
      }));
    const handoverTargets = props.projectSessions.filter((candidate) =>
      candidate.id !== menuSession.id
      && candidate.kind === "Agent"
      && candidate.lifecycle_state === "running"
      && matchesInteractiveAgentProvider(candidate)
      && props.agentCapabilities.some((capability) => capability.agent_id === candidate.process.agent_id
        && capability.quick_action_supported)
      && !isAssistantSession(candidate)
      && !sessionIsImprover(candidate)
      && candidate.run_configuration_id === null);
    return {
      askTargets,
      handoverTargets,
      askTo: (agentId) => { void props.requestAgentAskTo(menuSession.id, agentId); },
      handoverTo: (targetSessionId) => { void props.requestAgentHandoverTo(menuSession.id, targetSessionId); },
    };
  }, [menuSession, props.agentCapabilities, props.projectSessions, props.requestAgentAskTo, props.requestAgentHandoverTo]);
  const retrySession = useCallback((sessionId: string) => {
    resumeWorkspaceSession(selectSession, props.resumeSession, sessionId);
  }, [props.resumeSession, selectSession]);
  const navigateSession = useCallback(
    (sessionId: string) => openWorkspaceSession(
      dismissChanges,
      dismissStagePages,
      props.navigateSession,
      sessionId,
    ),
    [dismissChanges, dismissStagePages, props.navigateSession],
  );
  /// A row of the cross-Project view. One that belongs to the selected Project
  /// opens exactly as its own rail would; any other switches Project first,
  /// and the view stays open over the newly selected Project.
  const openSessionAcrossProjects = useCallback((sessionId: string) => {
    if (sessionsById.has(sessionId)) {
      selectSession(sessionId);
      return;
    }
    if (!props.openSessionInProject) return;
    allProjectsOpenedProjectId.current = props.allSessions?.find((session) => session.id === sessionId)?.project_id;
    openWorkspaceSession(dismissChanges, dismissStagePages, props.openSessionInProject, sessionId);
  }, [dismissChanges, dismissStagePages, props.allSessions, props.openSessionInProject, selectSession, sessionsById]);
  const retrySessionAcrossProjects = useCallback((sessionId: string) => {
    resumeWorkspaceSession(openSessionAcrossProjects, props.resumeSession, sessionId);
  }, [openSessionAcrossProjects, props.resumeSession]);
  const selectAssistantSession = useCallback(
    (sessionId: string) => dismissChangesBeforeNavigation(dismissChanges, props.selectSession, sessionId),
    [dismissChanges, props.selectSession],
  );
  const openImproverTerminal = useCallback(
    (sessionId: string) => openImproverSession(
      dismissChanges,
      dismissStagePages,
      props.selectSession,
      sessionId,
    ),
    [dismissChanges, dismissStagePages, props.selectSession],
  );
  /// Opening any assistant detail implies the right sidebar shows the Steward
  /// rail; every entry point (rail rows, pet, draft reveal) shares this one reveal.
  const openAssistant = useCallback(
    (selection: AssistantSelection) => {
      updateFilesSidebar({ open: true, view: "steward" });
      setDetailTaskId(undefined);
      setStagePage(undefined);
      dismissChangesBeforeNavigation(dismissChanges, setAssistantSelection, selection);
    },
    [dismissChanges, updateFilesSidebar],
  );
  const assistantStageVisible = shellAssistantStageVisible(filesSidebar.open ? filesSidebar.view : undefined, assistantSelection);
  const mcpLibrary = useSettingsLibrary(
    props.loadMcpToolSettings,
    stagePage?.kind === "mcpTool",
  );
  const promptLibrary = useSettingsLibrary(
    props.loadPromptAssets,
    stagePage?.kind === "prompt",
  );
  const stageMcpTool = stagePage?.kind === "mcpTool"
    ? mcpLibrary.value?.tools.find((tool) => tool.name === stagePage.id)
    : undefined;
  const stagePrompt = stagePage?.kind === "prompt"
    ? promptLibrary.value?.find((prompt) => prompt.id === stagePage.id)
    : undefined;
  const openPromptPage = useCallback(
    (promptId: string) => openStagePage({ kind: "prompt", id: promptId }),
    [openStagePage],
  );
  const openPlaybookBuilder = useCallback(() => {
    openAssistant({ kind: "steward", initialView: "builder" });
  }, [openAssistant]);
  useEffect(() => {
    if (props.connection !== "connected") setChangesPresentation(undefined);
  }, [props.connection]);
  useEffect(() => { setChangesPresentation(undefined); }, [props.selectedProject?.id]);
  useEffect(() => {
    setAssistantSelection(undefined);
    setDetailTaskId(undefined);
    setImproverSetup(undefined);
  }, [props.selectedProject?.id]);
  const selectedSourceOffline = props.selectedProject?.connectionState === "offline";
  useEffect(() => { if (props.connection !== "connected" || selectedSourceOffline) setFilesPresentation(undefined); }, [props.connection, selectedSourceOffline]);
  const selectedConnectionProfileId = props.selectedProject?.connectionProfileId ?? "local";
  const showSettingsScope = hasRemoteComputers(props.connectionProfiles) || selectedConnectionProfileId !== "local";
  const selectedComputer = props.connectionProfiles.find((profile) => profile.id === selectedConnectionProfileId);
  const localComputerName = props.connectionProfiles.find((profile) => profile.transport === "local")?.name ?? "This computer";
  const computerName = selectedComputer?.name ?? props.selectedProject?.connectionProfileName ?? localComputerName;
  const scopeName = computerScopeName(computerName, selectedConnectionProfileId === "local");
  const settingsScope = showSettingsScope ? { computerName: scopeName, projectName: props.selectedProject?.name } : undefined;
  const disabled = !props.selectedProject || props.connection !== "connected" || selectedSourceOffline;
  const archived = useArchivedTasks({
    projectId: props.selectedProject?.id,
    activeTaskCount: props.projectTasks.length,
    list: props.listArchivedTasks,
    listSessions: props.listArchivedSessions,
    restore: props.restoreTask,
    restoreSession: props.restoreArchivedSession,
  });
  const deleted = useDeletedSessions({
    projectId: props.selectedProject?.id,
    activeSessionCount: props.projectSessions.length,
    list: props.listDeletedSessions,
    restore: props.restoreDeletedSession,
  });
  /// An archived Task whose worktree is still on disk stays on the board
  /// beside the active ones until that worktree is removed.
  const boardTasks = useMemo(() => {
    const active = new Set(props.projectTasks.map((task) => task.id));
    const lingering = archived.tasks.filter((task) => task.worktree !== null && !active.has(task.id));
    return lingering.length === 0 ? props.projectTasks : [...props.projectTasks, ...lingering];
  }, [props.projectTasks, archived.tasks]);
  /// Active, closed, and archived Tasks delete through different commands;
  /// an archived delete also re-reads the separate archived page.
  const deleteAnyTask = async (task: Task, review?: TaskDeleteWorktreeReview): Promise<TaskDeleteWorktreeResult> => {
    const result = task.archived_at_epoch_ms === null
      ? await props.deleteTaskAndWorktree(task.id, review)
      : await props.deleteArchivedTaskAndWorktree(task, review);
    if (task.archived_at_epoch_ms !== null && result.status === "completed") void archived.reload();
    return result;
  };
  const projectActionDisabled = !props.selectedProject || props.connection !== "connected" || selectedSourceOffline;
  const shortcutsBlocked = projectWorkflowOverlayOpen || Boolean(workflowCloseTarget) || Boolean(settingsPage) || shellShortcutsBlocked({
    projectDialogOpen: props.projectDialogOpen,
    projectMenuOpen,
    editProjectOpen,
    deleteProjectOpen,
    renameSessionOpen: Boolean(renameTarget),
    shortcutSettingsOpen,
    quickActionOpen: quickActionOpen || Boolean(improverSetup) || Boolean(agentShortcutEdit),
    runEditorOpen,
    changesEditorOpen: Boolean(changesSubject) || editorVisible,
  });
  const nativeOverlayOpen = shellNativeOverlayOpen({
    projectDialog: props.projectDialogOpen,
    projectMenu: projectMenuOpen,
    editProject: editProjectOpen,
    deleteProject: deleteProjectOpen,
    connectionProfiles: Boolean(settingsPage),
    renameSession: Boolean(renameTarget),
    commandPalette: commandPaletteOpen,
    shortcutSettings: shortcutSettingsOpen,
    quickAction: quickActionOpen || Boolean(improverSetup) || Boolean(agentShortcutEdit),
    runEditor: runEditorOpen,
    sessionMenu: Boolean(sessionMenu),
    taskRelocation: Boolean(relocationSession),
    projectRelocation: Boolean(projectRelocationSession),
    providerHistoryRepair: Boolean(providerHistoryRepairSession),
    taskRail: taskRailOverlayOpen,
    projectWorkflow: projectWorkflowOverlayOpen,
    workflowClose: Boolean(workflowCloseTarget),
    historyRail: historyRailOverlayOpen,
    playbook: playbookOverlayOpen,
    jiraTaskProposal: jiraProposalOverlayOpen,
  });
  useEffect(() => {
    props.setNativeOverlayOpen(nativeOverlayOpen);
    return () => props.setNativeOverlayOpen(false);
  }, [nativeOverlayOpen, props.setNativeOverlayOpen]);
  const terminalOccluded = shellTerminalOccluded(
    Boolean(changesSubject) || editorVisible,
    sidebarDragging,
    sessionDragging,
  );
  useEffect(() => {
    props.setTerminalOccluded(terminalOccluded);
    return () => props.setTerminalOccluded(false);
  }, [props.setTerminalOccluded, terminalOccluded]);
  const resizeSidebar = useCallback((width: number) => {
    const next = clampSidebarWidth(width, window.innerWidth);
    setSidebarWidth(next);
    writeSidebarWidth(next);
  }, []);
  useEffect(() => {
    const fitSidebarToViewport = () => {
      setSidebarWidth((current) => clampSidebarWidth(current, window.innerWidth));
    };
    window.addEventListener("resize", fitSidebarToViewport);
    return () => window.removeEventListener("resize", fitSidebarToViewport);
  }, []);
  const filesSidebarWidth = clampFilesSidebarWidth(filesSidebar.width, window.innerWidth, sidebarWidth);
  const resizeFilesSidebar = useCallback((width: number) => {
    updateFilesSidebar({ width: clampFilesSidebarWidth(width, window.innerWidth, sidebarWidth) });
  }, [sidebarWidth, updateFilesSidebar]);
  const renderTaskDetail = (task: NonNullable<typeof detailTask>) => <TaskDetailPanel
      key={task.id}
      task={task}
      sessions={detailSessions}
      statusesById={statusesById}
      reviewReadySessionIds={props.reviewReadySessionIds}
      gitHostProjection={props.gitHostProjections.find((projection) => projection.task_id === task.id)}
      branchCommitSummary={props.branchCommitSummaries.find((summary) => summary.task_id === task.id)}
      close={() => setDetailTaskId(undefined)}
      selectSession={selectSession}
      openFiles={() => openFiles(task.id)}
      openChanges={(source) => setChangesPresentation({ kind: "task", taskId: task.id, source })}
      openExternal={props.openExternal}
    />;
  const appShellStyle = {
    "--sidebar-width": `${sidebarWidth}px`,
    ...(rightColumnOpen ? { "--files-sidebar-width": `${filesSidebarWidth}px` } : {}),
  } as CSSProperties;
  const projectTriggerBounds = projectMenuOpen ? projectTriggerRef.current?.getBoundingClientRect() : undefined;
  const projectMenuStyle = projectTriggerBounds
    ? {
      position: "fixed",
      top: `${projectTriggerBounds.bottom - 4}px`,
      left: `${projectTriggerBounds.left}px`,
      right: "auto",
      width: `${projectTriggerBounds.width}px`,
    } as CSSProperties
    : undefined;

  const openCommandPalette = useCallback(() => {
    commandInvokerRef.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setCommandPaletteOpen(true);
  }, []);
  const closeCommandPalette = useCallback(() => {
    setCommandPaletteOpen(false);
    const invoker = commandInvokerRef.current;
    commandInvokerRef.current = null;
    requestAnimationFrame(() => invoker?.focus());
  }, []);
  const openQuickAction = useCallback((agentId?: string) => {
    setQuickActionAgent(agentId);
    setQuickActionOpen(true);
  }, []);
  const launchOrConfigureAgent = useCallback(async (agentId: string) => {
    if (await props.launchAgent(agentId, providerShortcuts.find((item) => item.agentId === agentId)) === "configure") openQuickAction(agentId);
  }, [openQuickAction, props.launchAgent, providerShortcuts]);
  const configureAgent = (agentId: string) => {
    const capability = props.agentCapabilities.find((item) => item.agent_id === agentId);
    if (!capability) return;
    const saved = providerShortcuts.find((item) => item.agentId === agentId);
    const preset = readQuickActionPreset(agentId);
    setAgentShortcutEdit({ kind: "provider", shortcut: saved ?? {
      id: agentId, agentId, name: capability.label,
      icon: agentId === "claude" || agentId === "codex" ? agentId : "agent",
      model: preset?.model ?? capability.models[0] ?? "default",
      permission: preset?.permission ?? defaultAgentPermission(agentId),
      reasoning: preset?.reasoning ?? capability.reasoning[0] ?? "default",
    } });
  };
  const commands: ShellCommand[] = [
    {
      id: "launch.quickAction", title: "Open Quick Action", detail: "Compose a versioned prompt for an agent.", group: "Launch", keywords: ["shift", "prompt", "model"],
      disabled, perform: () => openQuickAction(),
    },
    {
      id: "project.add", title: "Add Project", detail: "Add a local folder to TermLoop.", group: "Project", keywords: ["new", "folder"],
      perform: props.openProjectDialog,
    },
    ...orderedProjects.map((project, index): ShellCommand => {
      const hint = projectShortcutLabel(index, platform);
      return {
        id: `project.switch.${project.id}`,
        title: `Switch to ${project.name}`,
        detail: project.id === props.selectedProject?.id
          ? `Current Project${project.connectionProfileName ? ` · ${project.connectionProfileName}` : ""}`
          : `${project.connectionProfileName ? `${project.connectionProfileName} · ` : ""}${project.folder_path}`,
        group: "Project",
        keywords: ["project", "switch", project.folder_path],
        ...(hint ? { shortcutHint: hint } : {}),
        perform: () => selectProject(project.id),
      };
    }),
    {
      id: "launch.terminal", title: "New Terminal", detail: "Launch in the selected Project.", group: "Launch", keywords: ["shell", "session"], shortcutId: "newTerminal",
      disabled, perform: props.launchTerminal,
    },
    {
      id: "launch.claude", title: "New Claude Session", detail: "Launch Claude in the selected Project.", group: "Launch", keywords: ["agent"],
      disabled, perform: () => launchOrConfigureAgent("claude"),
    },
    {
      id: "launch.codex", title: "New Codex Session", detail: "Launch Codex in the selected Project.", group: "Launch", keywords: ["agent"],
      disabled, perform: () => launchOrConfigureAgent("codex"),
    },
    {
      id: "view.agents", title: "Agents", detail: "Show all active agents in the sidebar.", group: "Session", keywords: ["active", "tab"], shortcutId: "agentsView",
      disabled: !props.selectedProject, perform: () => setWorkspaceView("agents"),
    },
    ...(allProjectsAvailable ? [{
      id: "view.allProjects", title: "All Projects", detail: "Show every Project's agents in the sidebar, grouped by Project or by state.", group: "Session", keywords: ["agents", "status", "across", "everywhere", "tab"], shortcutId: "allProjects",
      perform: () => setWorkspaceView("allProjects"),
    } satisfies ShellCommand] : []),
    {
      id: "view.searchAgents", title: "Search Agents", detail: allProjectsScope ? "Find an agent in any Project." : "Find an active agent in this Project.", group: "Session", keywords: ["find", "session", "filter", "jump"], shortcutId: "searchAgents",
      disabled: !allProjectsScope && !props.selectedProject,
      perform: () => {
        // Search lives on the agent rails, so another tab moves to Agents
        // first; the All Projects scope already shows its own rail.
        if (workspaceView !== "agents" && workspaceView !== "allProjects") setWorkspaceView("agents");
        setAgentSearchOpen(true);
        setAgentSearchFocusRequest((current) => current + 1);
      },
    },
    {
      id: "view.tasks", title: "Tasks", detail: "Show Tasks and Sessions in the sidebar.", group: "Session", keywords: ["overview", "tab"], shortcutId: "tasksView",
      disabled: !props.selectedProject, perform: () => setWorkspaceView("overview"),
    },
    {
      id: "view.steward", title: stewardSidebarOpen ? "Hide Steward" : "Show Steward", detail: "Open the Project Steward on the right while it is enabled.", group: "Session", keywords: ["assistant", "workers"], shortcutId: "steward",
      disabled: !props.selectedProject,
      // The shortcut only opens a Steward that is enabled for this Project.
      perform: async () => {
        const result = await props.assistantActions.getConfiguration().catch(() => undefined);
        if (result?.configuration?.enabled) toggleRightSidebar("steward");
      },
    },
    {
      id: "view.history", title: "Session History", detail: "Open inactive TermLoop Agents and local Claude or Codex conversations.", group: "Session", keywords: ["resume", "vault", "past"],
      disabled: !props.selectedProject, perform: () => setWorkspaceView("history"),
    },
    {
      id: "view.files", title: filesSidebar.open && filesSidebar.view === "files" ? "Hide Files Sidebar" : "Show Files Sidebar", detail: "Browse and search Project and Task files on the right.", group: "Session", keywords: ["explorer", "tree", "browse", "search", "open"],
      perform: toggleFilesSidebar,
    },
    {
      id: "view.sourceControl", title: filesSidebar.open && filesSidebar.view === "sourceControl" ? "Hide Source Control" : "Show Source Control", detail: "See staged, unstaged, and untracked changes on the right.", group: "Session", keywords: ["git", "changes", "status", "staged", "branch", "scm"], shortcutId: "sourceControl",
      perform: () => toggleRightSidebar("sourceControl"),
    },
    ...(props.pullRequestsAvailable ? [{
      id: "view.pullRequests", title: filesSidebar.open && filesSidebar.view === "pullRequests" ? "Hide Pull Requests" : "Show Pull Requests", detail: "See the Project repository's open pull requests on the right.", group: "Session", keywords: ["pr", "prs", "pull request", "review", "github", "azure"],
      perform: () => toggleRightSidebar("pullRequests"),
    } satisfies ShellCommand] : []),
    {
      id: "view.taskSettings", title: "Task Settings", detail: "Configure Task automation, Jira sources, and issues waiting to import.", group: "Session", keywords: ["jira", "sources", "import", "issues", "sync", "worktree", "automation", "settings"],
      disabled: !props.selectedProject, perform: () => openStagePage({ kind: "taskSettings" }),
    },
    ...props.projectSessions.map((session): ShellCommand => ({
      id: `session.focus.${session.id}`,
      title: `Focus ${sessionLabel(session)}`,
      detail: `${session.kind} · ${session.process.cwd}`,
      group: "Session",
      keywords: ["open", "navigate", session.process.agent_id ?? ""],
      perform: () => selectSession(session.id),
    })),
    {
      id: "session.rename",
      title: "Rename Selected Session",
      detail: props.selectedSession ? sessionLabel(props.selectedSession) : "Select a Session first.",
      group: "Session",
      keywords: ["name", "title", "agent", "terminal"],
      shortcutId: "renameSession",
      disabled: disabled || !props.selectedSession,
      perform: () => { if (props.selectedSession) setRenameSessionId(props.selectedSession.id); },
    },
    {
      id: "session.dismiss",
      title: props.selectedSession && sessionDismissCommand(props.selectedSession) === "close" ? "Remove Selected Session" : "Close Selected Session",
      detail: props.selectedSession ? `${sessionLabel(props.selectedSession)} · ${sessionDismissCommand(props.selectedSession) === "close" ? "Remove its stopped descriptor." : "End its process and remove the Session."}` : "Select a Session first.",
      group: "Session",
      keywords: ["stop", "close", "remove"],
      disabled: !props.selectedSession || !sessionDismissCommand(props.selectedSession),
      danger: true,
      perform: () => { if (props.selectedSession) void props.dismissSession(props.selectedSession.id); },
    },
    selectedAgentForkCommand(props.selectedSession, disabled || Boolean(props.selectedSession && props.forkingSessionIds.has(props.selectedSession.id)), props.forkSession, setProviderHistoryRepairSessionId),
    {
      id: "layout.splitRight", title: "Split Pane Right", detail: "Create an empty pane beside the active pane.", group: "Layout", keywords: ["horizontal"],
      disabled: !props.layout || layoutPanes.length >= MAX_LAYOUT_PANES, perform: () => props.splitActivePane("horizontal"),
    },
    {
      id: "layout.splitDown", title: "Split Pane Down", detail: "Create an empty pane below the active pane.", group: "Layout", keywords: ["vertical"],
      disabled: !props.layout || layoutPanes.length >= MAX_LAYOUT_PANES, perform: () => props.splitActivePane("vertical"),
    },
    {
      id: "layout.focusPrevious", title: "Focus Previous Pane", detail: "Cycle focus without detaching a Session.", group: "Layout", shortcutId: "focusPreviousPane",
      disabled: layoutPanes.length < 2, perform: () => props.focusRelativePane(-1),
    },
    {
      id: "layout.focusNext", title: "Focus Next Pane", detail: "Cycle focus without detaching a Session.", group: "Layout", shortcutId: "focusNextPane",
      disabled: layoutPanes.length < 2, perform: () => props.focusRelativePane(1),
    },
    {
      id: "layout.detach", title: "Detach Active Pane", detail: "Close the pane; its Session keeps running.", group: "Layout", keywords: ["close"],
      disabled: !props.layout, perform: () => { if (props.layout) props.closePane(props.layout.activePaneId); },
    },
    {
      id: "settings.keyboard", title: "Settings: Keyboard Shortcuts", detail: "Review shell-level shortcuts and focus behavior.", group: "Settings", keywords: ["keys", "hotkey"],
      perform: () => setShortcutSettingsOpen(true),
    },
  ];
  commandsRef.current = commands;
  projectsRef.current = orderedProjects;
  selectProjectRef.current = selectProject;

  useEffect(() => {
    const shortcutIds: readonly ShellShortcutId[] = ["newTerminal", "renameSession", "forkSession", "focusPreviousPane", "focusNextPane", "agentsView", "tasksView", "sourceControl", "steward", "allProjects", "searchAgents"];
    const keyDown = (event: KeyboardEvent) => {
      if (event.isComposing) return;
      if (matchesShellShortcut(event, "commandPalette", platform)) {
        if (shortcutsBlocked) { doubleShiftRef.current.reset(); return; }
        event.preventDefault();
        if (commandPaletteOpen) closeCommandPalette(); else openCommandPalette();
        return;
      }
      if (!shortcutsBlocked && !commandPaletteOpen && doubleShiftRef.current.keyDown(event)) {
        openQuickAction();
        return;
      }
      if (shortcutsBlocked || commandPaletteOpen) {
        doubleShiftRef.current.reset();
        return;
      }
      const projectIndex = projectShortcutIndex(event, platform);
      if (projectIndex !== undefined) {
        const project = projectsRef.current[projectIndex];
        if (!project) return;
        event.preventDefault();
        selectProjectRef.current(project.id);
        return;
      }
      const shortcutId = shortcutIds.find((candidate) => matchesShellShortcut(event, candidate, platform));
      const command = shortcutId ? commandsRef.current.find((candidate) => candidate.shortcutId === shortcutId) : undefined;
      if (!command || command.disabled) return;
      event.preventDefault();
      if (shortcutId === "forkSession" && event.repeat) return;
      void command.perform();
    };
    const keyUp = (event: KeyboardEvent) => doubleShiftRef.current.keyUp(event);
    window.addEventListener("keydown", keyDown);
    window.addEventListener("keyup", keyUp);
    return () => {
      window.removeEventListener("keydown", keyDown);
      window.removeEventListener("keyup", keyUp);
    };
  }, [shortcutsBlocked, closeCommandPalette, commandPaletteOpen, openCommandPalette, openQuickAction, platform]);
  useEffect(() => props.subscribeNativeShellShortcut((shortcut) => {
    doubleShiftRef.current.reset();
    if (shortcut === "pasteImage") {
      const session = props.selectedSession;
      if (!shortcutsBlocked && !commandPaletteOpen
        && session?.kind === "Agent" && session.lifecycle_state === "running") {
        void props.pasteSessionImage(session.id);
      }
      return;
    }
    if (shortcut === "quickAction") {
      if (!shortcutsBlocked && !commandPaletteOpen) openQuickAction();
      return;
    }
    if (shortcut === "commandPalette") {
      if (shortcutsBlocked) return;
      if (commandPaletteOpen) closeCommandPalette(); else openCommandPalette();
      return;
    }
    if (shortcutsBlocked || commandPaletteOpen) return;
    const projectIndex = nativeProjectShortcutIndex(shortcut);
    if (projectIndex !== undefined) {
      const project = projectsRef.current[projectIndex];
      if (project) selectProjectRef.current(project.id);
      return;
    }
    const shortcutId = nativeShellCommandId(shortcut);
    const command = shortcutId
      ? commandsRef.current.find((candidate) => candidate.shortcutId === shortcutId)
      : undefined;
    if (!command || command.disabled) return;
    void command.perform();
  }), [shortcutsBlocked, closeCommandPalette, commandPaletteOpen, openCommandPalette, openQuickAction, props.pasteSessionImage, props.selectedSession, props.subscribeNativeShellShortcut]);
  useEffect(() => {
    setRenameSessionId(undefined);
    setProjectMenuOpen(false);
    setEditProjectOpen(false);
    setDeleteProjectOpen(false);
    setSessionMenu(undefined);
    setChangesPresentation(undefined);
    setFilesPresentation(undefined);
    setBackgroundRelocations(new Map());
    setProvisionRequestedTaskId(undefined);
  }, [props.selectedProject?.id]);
  useEffect(() => {
    if (changesPresentation?.kind === "task" && !changesTask) setChangesPresentation(undefined);
  }, [changesPresentation, changesTask]);
  useEffect(() => {
    if (filesPresentation?.taskId && !filesTask) setFilesPresentation(undefined);
  }, [filesPresentation, filesTask]);
  useEffect(() => { if (sessionMenu && !menuSession) setSessionMenu(undefined); }, [sessionMenu, menuSession]);
  useEffect(() => {
    if (!projectMenuOpen) return;
    requestAnimationFrame(() => {
      const selected = projectMenuRef.current?.querySelector<HTMLButtonElement>('[data-project-selected="true"]');
      (selected ?? projectMenuRef.current?.querySelector<HTMLButtonElement>('button[role="menuitem"]:not(:disabled)'))?.focus();
    });
  }, [projectMenuOpen]);

  const closeSessionPane = (sessionId: string) => {
    const pane = layoutPanes.find((candidate) => candidate.sessionId === sessionId);
    if (pane) props.closePane(pane.id);
  };

  const closeProjectMenu = (restoreFocus = false) => {
    setProjectMenuOpen(false);
    if (restoreFocus) requestAnimationFrame(() => projectTriggerRef.current?.focus());
  };
  const handleProjectMenuKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      closeProjectMenu(true);
      return;
    }
    if (event.altKey && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
      const focused = event.currentTarget.ownerDocument.activeElement as HTMLElement | null;
      const projectId = focused?.dataset.projectOptionId;
      if (!projectId) return;
      event.preventDefault();
      applyProjectOrder(moveProjectBy(orderedProjects, projectOrder, projectId, event.key === "ArrowDown" ? 1 : -1));
      requestAnimationFrame(() => projectMenuRef.current?.querySelector<HTMLButtonElement>(`[data-project-option-id="${projectId}"]`)?.focus());
      return;
    }
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    const items = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('button[role="menuitem"]:not(:disabled)')];
    if (items.length === 0) return;
    event.preventDefault();
    const current = items.indexOf(event.currentTarget.ownerDocument.activeElement as HTMLButtonElement);
    const next = event.key === "Home" ? 0
      : event.key === "End" ? items.length - 1
        : event.key === "ArrowDown" ? (current + 1) % items.length
          : (current <= 0 ? items.length : current) - 1;
    items[next]?.focus();
  };

  const assistantProjectId = props.selectedProject?.id;
  const connectionTitle = isVersionMismatchMessage(props.connectionMessage)
    ? "Server version mismatch"
    : props.connection === "daemonUnavailable"
      ? "Server unavailable"
      : props.connection === "connecting"
        ? "Connecting to server…"
        : "Server connection lost";
  return (
    <ForkingSessionsContext.Provider value={props.forkingSessionIds}>
    <MuteWaitingContext.Provider value={props.muteWaiting}>
      {props.connection !== "connected" ? <div className="server-connection-alert" role="status">
        <div><strong>{connectionTitle}</strong><span>{props.connectionMessage ?? "TermLoop will keep retrying in the background."}</span></div>
        <button type="button" onClick={() => setSettingsPage("servers")}>Settings</button>
      </div> : null}
      <SidebarSessionDndProvider
        sessions={props.projectSessions.filter((session) => !isAssistantSession(session))}
        reorderSession={props.reorderSession}
        groupAgentSessions={groupAgentSessionsWithinScope}
        pinAgentSession={pinAgentSession}
        unpinAgentSession={props.unpinAgentSession}
        requestTaskRelocation={(sessionId, taskId) => {
          const targetTask = props.projectTasks.find((task) => task.id === taskId);
          if (!sessionsById.has(sessionId) || !targetTask) return false;
          /// The Session's own Task is not a destination; relocating in
          /// place would only restart the Agent in the same worktree.
          if (taskAttachedSessionIds([targetTask], sessionsById).has(sessionId)) return false;
          setRelocationSessionId(sessionId);
          setRelocationTaskId(taskId);
          setRelocationMode(undefined);
          return true;
        }}
        requestProjectRelocation={(sessionId) => {
          if (!attachedSessionIds.has(sessionId)) return false;
          setProjectRelocationSessionId(sessionId);
          return true;
        }}
        requestSplit={props.openSessionInSplitAtPane}
        draggingChanged={setSessionDragging}
      >
      <div className={`app-shell${rightColumnOpen ? " files-sidebar-open" : ""}`} style={appShellStyle}>
        <aside className="sidebar" aria-label="Projects and sessions">
          {showsWindowDragRegion(platform) && <div className="window-drag-region" aria-hidden="true" />}
          <header className="brand-row">
            <div className="brand-cluster">
              <div className="brand"><img className="brand-mark" src={brandMarkIcon} alt="" aria-hidden="true" /><strong>TermLoop</strong></div>
            </div>
            <div className="brand-actions"><button className="icon-button quiet" title="Command palette" aria-label="Open command palette" aria-keyshortcuts="Control+Shift+P Meta+Shift+P" onClick={openCommandPalette}><Icon name="search" /></button><button className="icon-button quiet" title="Add Project" aria-label="Add Project" onClick={props.openProjectDialog}><Icon name="add" /></button></div>
          </header>
          <ProjectCheckoutHeader
            allProjects={allProjectsScope}
            {...(props.selectedProject && !allProjectsScope
              ? { changes: { summary: props.projectWorktreeSummary, open: () => setChangesPresentation({ kind: "project" }) } }
              : {})}
          >
            <div className={`project-trigger-row${selectedSourceOffline ? " with-refresh" : ""}`}>
              <button
                ref={projectTriggerRef}
                id="project"
                className="project-trigger"
                type="button"
                aria-label="Current Project"
                aria-haspopup="menu"
                aria-expanded={projectMenuOpen}
                data-selected-project-id={allProjectsScope ? "" : props.selectedProject?.id ?? ""}
                data-all-projects-scope={allProjectsScope ? "true" : undefined}
                disabled={orderedProjects.length === 0}
                onClick={() => setProjectMenuOpen((open) => !open)}
                onKeyDown={(event) => {
                  if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
                  event.preventDefault();
                  setProjectMenuOpen(true);
                }}
              >
                {allProjectsScope ? <AllProjectsTriggerCopy summary={allProjectsSummary} /> : <>
                  <span className="project-avatar" aria-hidden="true">{props.selectedProject?.name.slice(0, 1).toUpperCase() ?? "–"}</span>
                  <span className="project-trigger-copy">
                    <strong id="project-title">{props.selectedProject?.name ?? "No Project"}</strong>
                    {showSettingsScope
                      ? <small>{scopeName}{selectedConnectionProfileId !== "local" ? " · Remote" : ""}{connectionStatusSuffix(props.selectedProject?.connectionState, props.selectedProject?.connectionMessage)}</small>
                      : null}
                  </span>
                </>}
                {!allProjectsScope && otherProjectsAttentionCount > 0
                  ? <span className="workspace-view-attention project-trigger-attention" role="img" aria-label={`${otherProjectsAttentionCount} agents in other Projects need you`} />
                  : null}
                <Icon name="chevronDown" />
              </button>
              {selectedSourceOffline && props.selectedProject && !allProjectsScope ? (
                <ProjectSourceRefreshButton
                  sourceName={props.selectedProject.connectionProfileName ?? props.selectedProject.name}
                  refresh={() => props.reconnectSource(selectedConnectionProfileId)}
                />
              ) : null}
            </div>
          </ProjectCheckoutHeader>
          <WorkspaceViewSwitch
            setupAgents={() => setSettingsPage("accounts")}
            view={workspaceView}
            disabled={disabled}
            agents={props.agentCapabilities}
            select={setWorkspaceView}
            launchTerminal={props.launchTerminal}
            launchAgent={launchOrConfigureAgent}
            providerShortcuts={providerShortcuts}
            configureAgent={configureAgent}
            shortcutLaunchers={{
              shortcuts: quickActionShortcuts,
              launch: (shortcut) => props.launchAgent(shortcut.agentId, shortcut),
              remove: (id) => setQuickActionShortcuts(removeQuickActionShortcut(id)),
              configure: (shortcut) => setAgentShortcutEdit({ kind: "saved", shortcut }),
            }}
            workflowLauncher={workspaceView === "agents" && props.selectedProject ? <WorkflowLaunchers
              key={`${props.selectedProject.connectionProfileId}:${props.selectedProject.id}`}
              project={props.selectedProject}
              configurations={props.workflowConfigurations}
              executions={props.workflowExecutions}
              agentProfiles={props.agentLibrary?.value?.profiles ?? []}
              launchable={!disabled}
              disabled={disabled}
              showLaunchers
              renderLaunchers={(button) => button}
              overlayContainer={props.overlayContainer}
              overlayVisibilityChanged={setProjectWorkflowOverlayOpen}
              edit={(configuration) => configuration ? openStagePage({ kind: "workflow", id: configuration.id }) : createWorkflow()}
              launch={props.launchProjectWorkflow}
              cancel={props.cancelWorkflowExecution}
              openSession={selectSession}
              sessionPresentation={(sessionId) => {
                const session = props.projectSessions.find((candidate) => candidate.id === sessionId);
                if (!session) return undefined;
                const state = sessionState(session, statusesById.get(sessionId), props.reviewReadySessionIds.has(sessionId));
                return { agentLabel: agentName(session), stateLabel: state.label ?? (state.id === "idle" ? "Idle" : state.id === "live" ? "Running" : "No status"), tone: state.tone };
              }}
            /> : undefined}
            setupDevServer={props.selectedProject && !devServerRun && !allProjectsScope ? () => setRunEditor("new") : undefined}
            runDevServer={props.selectedProject && devServerRun && !allProjectsScope ? {
              name: devServerRun.name,
              running: projectRunLive,
              edit: () => setRunEditor(devServerRun),
              start: () => {
                if (projectRunLive && projectRunSessionId) {
                  props.selectSession(projectRunSessionId);
                  return;
                }
                void props.launchProjectRun(props.selectedProject!.id, devServerRun.id, false);
              },
            } : undefined}
            attentionCount={activeAgentAttentionCount}
            taskAttentionCount={taskAttentionCount}
            allProjectsGrouping={allProjectsScope ? {
              groupBy: allProjectsMemory.groupBy,
              select: (groupBy) => updateAllProjectsMemory((current) => setAllProjectsGrouping(current, groupBy)),
            } : undefined}
            launchProjectName={allProjectsScope ? props.selectedProject?.name : undefined}
            viewAction={workspaceView === "overview"
                ? { label: "Create Task", icon: "add", disabled, run: () => setTaskCreateRequested(true) }
                : workspaceView === "agents" || workspaceView === "allProjects"
                  ? { label: agentSearchOpen ? "Close agent search" : workspaceView === "agents" ? "Search active agents" : "Search agents across all Projects", icon: "search", pressed: agentSearchOpen, run: () => setAgentSearchOpen((open) => !open) }
                  : undefined}
            settingsAction={workspaceView === "overview" && props.selectedProject
              ? { label: "Task Settings", icon: "settings", pressed: stagePage?.kind === "taskSettings", run: () => openStagePage({ kind: "taskSettings" }) }
              : undefined}
          />
          <div ref={sidebarScrollRef} className="sidebar-scroll">
          <WorkspaceRailCache visible={workspaceView === "overview"}><TaskRail
            projectId={props.selectedProject?.id}
            agentStarts={taskAgentStarts.views}
            retryAgentStart={taskAgentStarts.retry}
            dismissAgentStart={taskAgentStarts.dismiss}
            projectFolder={props.selectedProject?.folder_path}
            tasks={boardTasks}
            gitHostProjections={props.gitHostProjections}
            branchCommitSummaries={props.branchCommitSummaries}
            runConfigurations={props.runConfigurations}
            workflowConfigurations={props.workflowConfigurations}
            workflowExecutions={props.workflowExecutions}
            agentProfiles={props.agentLibrary?.value?.profiles ?? []}
            runRuntimes={props.runRuntimes}
            runStateRevision={props.runStateRevision}
            sessionsById={taskRailSessionsById}
            agentGroups={scopedAgentGroups}
            detachedRelationshipSessionIds={props.detachedRelationshipSessionIds}
            detachRelationship={props.detachAgentRelationship}
            renameAgentGroup={props.renameAgentGroup}
            ungroupAgentGroup={props.ungroupAgentGroup}
            statusesById={statusesById}
            reviewReadySessionIds={props.reviewReadySessionIds}
            selectedSessionId={props.selectedSession?.id}
            visibleSessionIds={props.visibleSessionIds}
            menuSessionId={sessionMenu?.sessionId}
            deletingTaskIds={props.deletingTaskIds}
            provisioningTaskIds={backgroundProvisioningTaskIds}
            selectSession={selectSession}
            openSessionMenu={openSessionMenu}
            dismissSession={dismissSession}
            resumeSession={retrySession}
            disabled={disabled}
            createTask={props.createTask}
            updateTask={props.updateTask}
            updateTaskDeveloperNotes={props.updateTaskDeveloperNotes}
            bindTaskBranch={props.bindTaskBranch}
            listProjectLocalBranches={props.listProjectLocalBranches}
            loadProjectTaskAutomation={props.taskSourceActions.getProjectAutomation}
            provisionTaskWorktree={props.provisionTaskWorktree}
            dismissTaskWorktreeProvisioning={props.dismissTaskWorktreeProvisioning}
            {...(connectionProfileIdOf(props.selectedProject) === "local"
              ? { revealTaskWorktree: props.revealTaskWorktree, openTaskWorktreeFile: props.openTaskWorktreeFile }
              : {})}
            inspectTaskWorktreeCleanup={props.inspectTaskWorktreeCleanup}
            refreshTask={props.refreshTask}
            openTaskChanges={(taskId, source) => setChangesPresentation({ kind: "task", taskId, source })}
            openTaskDetail={openTaskDetail}
            detailTaskId={detailTask?.id}
            taskHovered={stewardSidebarOpen ? setHoveredRailTaskId : undefined}
            taskClicked={setClickedRailTaskId}
            hoveredElsewhereTaskId={hoveredPlaybookTaskId}
            revealRequest={railRevealRequest}
            revealHandled={railRevealHandled}
            agentCapabilities={props.agentCapabilities}
            launchTaskTerminal={props.launchTaskTerminal}
            launchTaskAgent={props.launchTaskAgent}
            launchTaskWorkflow={props.launchTaskWorkflow}
            openWorkflowEditor={(workflowId, taskId) => workflowId ? openStagePage({ kind: "workflow", id: workflowId, ...(taskId ? { taskId } : {}) }) : createWorkflow(taskId)}
            runImprovement={props.runImprovement}
            setupRunImprovement={openRunImproverSetup}
            saveRunConfiguration={props.saveRunConfiguration}
            deleteRunConfiguration={props.deleteRunConfiguration}
            cancelWorkflowExecution={props.cancelWorkflowExecution}
            launchTaskRun={props.launchTaskRun}
            inspectTaskWorktreeRepair={props.inspectTaskWorktreeRepair}
            repairTaskWorktree={props.repairTaskWorktree}
            dismissTaskWorktreeRepair={props.dismissTaskWorktreeRepair}
            setTaskClosed={props.setTaskClosed}
            archivedTaskCount={archived.count}
            closeTaskAndWorktree={props.closeTaskAndWorktree}
            openExternal={props.openExternal}
            provisionRequestedTaskId={provisionRequestedTaskId}
            provisionRequestHandled={() => setProvisionRequestedTaskId(undefined)}
            createRequested={taskCreateRequested}
            createRequestHandled={() => setTaskCreateRequested(false)}
            overlayVisibilityChanged={setTaskRailOverlayOpen}
            overlayContainer={props.overlayContainer}
          /></WorkspaceRailCache><WorkspaceRailCache visible={workspaceView === "agents"}>
          <ActiveAgentRail
            sessions={props.projectSessions}
            searchOpen={agentSearchOpen}
            setSearchOpen={setAgentSearchOpen}
            searchFocusRequest={agentSearchFocusRequest}
            agentGroups={scopedAgentGroups}
            agentPins={props.agentPins}
            detachedRelationshipSessionIds={props.detachedRelationshipSessionIds}
            detachRelationship={props.detachAgentRelationship}
            renameAgentGroup={props.renameAgentGroup}
            ungroupAgentGroup={props.ungroupAgentGroup}
            projectFolder={props.selectedProject?.folder_path}
            selectedSession={props.selectedSession}
            visibleSessionIds={props.visibleSessionIds}
            statusesById={statusesById}
            rememberedActivityBySessionId={rememberedAgentActivityBySessionId}
            reviewReadySessionIds={props.reviewReadySessionIds}
            favoriteSessionIds={favoriteAgentSessionIds}
            taskAttachedSessionIds={attachedSessionIds}
            worktreeChangesBySessionId={worktreeChangesBySessionId}
            taskIdentityBySessionId={taskIdentityBySessionId}
            taskHovered={stewardSidebarOpen ? setHoveredRailTaskId : undefined}
            workflowsBySessionId={workflowsBySessionId}
            workflowAgentLabelsBySessionId={workflowAgentLabelsBySessionId}
            workflowGroupsBySessionId={workflowGroupsBySessionId}
            workflowActionsDisabled={projectActionDisabled}
            closeWorkflow={props.closeWorkflowAgents ? (executionId) => {
              const run = props.workflowExecutions.find((candidate) => candidate.id === executionId && candidate.projectId === props.selectedProject?.id);
              if (run) setWorkflowCloseTarget({ projectId: run.projectId, executionId, name: run.workflowName,
                agentCount: [...workflowGroupsBySessionId.values()].filter((group) => group.executionId === executionId).length });
            } : undefined}
            menuSessionId={sessionMenu?.sessionId}
            selectSession={selectSession}
            navigateSession={navigateSession}
            openSessionMenu={openSessionMenu}
            dismissSession={dismissSession}
            resumeSession={retrySession}
            archiveSession={(sessionId) => { void props.archiveSession(sessionId).then((failure) => { if (!failure) archived.reload(); }); }}
            toggleFavoriteSession={toggleFavoriteAgentSession}
            openTaskChanges={(taskId) => setChangesPresentation({ kind: "task", taskId, source: { kind: "local" } })}
            openExternal={(url) => { void props.openExternal(url); }}
            playbookEvaluations={(props.playbookRuntime?.evaluations ?? []).flatMap((evaluation) =>
              evaluation.mode === "taskAgentFork" && evaluation.sessionId && evaluation.sourceSessionId
                ? [{ sessionId: evaluation.sessionId, sourceSessionId: evaluation.sourceSessionId }]
                : [])}
            openQuickAction={disabled ? undefined : () => openQuickAction()}
          />
          </WorkspaceRailCache>{workspaceView === "allProjects" ? <AllProjectsRail
            projects={orderedProjects}
            sessions={props.allSessions ?? []}
            selectedProjectId={props.selectedProject?.id}
            selectedSession={props.selectedSession}
            visibleSessionIds={props.visibleSessionIds}
            statusesById={statusesById}
            reviewReadySessionIds={props.reviewReadySessionIds}
            favoriteSessionIds={allProjectsFavoriteSessionIds}
            rememberedActivityBySessionId={allProjectsRememberedActivity}
            groupBy={allProjectsMemory.groupBy}
            collapsedProjectIds={allProjectsMemory.collapsedProjectIds}
            toggleProjectGroup={(projectId) => updateAllProjectsMemory((current) => toggleAllProjectsGroup(current, projectId))}
            collapsedSections={allProjectsMemory.collapsedSections}
            toggleSection={(stateId) => updateAllProjectsMemory((current) => toggleAllProjectsSection(current, stateId))}
            menuSessionId={sessionMenu?.sessionId}
            openSession={openSessionAcrossProjects}
            openSessionMenu={openSessionMenu}
            dismissSession={dismissSession}
            resumeSession={retrySessionAcrossProjects}
            archiveSession={(sessionId) => { void props.archiveSession(sessionId).then((failure) => { if (!failure) archived.reload(); }); }}
            searchOpen={agentSearchOpen}
            setSearchOpen={setAgentSearchOpen}
            searchFocusRequest={agentSearchFocusRequest}
          /> : null}{workspaceView === "overview" || workspaceView === "agents" ? null : workspaceView === "history" ? <HistoryRail
            projectId={props.selectedProject?.id}
            projectPath={props.selectedProject?.folder_path}
            projectBranch={props.projectWorktreeSummary?.checked_out_branch}
            currentCwd={props.selectedSession?.process.cwd ?? props.selectedProject?.folder_path}
            sessions={props.projectSessions}
            archivedSessions={archived.sessions}
            deletedSessions={deleted.sessions}
            tasks={props.projectTasks}
            archivedTasks={archived.tasks}
            deletingTaskIds={props.deletingTaskIds}
            favoriteSessionIds={favoriteAgentSessionIds}
            termLoopHistoryLoading={archived.loading || deleted.loading}
            selectedSessionId={props.selectedSession?.id}
            disabled={disabled}
            load={props.loadSessionHistory}
            loadTermLoopPreview={props.loadSessionHistoryPreview}
            resumeExternal={props.resumeHistorySession}
            selectSession={selectSession}
            resumeSession={retrySession}
            restoreArchivedSession={archived.restoreSession}
            deleteArchivedSession={(sessionId) => {
              void props.deleteArchivedSession(sessionId).then((failure) => {
                if (failure) return;
                archived.reload();
                deleted.reload();
              });
            }}
            restoreDeletedSession={deleted.restore}
            restoreFolderPicker={{
              actions: {
                defaultRoot: () => props.defaultProjectsRoot(selectedConnectionProfileId),
                browse: (folderPath) => props.browseDirectory(selectedConnectionProfileId, folderPath),
                subscribeStatus: props.subscribeConnectionStatus,
              },
              sourceKey: selectedConnectionProfileId,
              pickLocalFolder: selectedConnectionProfileId === "local" ? props.pickLocalFolder : undefined,
            }}
            reopenTask={(taskId) => props.setTaskClosed(taskId, false)}
            restoreTask={archived.restore}
            inspectTaskWorktreeCleanup={props.inspectTaskWorktreeCleanup}
            deleteTask={deleteAnyTask}
            overlayVisibilityChanged={setHistoryRailOverlayOpen}
            overlayContainer={props.overlayContainer}
          /> : null}
          </div>
          {/* Terminals dock under the scrolling Agent rows so they keep one place as Agents come and go. */}
          <WorkspaceRailCache visible={workspaceView === "agents"}>
            <SessionRail
              sessions={looseSessions}
              selectedSession={props.selectedSession}
              visibleSessionIds={props.visibleSessionIds}
              menuSessionId={sessionMenu?.sessionId}
              selectSession={selectSession}
              navigateSession={navigateSession}
              openSessionMenu={openSessionMenu}
              dismissSession={dismissSession}
              resumeSession={retrySession}
              reorderSession={props.reorderSession}
              runRuntimes={props.runRuntimes}
              runConfigurations={props.runConfigurations}
              restartRun={props.selectedProject
                ? (configurationId) => props.launchProjectRun(props.selectedProject!.id, configurationId, true)
                : undefined}
              openExternal={props.openExternal}
            />
          </WorkspaceRailCache>
          {workspaceView === "agents" ? <SidebarShortcutTips platform={platform} scrollRef={sidebarScrollRef} /> : null}
          {props.appUpdate ? <UpdateNotice update={props.appUpdate} /> : null}
          <footer className="sidebar-footer">
            <div className="sidebar-footer-actions sidebar-footer-start">
              <div className="sidebar-footer-control"><button className="sidebar-footer-button settings-trigger" type="button" aria-describedby="sidebar-footer-settings-card" onClick={() => setSettingsPage("notifications")}><Icon name="settings" /><span className="settings-trigger-label">Settings</span></button><SidebarFooterHoverCard
                id="sidebar-footer-settings-card"
                eyebrow={showSettingsScope ? `Preferences · ${scopeName}` : "Preferences"}
                title="Settings"
                status="Appearance, notifications, updates, servers and mobile access."
                rows={showSettingsScope ? [{ label: "Computer", value: computerName }] : []}
                hint="Click to open"
              /></div>
            </div>
            <div className="sidebar-footer-center">{assistantProjectId ? <StewardPetHost
              projectId={assistantProjectId}
              refreshToken={props.assistantRefreshToken}
              sessions={props.projectSessions}
              agentStatuses={props.agentStatuses}
              compact
              setEnabled={async (enabled) => {
                const current = await props.assistantActions.getConfiguration();
                const configuration = current.configuration;
                if (!configuration) return;
                await props.assistantActions.setConfiguration(
                  configuration.agentId,
                  configuration.model,
                  configuration.permission,
                  configuration.reasoning,
                  enabled,
                  configuration.systemPrompt,
                  current.stateRevision,
                );
              }}
              userBusy={false}
              getSteward={props.assistantActions.getConfiguration}
              getPresence={props.assistantActions.getPresence}
              getPlaybook={props.assistantActions.getPlaybook}
              openPlaybookSetup={openPlaybookBuilder}
              listTranscript={props.assistantActions.listTranscript}
              respondToProposal={props.assistantActions.respondToProposal}
              acceptSuggestion={props.assistantActions.acceptSuggestion}
              listRuntime={props.assistantActions.listRoutineRuntime}
              openSteward={() => openAssistant({ kind: "steward", initialView: "terminal" })}
              dismissUtterance={() => undefined}
              openReference={() => openAssistant({ kind: "steward", initialView: "terminal" })}
            /> : null}</div>
            <div className="sidebar-footer-actions sidebar-footer-end">
              {props.agentConnections && props.switchAgentSessionAccount ? <AgentAccountSwitcher key={`accounts-${selectedConnectionProfileId}`} profileId={selectedConnectionProfileId} actions={props.agentConnections} sessions={props.computerSessions ?? props.projectSessions} agentStatuses={props.agentStatuses} switchSession={props.switchAgentSessionAccount} openSettings={() => setSettingsPage("accounts")} disabled={props.connection !== "connected" || selectedSourceOffline || selectedComputer?.scope === "readOnly" || selectedComputer?.enabled === false} /> : null}<KeepAwakePanel key={selectedConnectionProfileId} computerName={showSettingsScope ? computerName : undefined} scopeLabel={showSettingsScope ? scopeName : undefined} disabled={props.connection !== "connected" || selectedSourceOffline || selectedComputer?.scope === "readOnly" || selectedComputer?.enabled === false} load={props.loadKeepAwake} save={props.setKeepAwake} refreshToken={props.keepAwakeRefreshToken} />{!props.isPackaged ? <ErrorLogPanel entries={props.errorLog} clear={props.clearErrorLog} /> : null}
            </div>
          </footer>
        </aside>
        <SidebarResizeHandle
          width={sidebarWidth}
          resize={resizeSidebar}
          reset={() => {
            clearSidebarWidth();
            setSidebarWidth(sidebarMaximumWidth(window.innerWidth));
          }}
          draggingChanged={setSidebarDragging}
        />
        <section className="workspace" aria-label="Terminal workspace">
          {!assistantStageVisible && !stageDetailTask && !stagePage && props.selectedProject ? <SessionTabStrip
            sessions={props.projectSessions.filter((session) => !isAssistantSession(session))}
            selectedSessionId={props.selectedSession?.id}
            disabled={disabled}
            selectSession={selectSession}
            launchTerminal={props.launchTerminal}
          /> : null}
          <main className="terminal-stage" aria-label="Terminal panes">
            {assistantStageVisible && assistantSelection && props.selectedProject ? <StewardPanel
              projectId={props.selectedProject.id}
              projectName={props.selectedProject.name}
              selection={assistantSelection}
              refreshToken={props.assistantRefreshToken}
              agentCapabilities={props.agentCapabilities}
              playbookBuilderSessionId={builderSessionId}
              howItWorksOverlay={howItWorksOverlay}
              close={() => setAssistantSelection(undefined)}
              openTerminal={selectAssistantSession}
              openTermLoopInstructions={() => openPromptPage("runtime.steward.protected")}
              setupPromptImprovement={openPromptImproverSetup}
              renderTerminal={(sessionId) => <AssistantTerminalHost
                sessionId={sessionId}
                session={sessionsById.get(sessionId)}
                terminalPresentation={props.terminalPresentation}
                bindTerminalHost={props.bindTerminalHost}
                resumeSession={props.resumeSession}
                repairProviderHistory={setProviderHistoryRepairSessionId}
              />}
              {...props.assistantActions}
            /> : stageDetailTask ? renderTaskDetail(stageDetailTask) : stagePage?.kind === "workflow" && props.selectedProject ? (stagePage.id && !props.workflowConfigurations.some((configuration) => configuration.id === stagePage.id)
              ? <StageEditorPlaceholder label="Workflow template" error="This template is no longer available. Your draft has been kept; it cannot overwrite another template." loaded={false} close={() => setStagePage(undefined)} />
              : <WorkflowEditorPanel
              key={workflowDraftKey}
              projectId={props.selectedProject.id}
              configuration={stagePage.id
                ? props.workflowConfigurations.find((configuration) => configuration.id === stagePage.id)
                : undefined}
              stateRevision={props.workflowStateRevision}
              agentCapabilities={props.agentCapabilities}
              agentProfiles={props.agentLibrary?.value?.profiles ?? []}
              initialDraft={workflowDrafts.current.get(workflowDraftKey)}
              creator={props.workflowCreator ? {
                actions: props.workflowCreator,
                session: workflowCreatorSession(props.projectSessions, props.selectedProject.id, stagePage.id),
                unavailableReason: creatorUnavailableReason,
                reviewDraft: stagePage.reviewDraft ?? false,
                setup: (draft) => setImproverSetup({ kind: "workflowCreator", projectId: props.selectedProject!.id, scopeKey: workflowDraftKey,
                  target: { workflowId: stagePage.id, taskId: stagePage.taskId ?? null, draft } }),
                continue: async () => {
                  const context = workflowEditorContext.current;
                  const failure = await props.workflowCreator!.start(props.selectedProject!.id,
                    { workflowId: stagePage.id, taskId: stagePage.taskId ?? null, draft: null });
                  if (!failure && workflowEditorContext.current.key === context.key && workflowEditorContext.current.page === context.page) dismissStagePages();
                  return failure;
                },
              } : undefined}
              draftChanged={(draft) => {
                if (draft) workflowDrafts.current.set(workflowDraftKey, draft);
                else workflowDrafts.current.delete(workflowDraftKey);
              }}
              close={() => setStagePage(undefined)}
              save={props.saveWorkflowConfiguration}
              remove={props.deleteWorkflowConfiguration}
            />) : stagePage?.kind === "agent" && props.agentLibrary ? (
              props.agentLibrary.value && (!stagePage.id || props.agentLibrary.value.profiles.some((profile) => profile.id === stagePage.id)) ? <AgentProfilePanel
                scopeContext={settingsScope}
                key={`${props.selectedProject?.connectionProfileId}:${stagePage.id ?? "new"}:${Boolean(stagePage.duplicate)}`}
                profile={props.agentLibrary.value.profiles.find((profile) => profile.id === stagePage.id)}
                duplicate={Boolean(stagePage.duplicate)}
                library={props.agentLibrary}
                capabilities={props.agentCapabilities}
                canRun={Boolean(props.selectedProject) && props.agentCapabilities.some((capability) => capability.available && capability.quick_action_supported && ["codex", "claude"].includes(capability.agent_id))}
                open={(id) => openStagePage({ kind: "agent", id })}
                copy={(id) => openStagePage({ kind: "agent", id, duplicate: true })}
                run={(id) => { setQuickActionProfile(id); setQuickActionOpen(true); }}
                close={() => setStagePage(undefined)}
              /> : <StageEditorPlaceholder label="Agent" error={props.agentLibrary.error} loaded={Boolean(props.agentLibrary.value)} close={() => setStagePage(undefined)} />
            ) : stagePage?.kind === "skill" ? <SkillEditorPanel
              scopeContext={settingsScope}
              scope={stagePage.scope}
              key={stagePage.id}
              skillId={stagePage.id}
              load={props.loadSkillDefinition}
              save={props.saveSkillDefinition}
              close={() => setStagePage(undefined)}
            /> : stagePage?.kind === "contextFile" ? <ContextBankEditorPanel
              scopeContext={settingsScope}
              key={stagePage.id}
              fileId={stagePage.id}
              load={props.loadContextBankFile}
              save={props.saveContextBankFile}
              onSaved={() => setContextBankRefreshToken((current) => current + 1)}
              close={() => setStagePage(undefined)}
            /> : stagePage?.kind === "mcpTool" ? (stageMcpTool && mcpLibrary.value ? <McpToolPanel
              scopeContext={settingsScope}
              key={stageMcpTool.name}
              tool={stageMcpTool}
              stateRevision={mcpLibrary.value.stateRevision}
              update={props.updateMcpToolDescription}
              reset={props.resetMcpToolDescription}
              apply={mcpLibrary.set}
              reload={mcpLibrary.reload}
              close={() => setStagePage(undefined)}
            /> : <StageEditorPlaceholder
              label="MCP tool"
              error={mcpLibrary.error}
              loaded={Boolean(mcpLibrary.value)}
              close={() => setStagePage(undefined)}
            />) : stagePage?.kind === "taskSettings" && props.selectedProject ? <TaskSourcesPanel
              workflowConfigurations={props.workflowConfigurations}
              key={props.selectedProject.id}
              projectId={props.selectedProject.id}
              projectName={props.selectedProject.name}
              refreshToken={props.taskSourceRefreshToken}
              actions={props.taskSourceActions}
              agentCapabilities={props.agentCapabilities}
              openTask={(taskId) => { setWorkspaceView("overview"); openTaskDetail(taskId); }}
              openExternal={props.openExternal}
              close={() => setStagePage(undefined)}
            /> : stagePage?.kind === "prompt" ? (stagePrompt ? <PromptPanel
              scopeContext={settingsScope}
              key={stagePrompt.id}
              prompt={stagePrompt}
              update={props.updatePromptAsset}
              reset={props.resetPromptAsset}
              apply={promptLibrary.set}
              reload={promptLibrary.reload}
              close={() => setStagePage(undefined)}
            /> : <StageEditorPlaceholder
              label="Prompt"
              error={promptLibrary.error}
              loaded={Boolean(promptLibrary.value)}
              close={() => setStagePage(undefined)}
            />) : <>
            {props.selectedSession?.improver_target?.targetKind === "workflowDraft"
              && props.selectedSession.project_id === props.selectedProject?.id ? <div className="workflow-creator-return">
              <span><Icon name="sparkles" /><strong>Workflow Creator</strong><small>Proposals stay separate until you save them.</small></span>
              <button type="button" className="primary-button" onClick={() => openStagePage({ kind: "workflow", id: props.selectedSession!.improver_target!.targetId, reviewDraft: true })}>Review AI draft</button>
            </div> : null}
            {props.layout ? (
              <PaneTree
                node={props.layout.root}
                activePaneId={props.layout.activePaneId}
                sessions={sessionsById}
                terminalPresentation={props.terminalPresentation}
                bindTerminalHost={props.bindTerminalHost}
                focusPane={props.focusPane}
                resizeSplit={props.resizeLayoutSplit}
                closePane={props.closePane}
                clearPane={props.clearPane}
                terminalResizeOwner={props.terminalResizeOwner}
                launchTerminal={props.launchTerminal}
                resumeSession={props.resumeSession}
                repairProviderHistory={setProviderHistoryRepairSessionId}
                closeSession={props.closeSession}
              />
            ) : <EmptyWorkspace hasProject={Boolean(props.selectedProject)} connected={props.connection === "connected"} addProject={props.openProjectDialog} launchTerminal={props.launchTerminal} />}
            </>}
            {/* Sits outside the stage's own branch so a diff opened from the
                Task detail page covers that page and closes back onto it,
                rather than throwing the reader out to the terminal. Opening the
                Steward already dismisses it, so it never stacks on that panel. */}
            {editorVisible && editorSubject ? <FileEditorOverlay
              key={`${editorSubject.projectId}:${editorSubject.taskId ?? "project"}:${filesRootIdentity}`}
              subject={editorSubject}
              editor={fileEditor.editor}
              snapshot={fileEditor.snapshot}
              readOnly={selectedComputer?.scope === "readOnly"}
              hide={() => setEditorShown(false)}
              closeTab={closeEditorTab}
            /> : null}
            {changesSubject ? (
              <ChangesOverlay
                key={`${props.selectedProject?.connectionProfileId}:${changesSubject.kind}:${changesSubject.id}`}
                subject={changesSubject}
                connectionProfileId={props.selectedProject?.connectionProfileId}
                initialSource={changesPresentation?.source ?? { kind: "local" }}
                close={closeChanges}
                list={changesSubject.kind === "project" ? props.listProjectWorktreeChanges : props.listTaskWorktreeChanges}
                diff={changesSubject.kind === "project" ? props.getProjectWorktreeDiff : props.getTaskWorktreeDiff}
                preImage={changesSubject.kind === "project" ? props.getProjectWorktreePreImage : props.getTaskWorktreePreImage}
                listCommits={props.listTaskBranchCommits}
                listCommitChanges={props.listTaskBranchCommitChanges}
                commitDiff={props.getTaskBranchCommitDiff}
                commitPreImage={props.getTaskBranchCommitPreImage}
                gitHostProjection={changesGitHostProjection}
                listPullRequestChanges={props.listTaskPullRequestChanges}
                pullRequestDiff={props.getTaskPullRequestDiff}
                agentSessions={changesAgentSessions}
                sendReviewNotes={changesSubject.kind === "project" ? props.sendProjectReviewNotes : props.sendTaskReviewNotes}
                editing={reviewEditorSubject ? { ...reviewEditor, readOnly: selectedComputer?.scope === "readOnly" } : undefined}
                windowControlsInset={showsWindowDragRegion(platform)}
              />
            ) : null}
          </main>
        </section>
        {rightColumnOpen ? <>
          <FilesSidebarResizeHandle
            width={filesSidebarWidth}
            maximum={filesSidebarMaximumWidth(window.innerWidth, sidebarWidth)}
            resize={resizeFilesSidebar}
            reset={() => updateFilesSidebar({ width: FILES_SIDEBAR_DEFAULT_WIDTH })}
            draggingChanged={setSidebarDragging}
          />
          {dockedDetailTask ? <aside className="files-sidebar task-detail-sidebar" aria-label="Task details">{renderTaskDetail(dockedDetailTask)}</aside> : filesSidebar.view === "agents" || filesSidebar.view === "skills" || filesSidebar.view === "context" ? <aside className="files-sidebar library-sidebar" aria-label={rightSidebarLabel(filesSidebar.view)}>
            <header className="files-sidebar-header">
              <h2>{rightSidebarLabel(filesSidebar.view)}</h2>
              <button type="button" className="icon-button quiet" aria-label={`Close ${rightSidebarLabel(filesSidebar.view)} sidebar`} title={`Close ${rightSidebarLabel(filesSidebar.view)} sidebar`} onClick={() => updateFilesSidebar({ open: false })}><Icon name="close" /></button>
            </header>
            <div className="files-sidebar-body">
              <LibraryScopeHeader section={filesSidebar.view} context={settingsScope} />
              {filesSidebar.view === "skills" ? <SkillsRail
                key={props.selectedProject?.id ?? "global"}
                load={props.loadSkillCatalog}
                setDeployment={props.setSkillDeployment}
                connectionProfiles={props.connectionProfiles}
                listRemoteComputers={props.listRemoteSkillComputers}
                loadRemoteCatalog={props.loadRemoteSkillCatalog}
                createRemoteSkill={props.createRemoteSkill}
                openEditor={(skillId, scope) => openStagePage({ kind: "skill", id: skillId, scope })}
                improveSkill={props.selectedProject
                  ? (skillId, name) => openSettingsImproverSetup(
                    { kind: "skill", id: skillId, name: null, path: null, content: null },
                    `${name} skill`,
                  )
                  : undefined}
                disabled={disabled}
              /> : filesSidebar.view === "context" ? <ContextBankRail
                projectOpen={Boolean(props.selectedProject)}
                load={props.loadContextBankCatalog}
                refreshToken={contextBankRefreshToken}
                selectedFileId={stagePage?.kind === "contextFile" ? stagePage.id : undefined}
                openFile={(fileId) => openStagePage({ kind: "contextFile", id: fileId })}
                resolveConflict={props.resolveContextBankSiblingConflict}
              /> : props.agentLibrary ? <AgentsRail
                library={props.agentLibrary}
                selectedId={stagePage?.kind === "agent" ? stagePage.id : undefined}
                open={(id) => openStagePage({ kind: "agent", id })}
                create={() => openStagePage({ kind: "agent" })}
                creator={{
                  available: Boolean(props.selectedProject && props.startAgentCreator),
                  start: async () => {
                    const failure = await props.startAgentCreator?.();
                    if (!failure) dismissStagePages();
                    return failure;
                  },
                  setup: () => { if (props.selectedProject) setImproverSetup({ kind: "agentCreator", projectId: props.selectedProject.id }); },
                }}
              /> : null}
            </div>
          </aside> : filesSidebar.view === "steward" ? <aside className="files-sidebar steward-sidebar" aria-label="Steward">
            <header className="files-sidebar-header">
              <h2>Steward</h2>
              <button type="button" className="icon-button quiet" aria-label="Close Steward sidebar" title="Close Steward sidebar" onClick={() => updateFilesSidebar({ open: false })}><Icon name="close" /></button>
            </header>
            <div className="files-sidebar-body">{assistantProjectId ? <AssistantRail
            projectId={assistantProjectId}
            refreshToken={props.assistantRefreshToken}
            sessions={props.projectSessions}
            statusesById={statusesById}
            tasks={props.projectTasks}
            playbookRuntime={props.playbookRuntime}
            disabled={disabled}
            selectedSessionId={props.selectedSession?.id}
            selection={assistantSelection}
            agentCapabilities={props.agentCapabilities}
            getSteward={props.assistantActions.getConfiguration}
            setSteward={props.assistantActions.setConfiguration}
            deleteSteward={props.assistantActions.deleteConfiguration}
            listRoutines={props.assistantActions.listRoutines}
            listRuntime={props.assistantActions.listRoutineRuntime}
            getPlaybook={props.assistantActions.getPlaybook}
            updatePlaybook={props.assistantActions.updatePlaybook}
            setPlaybookTaskPosition={props.assistantActions.setPlaybookTaskPosition}
            runRoutineNow={props.assistantActions.runRoutineNow}
            createRoutine={props.assistantActions.createRoutine}
            updateRoutine={props.assistantActions.updateRoutine}
            deleteRoutine={props.assistantActions.deleteRoutine}
            improvement={props.assistantActions.promptImprovement}
            setupPromptImprovement={openPromptImproverSetup}
            restartSteward={props.assistantActions.restartSteward}
            selectSession={selectAssistantSession}
            openImproverTerminal={openImproverTerminal}
            dismissImproverSession={dismissSession}
            openTask={revealTaskInRail}
            highlightedTaskId={hoveredRailTaskId ?? clickedRailTaskId}
            taskHovered={setHoveredPlaybookTaskId}
            saveTaskNotes={props.updateTaskDeveloperNotes}
            loadTaskTimeline={props.assistantActions.getTaskTimeline}
            taskDecisionActions={props.assistantActions}
            closeTask={{
              inspect: props.inspectTaskWorktreeCleanup,
              closeTaskAndWorktree: props.closeTaskAndWorktree,
              busyTaskIds: props.deletingTaskIds,
              overlayContainer: props.overlayContainer,
              overlayVisibilityChanged: setPlaybookOverlayOpen,
            }}
            howItWorksOverlay={howItWorksOverlay}
            openDetails={openAssistant}
          /> : <p className="assistant-empty">Select a Project to configure assistants.</p>}</div>
          </aside> : filesSidebar.view === "pullRequests" ? <PullRequestsSidebar
            key={props.selectedProject?.id ?? ""}
            projectId={props.selectedProject?.id}
            load={props.loadRepositoryPullRequests}
            openExternal={(url) => { void props.openExternal(url); }}
            close={() => updateFilesSidebar({ open: false })}
            unavailable={Boolean(props.selectedProject) && disabled}
          /> : filesSidebar.view === "sourceControl" ? <SourceControlSidebar
            key={sourceControlSubject ? `${sourceControlSubject.projectId}:${sourceControlSubject.taskId ?? ""}` : ""}
            subject={sourceControlSubject}
            projectName={props.selectedProject?.name}
            tasks={props.projectTasks.filter((task) => task.worktree)}
            selectedTaskId={filesTask?.id ?? null}
            snapshot={sourceControl.snapshot}
            actions={sourceControl.status}
            autoPull={sourceControlAutoPull}
            setAutoPull={setSourceControlAutoPull}
            selectRoot={(taskId) => openFiles(taskId, "sourceControl")}
            openChange={(entry) => openSourceControlChanges({ kind: "local", entry: { path: entry.display_path, side: entry.side } })}
            openAll={() => openSourceControlChanges({ kind: "local" })}
            close={() => updateFilesSidebar({ open: false })}
            unavailable={Boolean(props.selectedProject) && disabled}
          /> : <FilesSidebar
            subject={filesSubject}
            projectName={props.selectedProject?.name}
            tasks={props.projectTasks.filter((task) => task.worktree)}
            browser={files.browser}
            snapshot={files.snapshot}
            selectRoot={openFiles}
            selectedPath={editorVisible ? fileEditor.snapshot.active : undefined}
            openFile={openFile}
            dismiss={() => setEditorShown(false)}
            close={() => updateFilesSidebar({ open: false })}
            unavailable={Boolean(props.selectedProject) && disabled}
          />}
        </> : null}
        <RightActivityBar open={filesSidebar.open && !dockedDetailTask} view={filesSidebar.view} hidden={props.pullRequestsAvailable ? [] : ["pullRequests"]} select={toggleRightSidebar} />
      </div>
      </SidebarSessionDndProvider>
      <OverlayPortal container={props.overlayContainer}>
      {projectMenuOpen ? (
        <>
          <button className="project-menu-backdrop" type="button" tabIndex={-1} aria-hidden="true" onClick={() => closeProjectMenu()} />
          <div ref={projectMenuRef} className="project-menu" style={projectMenuStyle} role="menu" aria-label="Project menu" onKeyDown={handleProjectMenuKeyDown}>
            {allProjectsAvailable ? <>
              <AllProjectsMenuItem
                selected={allProjectsScope}
                waitingCount={otherProjectsAttentionCount}
                shortcut={shortcutLabel("allProjects", platform)}
                select={() => { setWorkspaceView("allProjects"); closeProjectMenu(true); }}
              />
              <div className="project-menu-divider" role="separator" />
            </> : null}
            <ProjectMenuList
              projects={orderedProjects}
              groups={projectSourceGroups}
              showGroups={showProjectSourceGroups}
              selectedProjectId={allProjectsScope ? undefined : props.selectedProject?.id}
              platform={platform}
              select={(projectId) => { leaveAllProjects(); selectProject(projectId); closeProjectMenu(true); }}
              reorder={reorderProject}
            />
            {allProjectsScope ? null : <>
              <div className="project-menu-divider" role="separator" />
              <button type="button" role="menuitem" disabled={projectActionDisabled} onClick={() => { closeProjectMenu(); openStagePage({ kind: "taskSettings" }); }}><Icon name="settings" /><span className="project-menu-label">Task Settings</span></button>
              <button type="button" role="menuitem" disabled={projectActionDisabled} onClick={() => { closeProjectMenu(); setEditProjectOpen(true); }}><Icon name="edit" /><span className="project-menu-label">Edit Project</span></button>
              <button type="button" role="menuitem" className="danger" disabled={projectActionDisabled} onClick={() => { closeProjectMenu(); setDeleteProjectOpen(true); }}><Icon name="trash" /><span className="project-menu-label">Delete Project</span></button>
            </>}
          </div>
        </>
      ) : null}
      <ProjectDialog
        open={props.projectDialogOpen}
        close={props.closeProjectDialog}
        projects={orderedProjects}
        listProfiles={props.listConnectionProfiles}
        subscribeConnectionStatus={props.subscribeConnectionStatus}
        defaultProjectsRoot={props.defaultProjectsRoot}
        browseDirectory={props.browseDirectory}
        createProject={props.createProject}
        pickLocalFolder={props.pickLocalFolder}
      />
      {editProjectOpen && props.selectedProject ? <ProjectDetailsDialog
        key={props.selectedProject.id}
        project={props.selectedProject}
        projects={orderedProjects}
        close={() => setEditProjectOpen(false)}
        defaultProjectsRoot={() => props.defaultProjectsRoot(props.selectedProject?.connectionProfileId ?? "local")}
        actions={{
          defaultRoot: () => props.defaultProjectsRoot(props.selectedProject?.connectionProfileId ?? "local"),
          browse: (folderPath) => props.browseDirectory(props.selectedProject?.connectionProfileId ?? "local", folderPath),
          subscribeStatus: props.subscribeConnectionStatus,
        }}
        updateProject={props.updateProject}
        pickLocalFolder={props.pickLocalFolder}
      /> : null}
      {deleteProjectOpen && props.selectedProject ? <DeleteProjectDialog
        key={props.selectedProject.id}
        project={props.selectedProject}
        tasks={[...props.projectTasks, ...archived.tasks]}
        tasksLoading={archived.loading}
        close={() => setDeleteProjectOpen(false)}
        deleteProject={props.deleteProject}
        inspectTaskWorktreeCleanup={props.inspectTaskWorktreeCleanup}
        deleteBlockingTask={deleteAnyTask}
        reviewTasks={() => { setDeleteProjectOpen(false); setWorkspaceView("overview"); }}
      /> : null}
      {renameTarget ? <RenameSessionDialog session={renameTarget} close={() => setRenameSessionId(undefined)} rename={(name) => props.renameSession(renameTarget.id, name)} /> : null}
      {providerHistoryRepairSession ? <ProviderHistoryRepairDialog
        session={providerHistoryRepairSession}
        repair={props.repairProviderHistory}
        close={() => setProviderHistoryRepairSessionId(undefined)}
      /> : null}
      {workflowCloseTarget && props.closeWorkflowAgents ? <WorkflowCloseDialog
        key={`${workflowCloseTarget.projectId}:${workflowCloseTarget.executionId}`}
        target={workflowCloseTarget}
        submit={props.closeWorkflowAgents}
        close={() => setWorkflowCloseTarget((current) => current === workflowCloseTarget ? undefined : current)}
      /> : null}
      {commandPaletteOpen ? <CommandPalette commands={commands} platform={platform} close={closeCommandPalette} /> : null}
      {quickActionOpen ? <QuickActionComposer
        projects={orderedProjects.filter((project) => (
          project.connectionProfileId === props.selectedProject?.connectionProfileId
        ))}
        selectedProject={props.selectedProject}
        confirmProject={workspaceView === "allProjects"}
        tasks={props.projectTasks}
        loadTasks={props.loadProjectTasks}
        capabilities={props.agentCapabilities}
        profiles={props.agentLibrary?.value?.profiles ?? props.agentProfiles}
        libraryProfiles={props.agentLibrary?.value?.profiles ?? []}
        initialTemplateRef={quickActionProfile}
        manageAgents={() => { setQuickActionOpen(false); setQuickActionProfile(undefined); updateFilesSidebar({ open: true, view: "agents" }); props.agentLibrary?.reload(); }}
        openAgentAccounts={props.agentConnections ? () => { setQuickActionOpen(false); setQuickActionAgent(undefined); setQuickActionProfile(undefined); setSettingsPage("accounts"); } : undefined}
        {...(quickActionAgent ? { initialAgent: quickActionAgent } : {})}
        droppedFilePath={props.droppedFilePath}
        pasteImage={props.pasteQuickActionImage}
        restoreImage={props.restoreQuickActionImage}
        discardImage={props.discardQuickActionImage}
        loadAccounts={props.loadAgentAccounts}
        jiraTaskSourceAvailable={props.jiraTaskSourceAvailable}
        jiraImport={{
          actions: props.taskSourceActions,
          workflows: props.workflowConfigurations,
          openTask: (taskId) => { setWorkspaceView("overview"); openTaskDetail(taskId); },
        }}
        preview={props.previewQuickAction}
        launch={props.launchQuickAction}
        createShortcut={(draft) => setQuickActionShortcuts(saveQuickActionShortcut(draft))}
        close={() => { setQuickActionOpen(false); setQuickActionAgent(undefined); setQuickActionProfile(undefined); }}
      /> : null}
      {agentShortcutEdit ? <AgentShortcutSettings
        shortcut={agentShortcutEdit.shortcut}
        capabilities={props.agentCapabilities}
        fixedProvider={agentShortcutEdit.kind === "provider"}
        save={(draft) => {
          if (agentShortcutEdit.kind === "provider") setProviderShortcuts(saveProviderShortcut(draft));
          else setQuickActionShortcuts(updateQuickActionShortcut(agentShortcutEdit.shortcut.id, draft));
        }}
        close={() => setAgentShortcutEdit(undefined)}
      /> : null}
      {improverSetup && props.selectedProject && (improverSetup.kind !== "workflowCreator" || improverSetup.scopeKey === workflowDraftKey) ? <AgentSetupDialog
        project={props.selectedProject}
        title={improverSetupTitle(improverSetup)}
        capabilities={props.agentCapabilities}
        start={async (selection, options) => {
          const context = workflowEditorContext.current;
          const failure = improverSetup.kind === "workflowCreator"
            ? await (props.workflowCreator?.start(improverSetup.projectId, improverSetup.target, selection, options) ?? Promise.resolve("Workflow Creator is unavailable."))
            : improverSetup.kind === "agentCreator"
            ? await (props.startAgentCreator?.(selection, options) ?? Promise.resolve("Agent Creator is unavailable."))
            : improverSetup.kind === "prompt"
            ? await (props.assistantActions.promptImprovement?.start(improverSetup.target, selection, options)
              ?? Promise.resolve("Prompt improvement is unavailable."))
            : improverSetup.kind === "settings"
              ? await props.settingsImprovement.start(improverSetup.target, selection, options)
              : await props.runImprovement.start(improverSetup.projectId, improverSetup.target, selection, options);
          if (!failure && (improverSetup.kind === "agentCreator" || (improverSetup.kind === "workflowCreator"
            && workflowEditorContext.current.key === context.key && workflowEditorContext.current.page === context.page))) dismissStagePages();
          if (!failure && improverSetup.kind === "prompt" && improverSetup.target.surface === "playbook") {
            openPlaybookBuilder();
          }
          return failure;
        }}
        close={() => setImproverSetup((current) => current === improverSetup ? undefined : current)}
      /> : null}
      {shortcutSettingsOpen ? <KeyboardShortcutsDialog platform={platform} close={() => setShortcutSettingsOpen(false)} /> : null}
      {runEditor && props.selectedProject ? <RunEditorDialog
        projectId={props.selectedProject.id}
        {...(runEditor === "new" ? { seed: DEV_SERVER_SEED } : { configuration: runEditor })}
        improvement={props.runImprovement}
        setupImprovement={openRunImproverSetup}
        stateRevision={props.runStateRevision}
        canRun={false}
        close={() => setRunEditor(undefined)}
        save={props.saveRunConfiguration}
        remove={props.deleteRunConfiguration}
        run={async () => undefined}
      /> : null}
      {settingsPage ? <SettingsDialog
        initialPage={settingsPage}
        platform={platform}
        showScope={showSettingsScope}
        localComputerName={localComputerName}
        keepAwake={props.computerKeepAwake}
        mobile={{ prepare: props.prepareMobileAccess, loadVoiceSettings: props.loadVoiceSettings, saveVoiceCredentials: props.saveVoiceCredentials }}
        update={props.appUpdate}
        integrations={props.integrationActions ? {
          actions: props.integrationActions,
          openTaskSettings: props.selectedProject ? () => openStagePage({ kind: "taskSettings" }) : undefined,
        } : undefined}
        agentSettings={props.agentForkSettingsActions}
        prepareRemoteMobileAccess={props.prepareRemoteMobileAccess}
        appearancePreference={selectedAppearancePreference}
        changeAppearancePreference={setAppearancePreference}
        loadNotificationPreferences={props.loadNotificationPreferences}
        saveNotificationPreferences={props.saveNotificationPreferences}
        launchAtLogin={props.launchAtLogin}
        telemetry={props.telemetry}
        agentConnections={props.agentConnections}
        initialProfileId={selectedConnectionProfileId}
        list={props.listConnectionProfiles}
        reconnect={props.reconnectSource}
        connect={props.connectConnectionProfile}
        {...(props.sshSetup ? { sshSetup: props.sshSetup } : {})}
        setEnabled={props.setConnectionProfileEnabled}
        remove={props.removeConnectionProfile}
        subscribeStatus={props.subscribeConnectionStatus}
        discoverTailscaleServers={props.discoverTailscaleServers}
        hostStatus={props.remoteHostStatus}
        enableHost={props.enableRemoteHost}
        disableHost={props.disableRemoteHost}
        close={() => setSettingsPage(undefined)}
      /> : null}
      {sessionMenu && menuSession ? (
        <SessionContextMenu
          state={sessionMenu}
          session={menuSession}
          visible={props.visibleSessionIds.has(menuSession.id)}
          canSplit={layoutPanes.length < MAX_LAYOUT_PANES}
          closeMenu={() => {
            const invoker = sessionMenu.invoker;
            setSessionMenu(undefined);
            requestAnimationFrame(() => invoker.focus());
          }}
          openHere={() => selectSession(menuSession.id)}
          openInSplit={(direction) => props.openSessionInSplit(menuSession.id, direction)}
          focus={() => selectSession(menuSession.id)}
          closePane={() => closeSessionPane(menuSession.id)}
          rename={() => setRenameSessionId(menuSession.id)}
          forkSession={() => {
            void props.forkSession(menuSession.id).then((requiresRepair) => {
              if (requiresRepair) setProviderHistoryRepairSessionId(menuSession.id);
            });
          }}
          repairProviderHistory={menuSession.resume_failure_reason === "providerHistoryDamaged"
            ? () => setProviderHistoryRepairSessionId(menuSession.id)
            : undefined}
          refreshAgent={menuAgentActions ? () => void props.restartAgent(menuSession.id) : undefined}
          agentActions={menuAgentActions}
          runDevServer={menuRunDevServer}
          relocateSession={isTaskRelocationDragCandidate(menuSession)
            && !attachedSessionIds.has(menuSession.id)
            && !isAssistantSession(menuSession)
            ? () => {
              setRelocationTaskId(undefined);
              setRelocationMode(undefined);
              setRelocationSessionId(menuSession.id);
            }
            : undefined}
          relocateToProject={isProjectRelocationDragCandidate(menuSession)
            && attachedSessionIds.has(menuSession.id)
            && !isAssistantSession(menuSession)
            ? () => setProjectRelocationSessionId(menuSession.id)
            : undefined}
          pinActions={workspaceView === "agents" && menuSession.kind === "Agent" && !workflowGroupsBySessionId.has(menuSession.id)
            ? {
              pinned: props.agentPins.top.includes(menuSession.id) || props.agentPins.bottom.includes(menuSession.id),
              pin: (edge) => { pinAgentSession(menuSession.id, edge); },
              unpin: () => { props.unpinAgentSession(menuSession.id); },
            }
            : undefined}
          copySessionId={() => void props.copySessionId(menuSession.id)}
          dismissSession={() => void props.dismissSession(menuSession.id)}
        />
      ) : null}
      {relocationSession ? <SessionRelocationDialog
        session={relocationSession}
        tasks={props.projectTasks}
        initialTaskId={relocationTaskId}
        initialMode={relocationMode}
        close={() => {
          setRelocationSessionId(undefined);
          setRelocationTaskId(undefined);
          setRelocationMode(undefined);
        }}
        preview={props.previewSessionRelocation}
        relocate={props.relocateSession}
        repairProviderHistory={() => setProviderHistoryRepairSessionId(relocationSession.id)}
        taskCreation={props.selectedProject?.folder_path.trim() ? {
          projectId: props.selectedProject.id,
          repositoryPath: props.selectedProject.folder_path,
          createTask: props.createTask,
          listBranches: props.listProjectLocalBranches,
          beginProvisioning: (params, mode) => beginBackgroundRelocation(relocationSession.id, params, mode),
        } : undefined}
        provision={(taskId) => {
          setProvisionRequestedTaskId(taskId);
        }}
      /> : null}
      {projectRelocationSession && props.selectedProject ? <SessionProjectRelocationDialog
        session={projectRelocationSession}
        project={props.selectedProject}
        close={() => setProjectRelocationSessionId(undefined)}
        preview={props.previewSessionProjectRelocation}
        relocate={props.relocateSessionToProject}
        repairProviderHistory={() => setProviderHistoryRepairSessionId(projectRelocationSession.id)}
      /> : null}
      {props.jiraTaskProposals ? <JiraTaskProposalCards
        sessions={props.projectSessions}
        selectedSessionId={props.selectedSession?.id}
        reportOverlay={setJiraProposalOverlayOpen}
        actions={props.jiraTaskProposals}
        selectSession={selectSession}
        started={(session, { approval, summary, kickoffMessage }) => {
          const { issueKey, taskId, startWith } = approval;
          if (startWith === "none" || !taskId) {
            props.reportMessage?.(taskId ? `Created ${issueKey} and linked it to the agent's Task.` : `Created ${issueKey}.`);
            return;
          }
          const project = props.selectedProject;
          if (!project || project.id !== session.project_id || !project.folder_path.trim()) return;
          const failed = (reason: string) => props.reportMessage?.(`${issueKey} was created, but its Task could not start: ${reason}`);
          void props.listProjectLocalBranches(project.id).then(async (branches) => {
            const params = jiraTaskWorktreeParams(project.id, project.folder_path, taskId, issueKey, summary, branches);
            if (typeof params === "string") return failed(params);
            if (startWith === "relocate") return beginBackgroundRelocation(session.id, params, "resume");
            const provisioning = await props.provisionTaskWorktree(params);
            if (provisioning) return failed(provisioning);
            const agentId = session.process.agent_id;
            // The new worktree is launchable only once core has observed it,
            // so the start waits for that and stays retryable on the card.
            taskAgentStarts.begin(taskId, startWith, issueKey, async () => startWith === "fork"
              ? props.jiraTaskProposals!.forkIntoTask(session.id, taskId, kickoffMessage)
              : agentId ? props.launchTaskAgent(taskId, agentId, undefined, undefined, undefined, kickoffMessage) : "The proposing Session has no agent.");
          }).catch((cause: unknown) => failed(cause instanceof Error ? cause.message : String(cause)));
        }}
      /> : null}
      <BackgroundSessionRelocation
        intents={backgroundRelocationIntents}
        tasks={props.projectTasks}
        preview={props.previewSessionRelocation}
        relocate={props.relocateSession}
        finish={finishBackgroundRelocation}
        reopen={reopenBackgroundRelocation}
        repairProviderHistory={repairBackgroundRelocation}
      />
      </OverlayPortal>
    </MuteWaitingContext.Provider>
    </ForkingSessionsContext.Provider>
  );
}

export function SidebarResizeHandle({ width, resize, reset, draggingChanged }: {
  width: number;
  resize(width: number): void;
  reset(): void;
  draggingChanged(dragging: boolean): void;
}) {
  const { dragging, startDrag } = useSidebarResizeDrag(resize, draggingChanged);
  const displayedWidth = width;
  const maximum = sidebarMaximumWidth(window.innerWidth);
  return (
    <div
      className={`sidebar-resize-handle${dragging ? " dragging" : ""}`}
      role="separator"
      aria-label="Resize sidebar"
      aria-orientation="vertical"
      aria-valuemin={SIDEBAR_MIN_WIDTH}
      aria-valuemax={maximum}
      aria-valuenow={Math.round(displayedWidth)}
      tabIndex={0}
      title="Drag to resize sidebar · Double-click to reset"
      onDoubleClick={reset}
      onPointerDown={startDrag}
      onKeyDown={(event) => {
        const step = event.shiftKey ? 40 : 10;
        const next = event.key === "ArrowLeft" ? displayedWidth - step
          : event.key === "ArrowRight" ? displayedWidth + step
            : event.key === "Home" ? SIDEBAR_MIN_WIDTH
              : event.key === "End" ? maximum
                : undefined;
        if (next === undefined) return;
        event.preventDefault();
        resize(next);
      }}
    />
  );
}

function EmptyWorkspace({ hasProject, connected, addProject, launchTerminal }: { hasProject: boolean; connected: boolean; addProject(): void; launchTerminal(): Promise<void> }) {
  return <div className="empty-state"><div className="empty-art" aria-hidden="true"><Icon name="terminal" /></div><span className="empty-eyebrow">Terminal workspace</span><h1>{hasProject ? "Open a Session." : "Add your first Project."}</h1><p>{hasProject ? "Start a terminal or an agent. Everything running stays available in the rail." : "Projects keep terminals and agents anchored to one local folder."}</p><button className="primary-button" disabled={!connected} onClick={() => hasProject ? void launchTerminal() : addProject()}>{hasProject ? "Open terminal" : "Add Project"}</button></div>;
}

type PaneTreeProps = {
  node: LayoutNode;
  activePaneId: string;
  sessions: ReadonlyMap<string, Session>;
  bindTerminalHost(sessionId: string, host: HTMLElement | null): void;
  focusPane(paneId: string): void;
  resizeSplit(splitId: string, ratio: number): void;
  closePane(paneId: string): void;
  clearPane(paneId: string): void;
  terminalResizeOwner(sessionId: string): boolean | undefined;
  terminalPresentation?: TerminalPresentationPort | undefined;
  launchTerminal(): Promise<void>;
  resumeSession(sessionId: string): Promise<void>;
  repairProviderHistory(sessionId: string): void;
  closeSession(sessionId: string): Promise<void>;
};

function PaneTree(props: PaneTreeProps) {
  if (props.node.type === "pane") {
    return <TerminalPane {...props} paneId={props.node.id} sessionId={props.node.sessionId} session={props.node.sessionId ? props.sessions.get(props.node.sessionId) : undefined} active={props.node.id === props.activePaneId} />;
  }
  return (
    <div className={`split-node ${props.node.direction}`} data-split-id={props.node.id} data-ratio={props.node.ratio.toFixed(3)}>
      <div className="split-child" style={{ flexBasis: `${props.node.ratio * 100}%` }}><PaneTree {...props} node={props.node.first} /></div>
      <SplitDivider split={props.node} resize={props.resizeSplit} />
      <div className="split-child" style={{ flexBasis: `${(1 - props.node.ratio) * 100}%` }}><PaneTree {...props} node={props.node.second} /></div>
    </div>
  );
}

export function AssistantTerminalHost({ sessionId, session, terminalPresentation, bindTerminalHost, resumeSession, repairProviderHistory }: {
  sessionId: string;
  terminalPresentation?: TerminalPresentationPort | undefined;
  session: Session | undefined;
  bindTerminalHost(sessionId: string, host: HTMLElement | null): void;
  resumeSession(sessionId: string): Promise<void>;
  repairProviderHistory(sessionId: string): void;
}) {
  const hostRef = useCallback((host: HTMLElement | null) => {
    if (session?.kind !== "Agent") return;
    // Ghostty is a native surface above the renderer. A failed assistant has no
    // live PTY to display, so unmount that surface while the HTML recovery strip
    // is actionable; retrying remounts the retained surface on the next state.
    bindTerminalHost(sessionId, assistantTerminalKeepsSurfaceMounted(session) ? host : null);
  }, [bindTerminalHost, sessionId, session?.runtime_epoch, session?.lifecycle_state, session?.kind]);
  return <div className="assistant-terminal-frame"><div className="assistant-terminal-host" ref={hostRef}>
    {session && sessionShowsRecoveryStrip(session) ? <TerminalRecoveryStrip
      session={session}
      resumeSession={resumeSession}
      repairProviderHistory={repairProviderHistory}
    /> : null}
  </div><TerminalStatus sessionId={sessionId} port={terminalPresentation} agent={session?.kind === "Agent" ? agentName(session) : undefined} /></div>;
}

export function assistantTerminalKeepsSurfaceMounted(session: Session | undefined): boolean {
  return session?.kind === "Agent" && !sessionShowsRecoveryStrip(session);
}

function TerminalRecoveryStrip({ session, resumeSession, repairProviderHistory, closeDescriptor }: {
  session: Session;
  resumeSession(sessionId: string): Promise<void>;
  repairProviderHistory(sessionId: string): void;
  closeDescriptor?: (() => void) | undefined;
}) {
  const resumeLabel = sessionResumeActionLabel(session);
  const repairAvailable = session.resume_failure_reason === "providerHistoryDamaged";
  return <div className={`terminal-recovery-strip ${session.lifecycle_state}`} data-session-recovery-state={session.lifecycle_state}>
    <div><strong>{sessionRecoveryTitle(session)}</strong><span>{sessionRecoveryMessage(session)}</span></div>
    <div className="terminal-recovery-actions">
      {repairAvailable ? <button className="primary-button" type="button" onClick={() => repairProviderHistory(session.id)}>Repair history</button>
        : resumeLabel ? <button className="primary-button" type="button" onClick={() => void resumeSession(session.id)}>{resumeLabel}</button>
        : null}
      {closeDescriptor ? <button className="secondary-button" type="button" onClick={closeDescriptor}>Close Session</button> : null}
    </div>
  </div>;
}

function TerminalPane({ paneId, sessionId, session, active, bindTerminalHost, focusPane, closePane, clearPane, terminalResizeOwner, terminalPresentation, launchTerminal, resumeSession, repairProviderHistory, closeSession }: PaneTreeProps & { paneId: string; sessionId: string | null; session: Session | undefined; active: boolean }) {
  const splitDrop = useDroppable({
    id: `split-pane:${paneId}`,
    data: { kind: "split", paneId },
  });
  const sidebarDnd = useOptionalSidebarSessionDnd();
  const splitDropTarget = sidebarDnd?.splitDropTarget?.paneId === paneId
    ? sidebarDnd.splitDropTarget
    : undefined;
  const terminalRef = useCallback((host: HTMLElement | null) => { if (session && sessionKeepsTerminalSurface(session)) bindTerminalHost(session.id, host); }, [bindTerminalHost, session?.id, session?.runtime_epoch, session?.lifecycle_state, session?.archived_at_epoch_ms]);
  const launchHere = () => { focusPane(paneId); void launchTerminal(); };
  const closeDescriptor = () => { if (!session) return; void closeSession(session.id).then(() => clearPane(paneId)); };
  const resumeLabel = session ? sessionResumeActionLabel(session) : undefined;
  const repairAvailable = session?.resume_failure_reason === "providerHistoryDamaged";
  const preserveTerminal = session ? sessionKeepsTerminalSurface(session) : false;
  return (
    <section ref={splitDrop.setNodeRef} className={`layout-pane${active ? " active" : ""}${splitDropTarget ? ` split-drop-target ${splitDropTarget.direction} ${splitDropTarget.placement}` : ""}`} data-pane-id={paneId} data-pane-session-id={sessionId ?? ""} data-split-drop-direction={splitDropTarget?.direction} data-split-drop-placement={splitDropTarget?.placement} onPointerDown={() => focusPane(paneId)}>
      <header className="pane-header"><span className="pane-active-dot" aria-hidden="true" /><Icon name={session?.kind === "Agent" ? "agent" : "terminal"} /><strong>{session ? sessionLabel(session) : sessionId ? "Session unavailable" : "Empty pane"}</strong><div className="pane-header-actions">{resumeLabel ? <button type="button" className="pane-retry" title={`${resumeLabel} Agent in this terminal`} aria-label={`${resumeLabel} ${session ? sessionLabel(session) : "Agent"}`} onClick={() => { if (session) void resumeSession(session.id); }}>{resumeLabel}</button> : null}<button type="button" className="pane-close" title="Close pane — Session keeps running" aria-label="Close pane" onClick={() => closePane(paneId)}><Icon name="close" /></button></div></header>
      {splitDropTarget ? <div className={`pane-split-drop-preview ${splitDropTarget.direction} ${splitDropTarget.placement}`} aria-hidden="true"><span>Drop to split {splitDropLabel(splitDropTarget.direction, splitDropTarget.placement)}</span></div> : null}
      {session && preserveTerminal ? <div className="terminal-pane-body"><div className="terminal-mount" ref={terminalRef} /><TerminalStatus sessionId={session.id} port={terminalPresentation} agent={session.kind === "Agent" ? agentName(session) : undefined} />{terminalResizeOwner(session.id) === false ? <div className="terminal-resize-owner-badge" role="status">Size controlled by another client</div> : null}{sessionShowsRecoveryStrip(session) ? <TerminalRecoveryStrip session={session} resumeSession={resumeSession} repairProviderHistory={repairProviderHistory} {...(sessionDismissCommand(session) ? { closeDescriptor } : {})} /> : null}</div> : session ? (
        <div className={`pane-placeholder ${session.lifecycle_state}`} data-session-recovery-state={session.lifecycle_state}><span className="placeholder-symbol" aria-hidden="true">◇</span><h2>{sessionRecoveryTitle(session)}</h2><p>{sessionRecoveryMessage(session)}</p><div className="placeholder-actions">{repairAvailable ? <button className="primary-button" type="button" onClick={() => repairProviderHistory(session.id)}>Repair history</button> : resumeLabel ? <button className="primary-button" type="button" onClick={() => void resumeSession(session.id)}>{resumeLabel}</button> : null}{sessionDismissCommand(session) ? <button className="secondary-button" type="button" onClick={closeDescriptor}>Close Session</button> : null}</div></div>
      ) : sessionId ? (
        <div className="pane-placeholder missing" data-missing-session-id={sessionId}><span className="placeholder-symbol" aria-hidden="true">◇</span><h2>Session stopped</h2><p>The saved pane stays visible. Nothing was restarted automatically.</p><div className="placeholder-actions"><button className="primary-button" type="button" onClick={launchHere}>Open terminal</button><button className="secondary-button" type="button" onClick={() => clearPane(paneId)}>Remove reference</button></div></div>
      ) : <div className="pane-placeholder empty"><span className="placeholder-symbol" aria-hidden="true"><Icon name="add" /></span><h2>Empty pane</h2><p>Choose a Session in the rail or start a terminal here.</p><button className="primary-button" type="button" onClick={launchHere}>Open terminal</button></div>}
    </section>
  );
}

function sessionRecoveryTitle(session: Session): string {
  if (session.lifecycle_state === "resuming") return "Resuming conversation…";
  if (session.lifecycle_state === "stale") return "Terminal needs reopening";
  if (session.resume_failure_reason === "runningInBackground") return "Running in background";
  if (session.lifecycle_state === "resumeFailed") return "Conversation could not resume";
  return "Session stopped";
}

export function sessionShowsRecoveryStrip(session: Session): boolean {
  if (session.lifecycle_state === "running") return false;
  return session.kind !== "Agent" || session.lifecycle_state === "resumeFailed";
}

export function sessionRecoveryMessage(session: Session): string {
  const messages: Partial<Record<NonNullable<Session["resume_failure_reason"]>, string>> = {
    resumeRefMissing: "TermLoop has no verified provider conversation identity, so it did not open a new conversation.",
    invalidResumeRef: "The saved provider identity is invalid and was not passed to a process.",
    resumeCapabilityUnavailable: "The installed provider does not expose the required safe resume capability.",
    runtimeOwnershipUncertain: "TermLoop could not prove the previous process is gone. Retry checks ownership again.",
    providerSessionUnavailable: "The provider no longer has this conversation locally.",
    providerHistoryDamaged: "The provider conversation history is damaged. TermLoop stopped before writing to it again; repair or recover the provider thread, then retry.",
    resumeRejected: "The provider rejected this resume. Fix its authentication or configuration, then retry.",
    providerMismatch: "The saved provider identity does not match this agent.",
    startupTimedOut: "The provider did not become ready before the bounded timeout.",
    daemonInterrupted: "The daemon stopped while preparing this conversation.",
    resumeQueueFull: "The bounded recovery queue was full. Retry uses the same conversation.",
    ptySpawnFailed: "A new terminal runtime could not be created.",
    cwdUnavailable: "The original working directory or managed worktree proof is unavailable.",
    launchReserved: "A cleanup or repair currently reserves this working directory.",
    runtimeConflict: "Another runtime still owns this Session.",
    runningInBackground: "Claude is still running this conversation in the background. Attach opens it here without interrupting it.",
  };
  return session.resume_failure_reason
    ? messages[session.resume_failure_reason] ?? "TermLoop did not open a new provider conversation."
    : session.lifecycle_state === "stale"
      ? "Generic terminals are never restarted automatically after a daemon restart."
      : session.lifecycle_state === "resuming"
        ? "TermLoop is opening a fresh PTY for the same provider conversation."
        : "This Session is not running.";
}

function splitDropLabel(direction: SplitDirection, placement: SplitPlacement): string {
  if (direction === "horizontal") return placement === "before" ? "left" : "right";
  return placement === "before" ? "up" : "down";
}

function SplitDivider({ split, resize }: { split: SplitNode; resize(splitId: string, ratio: number): void }) {
  const dragging = useRef(false);
  const updateFromPointer = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (!dragging.current) return;
    const container = event.currentTarget.parentElement?.getBoundingClientRect();
    if (!container) return;
    resize(split.id, split.direction === "horizontal" ? (event.clientX - container.left) / container.width : (event.clientY - container.top) / container.height);
  };
  const keyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    const decrease = split.direction === "horizontal" ? event.key === "ArrowLeft" : event.key === "ArrowUp";
    const increase = split.direction === "horizontal" ? event.key === "ArrowRight" : event.key === "ArrowDown";
    if (!decrease && !increase) return;
    event.preventDefault();
    resize(split.id, split.ratio + (increase ? 0.05 : -0.05));
  };
  return <div className="split-divider" role="separator" tabIndex={0} aria-label={split.direction === "horizontal" ? "Resize left and right panes" : "Resize top and bottom panes"} aria-orientation={split.direction === "horizontal" ? "vertical" : "horizontal"} aria-valuemin={15} aria-valuemax={85} aria-valuenow={Math.round(split.ratio * 100)} onKeyDown={keyDown} onPointerDown={(event) => { event.preventDefault(); event.stopPropagation(); dragging.current = true; event.currentTarget.setPointerCapture(event.pointerId); }} onPointerMove={updateFromPointer} onPointerUp={(event) => { dragging.current = false; event.currentTarget.releasePointerCapture(event.pointerId); }} onPointerCancel={() => { dragging.current = false; }} />;
}

function RenameSessionDialog({ session, close, rename }: { session: Session; close(): void; rename(name: string | null): Promise<string | undefined> }) {
  const [name, setName] = useState(session.name ?? "");
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  useEffect(() => { requestAnimationFrame(() => inputRef.current?.focus()); }, []);
  const submit = async () => { setBusy(true); setError(undefined); try { const failure = await rename(name.trim() || null); if (failure) setError(failure); else close(); } finally { setBusy(false); } };
  return <div className="dialog-layer" onKeyDown={(event) => event.key === "Escape" && close()}><button className="dialog-backdrop" aria-label="Cancel renaming Session" onClick={close} /><section className="dialog-card rename-dialog" role="dialog" aria-modal="true" aria-labelledby="rename-session-title"><header className="dialog-header"><div><span className="dialog-eyebrow">Session</span><h2 id="rename-session-title">Rename {sessionLabel(session)}</h2></div><button className="icon-button quiet" aria-label="Close dialog" onClick={close}><Icon name="close" /></button></header><div className="dialog-body"><label htmlFor="session-name">Name</label><input ref={inputRef} id="session-name" aria-label="Session name" value={name} onChange={(event) => setName([...event.target.value].slice(0, 80).join(""))} onKeyDown={(event) => { if (event.key === "Enter") { event.preventDefault(); void submit(); } }} /><p className="field-help">Leave blank to use the default label.</p>{error ? <p className="form-error" role="alert">{error}</p> : null}</div><footer className="dialog-actions"><button className="secondary-button" onClick={close}>Cancel</button><button className="primary-button" disabled={busy} onClick={() => void submit()}>{busy ? "Saving…" : "Save"}</button></footer></section></div>;
}
