// The Agents view: the sidebar's task list, a quiet chat column, the diff, and a worktree panel.
// Uses the helpers app.ts defines ($, need, closest, call, toast, showDialog, escapeHtml, relativeTime, state).

import type { DiffComment, Family } from './agents-logic.ts';
import * as Agents from './agents-logic.ts';
import { browserIsOpen, focusBrowser, focusedInBrowser, mountBrowser, setBrowserOpen } from './browser-pane.ts';
import * as Comparisons from './comparisons-logic.ts';
import { drawComparisons } from './comparisons.ts';
import { hiddenLabel, type ShownDiff } from './diff-logic.ts';
import { cancelDictation, dictateOnlyIn, dictationButtonHtml, toggleDictation } from './dictation.ts';
import { diffTableHtml, drawsSideBySide, shownDiff, toggleWhitespace, whitespaceAsked } from './diff.ts';
import * as Attachments from './attachments.ts';
import { attachable, fileSize } from './attachments-logic.ts';
import { editProjectLanguages } from './languages.ts';
import { look } from './look.ts';
import { canEdit } from './edit-file-logic.ts';
import { rememberScroll, withoutUnsaved, worktreeGone } from './edit-file.ts';
import { closeFile, drawFile, editButtonHtml, fileIsOpen, forgetMissingFiles, installFiles, linkFiles, readFile } from './files.ts';
import { Archive } from './archive-logic.ts';
import { continuable } from './continue-logic.ts';
import * as Corrections from './corrections-logic.ts';
import * as Hold from './hold-logic.ts';
import { closeFind, openFind, refreshFind } from './find.ts';
import { branchOf, forgetBranch, isUnreadable, lookAtBranch, renderFinishBar } from './finish-bar.ts';
import * as Finish from './finish-logic.ts';
import * as Title from './title-logic.ts';
import { envEditorNote, envPieces } from './env-logic.ts';
import { $, appendLog, call, closest, copyText, escapeHtml, invoke, listen, need, openLogDrawer, relativeTime, setView, showDialog, state, toast } from './app.ts';
import { closePalette, openPalette } from './palette.ts';
import { type Item, Palette } from './palette-logic.ts';
import { type Recall, recalledText, sentMessages, stepRecall } from './recall-logic.ts';
import { scheduleFromComposer } from './schedules.ts';
import { selectMenuHtml } from './select-menu.ts';
import * as Shortcuts from './shortcuts-logic.ts';
import { actionMenuEntries, actionPressed, actionsSectionHtml, editActions, listedFor, loadRuns, runAction } from './actions.ts';
import { currentShortcuts, giveUpKeys, shortcutTitle, showShortcuts } from './shortcuts.ts';
import { pullRequestHtml, pullRequestSign } from './pull-request.ts';
import * as PullRequest from './pull-request-logic.ts';
import type { MenuEntry } from './context-menu.ts';
import { ContextMenu } from './context-menu.ts';
import type { AgentEntry } from './rust/AgentEntry.ts';
import type { AgentRemoved } from './rust/AgentRemoved.ts';
import type { AttachedFile } from './rust/AttachedFile.ts';
import type { AgentView } from './rust/AgentView.ts';
import type { ArchivedTask } from './rust/ArchivedTask.ts';
import type { Branches } from './rust/Branches.ts';
import type { CliView } from './rust/CliView.ts';
import type { DevServerLog } from './rust/DevServerLog.ts';
import type { DevServerView } from './rust/DevServerView.ts';
import type { Entry } from './rust/Entry.ts';
import type { AgentDiff } from './rust/AgentDiff.ts';
import type { FileDiff } from './rust/FileDiff.ts';
import type { FileStatus } from './rust/FileStatus.ts';
import type { InstructionOffer } from './rust/InstructionOffer.ts';
import type { KeptInstruction } from './rust/KeptInstruction.ts';
import type { Kind } from './rust/Kind.ts';
import type { Line } from './rust/Line.ts';
import type { Preferences } from './rust/Preferences.ts';
import type { Project } from './rust/Project.ts';
import type { ProjectEnv } from './rust/ProjectEnv.ts';
import type { ProjectSettings } from './rust/ProjectSettings.ts';
import type { ProjectSettingsView } from './rust/ProjectSettingsView.ts';
import type { Provider } from './rust/Provider.ts';
import type { Spending } from './rust/Spending.ts';
import type { Template } from './rust/Template.ts';
import type { ChoiceGroup } from './settings-logic.ts';
import * as Settings from './settings-logic.ts';
import { focusSettingsSearch } from './settings-search.ts';
import { sendHint, sendsMessage } from './sending.ts';
import * as ProjectDefaults from './project-defaults-logic.ts';
import * as StartSnapshot from './start-snapshot-logic.ts';
import { chosenApps, openSettingsSection, takeTemplates } from './settings.ts';
import { limitLine } from './spending-limit-logic.ts';
import { doneStopping, isStopping, stopAgent } from './stopping.ts';
import { providerIcon } from './provider-icons.ts';
import { clearTerminal, focusTerminal, mountTerminal } from './terminal.ts';
import { openCodeGraph } from './graph.ts';
import * as Viewed from './viewed-logic.ts';
import { closeCommandMenu, commandMenuHtml, commandMenuKey, type CommandsFor, reopenCommandMenu, updateCommandMenu } from './commands.ts';
import { ownAction, sideQuestion } from './commands-logic.ts';
import {
    escapeSide,
    markSideSeen,
    openSide,
    renderSide,
    sideButtonHtml,
    sideChanged,
    sideEntryCame,
    sideHint,
    sideRemoved,
    takeSides,
    toggleSide,
    withSideSpending,
} from './side.ts';
import { accountName } from './claude-accounts-logic.ts';
import { claudeAccounts, movingTo, openAccountMenu } from './claude-accounts.ts';

/** The comment being written on a line of an agent's diff, with its text so far. */
type CommentDraft = DiffComment & { agentId: string };

/** The answer to a plan, while it's written: the mode picked (null: the one offered first), what to change, and the plan as edited (null: as written). */
type PlanDraft = { mode: string | null; feedback: string; edit: string | null };

/** The composer's menus. */
type Menu = 'model' | 'project' | 'context' | 'access';

/** What the Settings page announces when the models agents can use change. */
type ProvidersChanged = { providers: Provider[]; kinds: Kind[]; preferences: Preferences; clis: CliView[] };

type ToolEntry = Extract<Entry, { kind: 'tool' }>;
type ThinkingEntry = Extract<Entry, { kind: 'thinking' }>;

type AgentState = {
    projects: Project[];
    agents: AgentView[];
    /** Tasks put away in the archive, with their conversation's text to search. */
    archived: ArchivedTask[];
    selectedAgentId: string | null;
    newTaskProjectId: string | null;
    transcripts: Record<string, Entry[]>;
    diffComments: Record<string, DiffComment[]>;
    commentDrafts: Record<string, CommentDraft>;
    planDrafts: Record<string, PlanDraft>;
    /** Answers being given to agents' questions, by agent and request, so a re-render keeps them. */
    questionDrafts: Record<string, Agents.QuestionDraft>;
    attachments: Record<string, Attachments.WaitingAttachment[]>;
    imageUrls: Record<string, string>;
    view: 'chat' | 'changes' | 'compare';
    diff: FileDiff[] | null;
    /** The files the diff shows, which merging gets back so it merges only those. */
    diffFingerprint: string | null;
    diffFor: string | null;
    diffLoading: boolean;
    /** Why the last diff didn't load, for the agent in `diffFor`. */
    diffError: string | null;
    /** The files marked as viewed, by agent. Read with its first diff; from then on the marks made here are the newest. */
    viewed: Map<string, Map<string, string>>;
    expanded: Set<string>;
    /** Groups of tool calls shown whole though Settings hides calls, by the key `expanded` has: ⌘K went to one in it. */
    revealed: Set<string>;
    drafts: Record<string, string>;
    /** Which words in each composer the user typed themselves, by the drafts' keys. */
    words: Record<string, Corrections.Words>;
    /** What the user made of the instruction Vixen offers in a task, by its id, until saved or dismissed. */
    offerEdits: Record<string, InstructionOffer>;
    /** The earlier message ↑ put in the open task's message box, until it's edited or sent. It's no draft. */
    recall: Recall | null;
    search: string;
    panelOpen: boolean;
    /** The built-in terminal shows beside the conversation, or below it. */
    terminalOpen: boolean;
    /** The terminal opens below the conversation, from the Settings page. */
    terminalBelow: boolean;
    groupsOpen: { working: boolean; settled: boolean; held: boolean; archived: boolean; projects: boolean };
    /** Groups the user closed over the open task, which would otherwise keep them open, until another task is opened. */
    closedOverTask: Set<string>;
    modelGroups: ChoiceGroup[];
    defaults: ProjectDefaults.AgentDefaults;
    modelChoice: string | null;
    effortChoice: string | null;
    permissionChoice: string | null;
    leadChoice: boolean;
    afterChoice: string | null;
    /** The task the next one builds on, from the + menu. */
    stackChoice: string | null;
    openMenu: Menu | null;
    /** The provider the model menu shows the models of; null is the picked model's. */
    modelProvider: string | null;
    /** What's typed in the model menu's search. */
    modelQuery: string;
    /** What's typed in the project menu's search. */
    projectQuery: string;
    branches: Record<string, Branches | undefined>;
    baseChoice: string | null;
    /** The next task works on the picked branch itself, not on a new one from it. */
    onBaseChoice: boolean;
    /** The pull request linked in the message that the next task doesn't work on. */
    dismissedPullRequest: string | null;
    /** How much more an agent that reached its spending limit may spend, from the Settings page. */
    templates: Template[];
    /** The step each working agent's status line and card show, and since when (`Agents.steadyActivity`). */
    shown: Record<string, Agents.ShownActivity>;
    /** What each working agent is doing, as the task list says it under the title. */
    activities: Record<string, string>;
    /** Tasks Vixen is discarding or deleting: their worktrees and branches take a moment to go. */
    removing: Set<string>;
};

const agentState: AgentState = {
    projects: [],
    agents: [],
    archived: [],
    selectedAgentId: null,
    newTaskProjectId: null,
    transcripts: {},
    /** Comments on an agent's diff, by its id, until sent: {path, line, side, code, text}. */
    diffComments: {},
    /** The comment being written on each agent's diff, by its id: {agentId, path, line, side, code, text}. */
    commentDrafts: {},
    /** The answers being written on plan cards, by their requests, until sent. */
    planDrafts: {},
    questionDrafts: {},
    /** Images and files pasted, dropped or picked for a composer, by the drafts' keys, until sent. */
    attachments: {},
    /** Attached images in the conversation, as data URLs, by their paths. */
    imageUrls: {},
    view: 'chat',
    diff: null,
    diffFingerprint: null,
    diffFor: null,
    diffLoading: false,
    diffError: null,
    viewed: new Map(),
    expanded: new Set(),
    revealed: new Set(),
    drafts: {},
    words: {},
    offerEdits: {},
    recall: null,
    search: '',
    panelOpen: localStorage.getItem('vixen.panel') !== 'closed',
    terminalOpen: localStorage.getItem('vixen.terminal') === 'open',
    terminalBelow: false,
    /** Which of the sidebar's pinned groups are open: Working and Projects are unless closed, Settled, On hold and Archived aren't unless opened. */
    groupsOpen: {
        working: localStorage.getItem('vixen.working') !== 'closed',
        settled: localStorage.getItem('vixen.settled') === 'open',
        held: localStorage.getItem('vixen.held') === 'open',
        archived: localStorage.getItem('vixen.archived') === 'open',
        projects: localStorage.getItem('vixen.projects') !== 'closed',
    },
    closedOverTask: new Set(),
    /** What agents can run on, from the Settings page; Claude Code's sign-in until it has loaded. */
    modelGroups: Settings.modelChoices([], []),
    /** What Settings has agents start with; `defaultsOf` puts their project's own picks before it. */
    defaults: { model: Settings.choiceValue({ provider: '', model: '' }), effort: '', permission: 'auto', budget: '' },
    /** The model picked for the next agent; null follows the default. */
    modelChoice: null,
    /** The effort picked for the next agent; null follows the default. */
    effortChoice: null,
    /** The permission mode picked for the next agent; null follows the default. */
    permissionChoice: null,
    /** The next new agent leads a team. */
    leadChoice: false,
    /** The task the next new agent follows: it starts once that one is merged. */
    afterChoice: null,
    stackChoice: null,
    /** The composer menu that is open: 'model', 'effort', 'permission' or null. */
    openMenu: null,
    modelProvider: null,
    modelQuery: '',
    projectQuery: '',
    /** Branches a new agent can start from, per project, and the one picked (null: the checked-out one). */
    branches: {},
    baseChoice: null,
    onBaseChoice: false,
    dismissedPullRequest: null,
    templates: [],
    shown: {},
    activities: {},
    removing: new Set(),
};

/** What the conversation shows block by block, so an update replaces only the blocks that changed. */
const shownTranscript: { list: Element | null; blocks: string[] } = { list: null, blocks: [] };
/** Which tool calls the conversation was last drawn with, to draw it again when Settings changes that. */
let shownToolCalls = look().toolCalls;
/** The status line as last drawn, so the spinner keeps turning when nothing in it changed. */
let shownStatusLine = '';
/** Counts the seconds of the current step while a working agent is on screen. */
let stepTimer: ReturnType<typeof setInterval> | null = null;
/** Assistant messages as HTML, by entry: only the one being written changes. */
const markdownCache = new WeakMap<Entry, string>();
/** How long a message's Copy button shows a check mark once it copied. */
const COPIED_FOR_MS = 1500;

/** Each tool's icon in the conversation, by the tool's name. */
const toolIcons: Record<string, string> = {
    Bash: '<svg viewBox="0 0 24 24"><path d="m5 8 4 4-4 4M12 16h7"/></svg>',
    Read: '<svg viewBox="0 0 24 24"><path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12Z"/><circle cx="12" cy="12" r="3"/></svg>',
    Edit: '<svg viewBox="0 0 24 24"><path d="M4 20h4L19 9l-4-4L4 16Z"/><path d="m13 7 4 4"/></svg>',
    Write: '<svg viewBox="0 0 24 24"><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8Z"/><path d="M14 3v5h5M12 12v6M9 15h6"/></svg>',
    Grep: '<svg viewBox="0 0 24 24"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>',
    default: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1 7 17M17 7l2.1-2.1"/></svg>',
};
toolIcons.MultiEdit = toolIcons.Edit;
toolIcons.Glob = toolIcons.Grep;
toolIcons.skills_search = toolIcons.Grep;
toolIcons.skills_read = toolIcons.Read;
/** A browser window, for every browser tool. */
const browserIcon = '<svg viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="16" rx="3"/><path d="M3 9h18M6.5 6.5h.01M9 6.5h.01"/></svg>';
for (const name of [
    'browser_open',
    'browser_size',
    'browser_snapshot',
    'browser_click',
    'browser_hover',
    'browser_type',
    'browser_select',
    'browser_upload',
    'browser_press',
    'browser_screenshot',
    'browser_accessibility',
    'browser_console',
    'browser_close',
]) {
    toolIcons[name] = browserIcon;
}

const agentIcons = {
    folder: '<svg viewBox="0 0 24 24"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/></svg>',
    folderPlus: '<svg viewBox="0 0 24 24"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/><path d="M12 10v6M9 13h6"/></svg>',
    paperclip: '<svg viewBox="0 0 24 24"><path d="m21 11-8.6 8.6a5 5 0 0 1-7-7l8.5-8.5a3.3 3.3 0 0 1 4.7 4.7l-8.5 8.5a1.7 1.7 0 0 1-2.4-2.4l7.9-7.9"/></svg>',
    file: '<svg viewBox="0 0 24 24"><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8zM14 3v5h5"/></svg>',
    plus: '<svg viewBox="0 0 24 24"><path d="M12 5v14M5 12h14"/></svg>',
    compose: '<svg viewBox="0 0 24 24"><path d="M12 4H6a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-6"/><path d="M17.5 3.5a2.1 2.1 0 0 1 3 3L12 15l-4 1 1-4Z"/></svg>',
    search: '<svg viewBox="0 0 24 24"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>',
    bot: '<svg viewBox="0 0 24 24"><path d="M12 3v3M8.5 4.5 10 7M15.5 4.5 14 7"/><rect x="4" y="8" width="16" height="12" rx="4"/><circle cx="9.5" cy="14" r="1.2"/><circle cx="14.5" cy="14" r="1.2"/></svg>',
    branch: '<svg viewBox="0 0 24 24"><circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="8" r="2"/><path d="M6 7v10M18 10c0 4-6 3-11.5 7.5"/></svg>',
    layers: '<svg viewBox="0 0 24 24"><path d="m12 3 9 5-9 5-9-5z"/><path d="m3 13 9 5 9-5"/></svg>',
    send: '<svg viewBox="0 0 24 24"><path d="M12 19V5M5 12l7-7 7 7"/></svg>',
    down: '<svg viewBox="0 0 24 24"><path d="M12 5v14M5 12l7 7 7-7"/></svg>',
    pullRequest:
        '<svg viewBox="0 0 24 24"><circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="19" r="2"/><path d="M6 7v10M18 17V9a3 3 0 0 0-3-3h-4M13 3l-3 3 3 3"/></svg>',
    merge: '<svg viewBox="0 0 24 24"><circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="12" r="2"/><path d="M6 7v10M6 7c0 4 4 5 10 5"/></svg>',
    archive: '<svg viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="4" rx="1.5"/><path d="M5 8v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8M10 12h4"/></svg>',
    trash: '<svg viewBox="0 0 24 24"><path d="M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3"/></svg>',
    editor: '<svg viewBox="0 0 24 24"><path d="m8 8-4 4 4 4M16 8l4 4-4 4"/></svg>',
    terminal: '<svg viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="16" rx="3"/><path d="m7 9 3 3-3 3M13 15h4"/></svg>',
    chat: '<svg viewBox="0 0 24 24"><path d="M5 5h14a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-8l-5 4v-4H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2Z"/></svg>',
    compare: '<svg viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="3"/><path d="M12 2v20M6.5 12h2M15.5 12h2"/></svg>',
    diff: '<svg viewBox="0 0 24 24"><path d="M12 4v6M9 7h6M9 17h6"/><rect x="4" y="2" width="16" height="20" rx="3"/></svg>',
    panel: '<svg viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="16" rx="3"/><path d="M15 4v16"/></svg>',
    check: '<svg viewBox="0 0 24 24"><path d="m5 12 5 5L20 7"/></svg>',
    copy: '<svg viewBox="0 0 24 24"><rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h9"/></svg>',
    checkCircle: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="m8 12 3 3 5-6"/></svg>',
    cross: '<svg viewBox="0 0 24 24"><path d="M6 6l12 12M18 6 6 18"/></svg>',
    alert: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M12 8v5M12 16h.01"/></svg>',
    shield: '<svg viewBox="0 0 24 24"><path d="M12 3 5 6v6c0 4.5 3 7.5 7 9 4-1.5 7-4.5 7-9V6Z"/><path d="M12 9v4M12 16h.01"/></svg>',
    chevron: '<svg viewBox="0 0 24 24"><path d="m9 6 6 6-6 6"/></svg>',
    refresh: '<svg viewBox="0 0 24 24"><path d="M20 12a8 8 0 1 1-2.3-5.7L20 8.6"/><path d="M20 4v4.6h-4.6"/></svg>',
    repeat: '<svg viewBox="0 0 24 24"><path d="M17 2l4 4-4 4"/><path d="M3 11V9a3 3 0 0 1 3-3h15"/><path d="M7 22l-4-4 4-4"/><path d="M21 13v2a3 3 0 0 1-3 3H3"/></svg>',
    question: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M9.5 9.5a2.5 2.5 0 1 1 3.5 2.3c-.7.3-1 .8-1 1.7M12 16.5h.01"/></svg>',
    template: '<svg viewBox="0 0 24 24"><path d="M6 3h12v18l-6-4-6 4z"/></svg>',
    thumbsUp:
        '<svg viewBox="0 0 24 24"><path d="M7 10v11"/><path d="M15 5.9 14 10h5.8a2 2 0 0 1 2 2.6l-2.4 7a2 2 0 0 1-1.9 1.4H4a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2h2.8a2 2 0 0 0 1.8-1.1L12 2a3.1 3.1 0 0 1 3 3.9Z"/></svg>',
    thumbsDown:
        '<svg viewBox="0 0 24 24"><path d="M17 14V3"/><path d="M9 18.1 10 14H4.2a2 2 0 0 1-2-2.6l2.4-7A2 2 0 0 1 6.5 3H20a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-2.8a2 2 0 0 0-1.8 1.1L12 22a3.1 3.1 0 0 1-3-3.9Z"/></svg>',
    undo: '<svg viewBox="0 0 24 24"><path d="M9 14 4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11"/></svg>',
    fork: '<svg viewBox="0 0 24 24"><circle cx="6" cy="5" r="2"/><circle cx="18" cy="5" r="2"/><circle cx="12" cy="19" r="2"/><path d="M6 7v1a4 4 0 0 0 4 4h4a4 4 0 0 0 4-4V7M12 12v5"/></svg>',
    tokens: '<svg viewBox="0 0 24 24"><path d="M5 7h14M5 12h14M5 17h9"/></svg>',
    codeMap: '<svg viewBox="0 0 24 24"><path d="M9 4 3 6.5v13.5L9 17.5l6 2.5 6-2.5V4l-6 2.5Z"/><path d="M9 4v13.5M15 6.5V20"/></svg>',
    globe: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.5 2.7 3.8 5.7 3.8 9s-1.3 6.3-3.8 9c-2.5-2.7-3.8-5.7-3.8-9S9.5 5.7 12 3Z"/></svg>',
    database: '<svg viewBox="0 0 24 24"><ellipse cx="12" cy="6" rx="7" ry="3"/><path d="M5 6v12c0 1.7 3.1 3 7 3s7-1.3 7-3V6M5 12c0 1.7 3.1 3 7 3s7-1.3 7-3"/></svg>',
    mail: '<svg viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="3"/><path d="m4 7 8 6 8-6"/></svg>',
    key: '<svg viewBox="0 0 24 24"><circle cx="8" cy="15" r="4"/><path d="m10.8 12.2 9.2-9.2M17 6l3 3M14 9l2 2"/></svg>',
    gear: '<svg viewBox="0 0 24 24"><path d="M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6Z"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1Z"/></svg>',
    play: '<svg viewBox="0 0 24 24"><path d="M7 5v14l11-7Z"/></svg>',
    stopSquare: '<svg viewBox="0 0 24 24"><rect x="6" y="6" width="12" height="12" rx="2"/></svg>',
    logs: '<svg viewBox="0 0 24 24"><path d="M4 6h16M4 12h10M4 18h13"/></svg>',
    team: '<svg viewBox="0 0 24 24"><circle cx="9" cy="8" r="3"/><circle cx="17" cy="9" r="2.4"/><path d="M3.5 19c.6-3 2.8-5 5.5-5s4.9 2 5.5 5M15 14.2c2.6-.4 4.8 1.3 5.5 4.3"/></svg>',
    review: '<svg viewBox="0 0 24 24"><circle cx="11" cy="11" r="6"/><path d="m20 20-4.5-4.5M8.5 11l1.8 1.8 3.4-3.6"/></svg>',
    pin: '<svg viewBox="0 0 24 24"><path d="M9 3h6l-1 7 4 4H6l4-4ZM12 14v7"/></svg>',
    corner: '<svg viewBox="0 0 24 24"><path d="M7 4v8a4 4 0 0 0 4 4h7m-3-3 3 3-3 3"/></svg>',
    pause: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M10 9v6M14 9v6"/></svg>',
    clock: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg>',
    coin: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M14.5 9.5c-.5-1-1.4-1.5-2.5-1.5-1.5 0-2.5.8-2.5 2s1 1.6 2.5 2 2.5.8 2.5 2-1 2-2.5 2c-1.1 0-2-.5-2.5-1.5M12 6.5V8M12 16v1.5"/></svg>',
    tools: toolIcons,
};

// ---- State helpers ------------------------------------------------------------

function selectedAgent(): AgentView | null {
    return agentState.agents.find((agent) => agent.id === agentState.selectedAgentId) ?? null;
}

/** The archived task that is open, if the one selected is in the archive. */
function selectedArchived(): ArchivedTask | null {
    return agentState.archived.find((task) => task.id === agentState.selectedAgentId) ?? null;
}

function projectOf(agent: Pick<AgentView, 'project_id'> | null): Project | null {
    return agentState.projects.find((project) => project.id === agent?.project_id) ?? null;
}

function newTaskProject(): Project | null {
    return Agents.newTaskProject(agentState.projects, agentState.newTaskProjectId);
}

/** What an agent starts with when nothing is picked for it: as its project says, else Settings. Without one, the next new agent. */
function defaultsOf(agent: Pick<AgentView, 'project_id'> | null): ProjectDefaults.AgentDefaults {
    const project = agent ? agentState.projects.find((candidate) => candidate.id === agent.project_id) : newTaskProject();
    return ProjectDefaults.defaultsIn(agentState.defaults, project?.settings.defaults, agentState.modelGroups);
}

/** The model an agent runs on, or the next new one will, as a choice value. */
function modelOf(agent: AgentView | null): string {
    const picked = agent ? agent.choice && Settings.choiceValue(agent.choice) : agentState.modelChoice;
    return picked ?? defaultsOf(agent).model;
}

/** What Allow more adds to an agent's spending limit. */
function budgetStep(agent: AgentView): number {
    return Number(defaultsOf(agent).budget) || 5;
}

function isBusy(agent: AgentView): boolean {
    return ['preparing', 'working', 'needs_you'].includes(agent.status);
}

/** A project's badge; No project's is a speech bubble. */
function projectBadgeHtml(project: Project): string {
    return Agents.isScratch(project) ? `<span class="project-badge project-badge-scratch">${agentIcons.chat}</span>` : badgeHtml(project.name);
}

function badgeHtml(name: string): string {
    const badge = Agents.projectBadge(name);
    return `<span class="project-badge" style="background:${badge.color}">${escapeHtml(badge.letters)}</span>`;
}

// ---- Task list -------------------------------------------------------------------

/** A task being discarded or deleted, as its card and status line show it. */
function removingHtml(archived: boolean): string {
    return `<span class="card-status busy"><span class="spinner"></span> ${Agents.removingLabel(archived)}</span>`;
}

function cardStatus(agent: AgentView): string {
    if (agentState.removing.has(agent.id)) return removingHtml(false);
    if (agent.on_hold)
        return `<span class="card-status" title="${escapeHtml(Hold.holdLine(agent.on_hold))}">${agentIcons.pause} ${escapeHtml(Hold.holdLabel(agent.on_hold))}</span>`;
    if (agent.status === 'needs_you') return `<span class="card-status attention">${agentIcons.alert} Needs you</span>`;
    if (agent.status === 'failed') return `<span class="card-status error">${agentIcons.alert} Failed</span>`;
    if (agent.status === 'preparing') return '<span class="card-status busy"><span class="spinner"></span> Setting up</span>';
    if (agent.status === 'queued') return `<span class="card-status">${agentIcons.clock} ${agent.after ? 'Waiting' : 'Queued'}</span>`;
    if (agent.status === 'working') return '<span class="card-status busy"><span class="spinner"></span> Working</span>';
    if (agent.waits_to_continue) return `<span class="card-status" title="Continues once there’s room">${agentIcons.clock} Waiting</span>`;
    if (agent.limit_wait?.spending) return `<span class="card-status" title="Held by the spending limit">${agentIcons.clock} Waiting</span>`;
    if (agent.limit_wait) return `<span class="card-status" title="${escapeHtml(Agents.limitWaitLabel(agent.limit_wait))}">${agentIcons.clock} Waiting</span>`;
    if (agent.unseen) return `<span class="card-status ready">${agentIcons.checkCircle} Done</span>`;
    return `<span class="card-status">${escapeHtml(relativeTime(agent.updated_at))}</span>`;
}

/** A task: its title, then its project and where it stands, and what it does while it works. Its branch is in the tooltip. */
function taskCard(agent: AgentView): string {
    const project = projectOf(agent);
    const role = Agents.roleLabel(agent);
    return `
        <button class="task-card ${agent.id === agentState.selectedAgentId ? 'selected' : ''} ${agentState.removing.has(agent.id) ? 'removing' : ''}" data-agent="${escapeHtml(agent.id)}" title="${escapeHtml(`${agent.title}\n${Agents.branchLine(agent)}`)}">
            <span class="task-title">${escapeHtml(agent.title)}</span>
            <span class="task-line">
                ${project ? projectBadgeHtml(project) : badgeHtml('?')}
                <span class="task-project">${escapeHtml(project?.name ?? 'Unknown project')}</span>
                ${role ? `<span class="role-tag role-${escapeHtml(agent.role)}">${role}</span>` : ''}
                ${agent.pinned ? `<span class="pin-hint" title="Pinned">${agentIcons.pin}</span>` : ''}
                ${overlapHint(agent)}
                ${pullRequestSign(agent)}
                ${sideHint(agent)}
                ${cardStatus(agent)}
            </span>
            ${
                agent.status === 'working' && agentState.activities[agent.id]
                    ? `<span class="task-line task-activity" title="${escapeHtml(agentState.activities[agent.id])}">${escapeHtml(agentState.activities[agent.id])}</span>`
                    : ''
            }
        </button>`;
}

function overlapHint(agent: AgentView): string {
    const overlaps = Agents.overlaps(agent, agentState.agents);
    if (!overlaps.length) return '';
    return `<span class="overlap-hint" title="Changes files ${escapeHtml(overlaps.map((overlap) => overlap.agent.title).join(', '))} also changed">${agentIcons.alert}</span>`;
}

/** A worker or reviewer under the agent that started it: one line. */
function childCard(agent: AgentView): string {
    const role = Agents.roleLabel(agent);
    return `
        <button class="task-card task-child ${agent.id === agentState.selectedAgentId ? 'selected' : ''} ${agentState.removing.has(agent.id) ? 'removing' : ''}" data-agent="${escapeHtml(agent.id)}">
            <span class="task-line">
                <span class="child-corner">${agentIcons.corner}</span>
                <span class="task-title">${escapeHtml(agent.title)}</span>
                ${role ? `<span class="role-tag role-${escapeHtml(agent.role)}">${role}</span>` : ''}
                ${sideHint(agent)}
                ${cardStatus(agent)}
            </span>
        </button>`;
}

function familyHtml(family: Family): string {
    return taskCard(family.agent) + (family.children.length ? `<div class="task-children">${family.children.map(childCard).join('')}</div>` : '');
}

/** How many interrupted tasks Continue all is offered for; 0 when it isn't. */
function interruptedCount(): number {
    return continuable(
        agentState.agents.filter((agent) => !agentState.removing.has(agent.id)),
        withSideSpending,
    );
}

/** The offer to continue every task Vixen closed on, above the list. */
function renderContinueAll(): void {
    const count = interruptedCount();
    const bar = need('#continue-all');
    bar.hidden = count === 0;
    const html = count
        ? `<span class="continue-all-text">${count} tasks were interrupted</span><button type="button" class="link-button" data-action="continue-all" title="Vixen closed while they worked">Continue all</button>`
        : '';
    // Only when it changed, so the button keeps the keyboard's focus.
    if (bar.dataset.count !== String(count)) bar.innerHTML = html;
    bar.dataset.count = String(count);
}

/** Continue every interrupted task, and say which couldn't. */
function continueAll(): Promise<void> {
    return once('continue-all', async () => {
        const refused = await call<string | null>('continue_all_agents');
        if (refused) toast(refused, 'error');
    });
}

function renderTaskList(): void {
    renderContinueAll();
    const list = need('#task-list');
    const groups = need('#task-groups');
    const projects = need('#task-projects');
    groups.innerHTML = '';
    projects.innerHTML = '';
    if (Agents.ownProjects(agentState.projects).length === 0 && agentState.agents.length === 0 && agentState.archived.length === 0) {
        list.innerHTML = `<div class="task-empty">Ask anything, or add a project to work on its code.<button class="button" data-action="add-project">${agentIcons.folderPlus} Add project</button><button class="button" data-action="new-project">${agentIcons.plus} New project</button></div>`;
        return;
    }
    const visible = Agents.filterAgents(agentState.agents, agentState.projects, agentState.search);
    // The archive and the projects always show, whatever the list holds.
    const archive = archiveGroupHtml();
    projects.innerHTML = projectsGroupHtml();
    if (agentState.agents.length === 0) {
        list.innerHTML = '<div class="task-quiet">No agents yet.</div>';
        groups.innerHTML = archive;
        return;
    }
    if (visible.length === 0) {
        list.innerHTML = '<div class="task-quiet">No agents match your search.</div>';
        groups.innerHTML = archive;
        return;
    }

    const layout = Agents.sidebarLayout(Agents.sectionFamilies(visible), !!agentState.search.trim(), agentState.selectedAgentId, agentState.groupsOpen);
    list.innerHTML = layout.top.map(familyHtml).join('');
    const group = (key: 'working' | 'settled' | 'held', label: string, icon: string, families: Family[]) => {
        if (families.length === 0) return '';
        // The open task stays in sight on hold too, as in the archive, unless the user closes the group over it.
        const shown =
            key === 'held' &&
            !agentState.closedOverTask.has(key) &&
            families.some(({ agent, children }) => [agent, ...children].some(({ id }) => id === agentState.selectedAgentId));
        const open = agentState.groupsOpen[key] || shown;
        return `
            <div class="task-group task-group-${key} ${open ? 'open' : ''}">
                <button class="task-group-head" data-toggle-group="${key}" aria-expanded="${open}">
                    ${icon}<span>${label}</span><span class="task-group-count">${families.length}</span>
                    <span class="task-group-chevron">${agentIcons.chevron}</span>
                </button>
                ${open ? `<div class="task-group-list">${families.map(familyHtml).join('')}</div>` : ''}
            </div>`;
    };
    groups.innerHTML =
        group('working', 'Working', agentIcons.bot, layout.working) +
        group('settled', 'Settled', agentIcons.checkCircle, layout.settled) +
        group('held', 'On hold', agentIcons.pause, layout.held) +
        archive;
}

/** The Archived group: closed unless opened, and open on its own for a search it has hits for or the open task, until closed over it. */
function archiveGroupHtml(): string {
    const searching = agentState.search.trim();
    const found = Archive.searchArchived(agentState.archived, agentState.projects, agentState.search);
    if (found.length === 0) return '';
    const shown = !agentState.closedOverTask.has('archived') && found.some((task) => task.id === agentState.selectedAgentId);
    const open = agentState.groupsOpen.archived || !!searching || shown;
    return `
        <div class="task-group task-group-archive ${open ? 'open' : ''}">
            <button class="task-group-head" data-toggle-group="archived" aria-expanded="${open}">
                ${agentIcons.archive}<span>Archived</span><span class="task-group-count">${found.length}</span>
                <span class="task-group-chevron">${agentIcons.chevron}</span>
            </button>
            ${open ? `<div class="task-group-list">${found.map(archivedCard).join('')}</div>` : ''}
        </div>`;
}

/** The Projects group: every project of the user's, to start an agent in or change its settings. */
function projectsGroupHtml(): string {
    const rows = Agents.sidebarProjects(agentState.projects, agentState.agents, agentState.search);
    if (rows.length === 0) return '';
    const open = agentState.groupsOpen.projects || !!agentState.search.trim();
    // The project the composer is open for, while no task is.
    const composing = agentState.selectedAgentId === null ? newTaskProject()?.id : undefined;
    const row = ({ project, tasks }: Agents.ProjectRow) => `
        <div class="project-row ${project.id === composing ? 'selected' : ''}" data-sidebar-project="${escapeHtml(project.id)}">
            <button class="project-row-main" data-new-agent-in="${escapeHtml(project.id)}" title="New agent in ${escapeHtml(project.name)}">
                ${projectBadgeHtml(project)}
                <span class="project-row-name">${escapeHtml(project.name)}</span>
                ${tasks ? `<span class="project-row-count" title="${tasks === 1 ? '1 task' : `${tasks} tasks`}">${tasks}</span>` : ''}
            </button>
            <button class="icon-button project-row-action" data-project-settings="${escapeHtml(project.id)}" title="${escapeHtml(project.name)} settings">${agentIcons.gear}</button>
        </div>`;
    return `
        <div class="task-group task-group-projects ${open ? 'open' : ''}">
            <button class="task-group-head" data-toggle-group="projects" aria-expanded="${open}">
                ${agentIcons.folder}<span>Projects</span><span class="task-group-count">${rows.length}</span>
                <span class="task-group-chevron">${agentIcons.chevron}</span>
            </button>
            ${open ? `<div class="task-group-list">${rows.map(row).join('')}</div>` : ''}
        </div>`;
}

/** An archived task in the sidebar: where it was, and where a search found it in its conversation. */
function archivedCard(task: ArchivedTask): string {
    const project = projectOf(task);
    const snippet = Archive.matchSnippet(task, agentState.search);
    const status = agentState.removing.has(task.id)
        ? removingHtml(true)
        : Archive.canRestore(task)
          ? `<span class="card-status">${escapeHtml(relativeTime(task.archived?.at ?? task.updated_at))}</span>`
          : `<span class="card-status error" title="Its branch is gone">${agentIcons.alert} No branch</span>`;
    return `
        <button class="task-card archived-card ${task.id === agentState.selectedAgentId ? 'selected' : ''} ${agentState.removing.has(task.id) ? 'removing' : ''}" data-archived="${escapeHtml(task.id)}" title="${escapeHtml(`${task.title}\n${task.branch}`)}">
            <span class="task-title">${escapeHtml(task.title)}</span>
            <span class="task-line">
                ${project ? projectBadgeHtml(project) : badgeHtml('?')}
                <span class="task-project">${escapeHtml(project?.name ?? 'Unknown project')}</span>
                ${status}
            </span>
            ${snippet ? `<span class="task-snippet">${escapeHtml(snippet)}</span>` : ''}
        </button>`;
}

// ---- Main pane -------------------------------------------------------------------

function renderAgentMain(): void {
    dictateOnlyIn(shownComposerKey());
    renderSide();
    const place = commentBoxPlace();
    rememberScroll();
    const main = need('#agent-main');
    const agent = selectedAgent();
    if (agentState.recall?.taskId !== agent?.id) agentState.recall = null;

    if (agentState.projects.length === 0) {
        main.innerHTML = `
            <header class="topbar" data-tauri-drag-region></header>
            <div class="empty">
                <div class="empty-icon">${agentIcons.bot}</div>
                <div class="empty-title">Run coding agents side by side</div>
                <div>Add a git project to start.</div>
                <button class="button button-primary empty-action" data-action="add-project">${agentIcons.folderPlus} Add a project</button>
                <button class="button empty-action" data-action="new-project">${agentIcons.plus} New project</button>
            </div>`;
        return;
    }
    const archived = selectedArchived();
    if (archived) {
        renderArchivedMain(main, archived);
        return;
    }
    if (!agent) {
        renderNewTask(main);
        return;
    }

    const project = projectOf(agent);
    const { panel, terminal, file, browser } = besideShown(agent);
    const typeInBrowserAgain = focusedInBrowser();
    main.innerHTML = `
        <header class="topbar" data-tauri-drag-region>
            <div class="crumbs" data-tauri-drag-region>
                ${project ? projectBadgeHtml(project) : badgeHtml('?')}
                <span class="crumb-muted">${escapeHtml(project?.name ?? '')}</span>
                <span class="crumb-separator">/</span>
                ${parentCrumbHtml(agent)}
                ${titleButtonHtml(agent.title)}
                ${forkedFromHtml(agent)}
            </div>
            <div class="toolbar">
                <div class="segmented segmented-icons" id="view-tabs">${viewTabsHtml(agent)}</div>
                <button class="icon-button ${browser ? 'active' : ''}" data-action="toggle-browser" ${shortcutTitle('Browser', 'browser')}>${agentIcons.globe}</button>
                <button class="icon-button ${terminal ? 'active' : ''}" data-action="toggle-terminal" ${shortcutTitle('Terminal', 'terminal')}>${agentIcons.terminal}</button>
                <button class="icon-button ${panel ? 'active' : ''}" data-action="toggle-panel" title="Worktree panel">${agentIcons.panel}</button>
            </div>
        </header>
        <div id="finish-bar"></div>
        <div class="agent-split ${agentState.terminalBelow ? 'terminal-below' : ''}">
            <div class="agent-row">
            <div class="agent-column">
                <div class="agent-stage ${panel ? 'with-panel' : ''}">
                    <div class="agent-body" id="agent-body" data-files-of="${escapeHtml(agent.id)}"></div>
                    ${agentState.view === 'chat' ? toLatestHtml() : ''}
                    ${panel ? `<aside class="side-panel" id="side-panel">${sidePanelHtml(agent)}</aside>` : ''}
                </div>
                ${agentState.view === 'chat' ? `<div class="composer-dock"><div id="instruction-offer"></div><div id="status-line"></div>${composerHtml(agent)}</div>` : ''}
            </div>
            ${file ? '<div class="resize-handle" data-resize="file" role="separator" tabindex="0" aria-label="Resize the file" title="Drag to resize, double-click to reset"></div><aside class="file-panel" id="file-panel"></aside>' : ''}
            ${browser ? '<div class="resize-handle" data-resize="browser" role="separator" tabindex="0" aria-label="Resize the browser" title="Drag to resize, double-click to reset"></div><aside class="browser-panel" id="browser-panel"></aside>' : ''}
            </div>
            ${terminal ? `<div class="resize-handle" data-resize="terminal" role="separator" tabindex="0" aria-label="Resize the terminal" title="Drag to resize, double-click to reset"></div><aside class="terminal-panel" id="terminal-panel"></aside>` : ''}
        </div>`;
    renderFinishBar();
    renderTerminalPanel(agent);
    const browserPanel = $('#browser-panel');
    if (browserPanel) mountBrowser(agent.id, browserPanel);
    typeInBrowserAgain?.();
    drawFile(diffsShown());
    shownStatusLine = '';
    renderStatusLine();
    renderInstructionOffer();

    if (agentState.view === 'chat') {
        renderTranscript(true);
        autosize($<HTMLTextAreaElement>('#agent-input'));
    } else if (agentState.view === 'changes') {
        renderDiff({ place });
    } else {
        renderComparisons();
    }
}

/**
 * What shows around a task's conversation. An open file or the browser takes the place of the
 * worktree panel, and of a terminal on the side: three columns leave none enough room. A file
 * also covers the browser. What was covered comes back once the other is closed.
 */
function besideShown(agent: AgentView): { panel: boolean; terminal: boolean; file: boolean; browser: boolean } {
    const file = fileIsOpen(agent.id);
    const browser = browserIsOpen(agent.id) && !file;
    const free = !file && !browser;
    return { file, browser, panel: agentState.panelOpen && free, terminal: agentState.terminalOpen && (agentState.terminalBelow || free) };
}

/** Make room beside the conversation for the panel or the terminal. */
function clearBeside(agent: AgentView | null): void {
    closeFile();
    if (agent) setBrowserOpen(agent.id, false);
}

function showBrowser(agent: AgentView, open: boolean): void {
    if (open) closeFile();
    setBrowserOpen(agent.id, open);
    renderAgentMain();
    if (open) focusBrowser(agent.id);
    else $<HTMLTextAreaElement>('#agent-input')?.focus();
}

/** The selected task's changes, once they're loaded. */
function diffsShown(): FileDiff[] | null {
    return agentState.diffFor === agentState.selectedAgentId ? agentState.diff : null;
}

/** The before and after pictures in an agent's conversation. */
function comparisonsOf(agent: AgentView): Comparisons.Comparison[] {
    return Comparisons.comparisons(agentState.transcripts[agent.id] ?? []);
}

/** The task's views: Before and after only once there's a picture in it. */
function viewTabsHtml(agent: AgentView): string {
    const tab = (view: AgentState['view'], title: string, icon: string) =>
        `<button type="button" data-agent-view="${view}" class="${agentState.view === view ? 'active' : ''}" title="${title}">${icon}</button>`;
    const compare = agentState.view === 'compare' || comparisonsOf(agent).length > 0;
    return tab('chat', 'Conversation', agentIcons.chat) + tab('changes', 'Changes', agentIcons.diff) + (compare ? tab('compare', 'Before and after', agentIcons.compare) : '');
}

function renderComparisons(): void {
    const body = $('#agent-body');
    const agent = selectedAgent();
    if (!body || !agent || agentState.view !== 'compare') return;
    const list = comparisonsOf(agent);
    if (!list.length) {
        body.innerHTML = `
            <div class="empty">
                <div class="empty-icon">${agentIcons.compare}</div>
                <div class="empty-title">Nothing to compare yet</div>
                <div>The agent takes pictures when it changes how a page looks.</div>
            </div>`;
        return;
    }
    drawComparisons(body, agent.id, list);
    loadImages(body);
}

/** Show a picture the agent just kept to compare: its tab, the panel's count and the view. */
function noteCompared(entry: Entry): void {
    const agent = selectedAgent();
    if (!agent || entry.kind !== 'tool' || !entry.compared) return;
    const tabs = $('#view-tabs');
    if (tabs) tabs.innerHTML = viewTabsHtml(agent);
    renderSidePanel();
    renderComparisons();
}

/** An archived task: its conversation to read, and Restore or Delete. */
function renderArchivedMain(main: HTMLElement, task: ArchivedTask): void {
    const project = projectOf(task);
    main.innerHTML = `
        <header class="topbar" data-tauri-drag-region>
            <div class="crumbs" data-tauri-drag-region>
                ${project ? projectBadgeHtml(project) : badgeHtml('?')}
                <span class="crumb-muted">${escapeHtml(project?.name ?? '')}</span>
                <span class="crumb-separator">/</span>
                ${titleButtonHtml(task.title)}
                <span class="role-tag role-archived">Archived</span>
            </div>
        </header>
        <div class="agent-split">
            <div class="agent-column">
                <div class="agent-stage"><div class="agent-body" id="agent-body"></div>${toLatestHtml()}</div>
                <div class="composer-dock">
                    <div class="archived-bar" id="archived-bar">${archivedBarHtml(task)}</div>
                </div>
            </div>
        </div>`;
    renderTranscript(true);
}

/** What an archived task's bar says, and its Delete and Restore, or that it's being deleted. */
function archivedBarHtml(task: ArchivedTask): string {
    const deleting = agentState.removing.has(task.id);
    const restorable = Archive.canRestore(task) && !deleting;
    return `
        ${agentIcons.archive}
        <span class="archived-note">${escapeHtml(deleting ? 'Deleting its branch and conversation…' : Archive.archivedNote(task))}</span>
        <button type="button" class="button" data-action="delete-archived" ${deleting ? 'disabled' : ''}>${deleting ? '<span class="spinner"></span> Deleting…' : `${agentIcons.trash} Delete…`}</button>
        <button type="button" class="button button-primary" data-action="restore" ${restorable ? '' : 'disabled'}>${agentIcons.undo} Restore</button>`;
}

/** The built-in terminal: the agent's shell, once its worktree exists. */
function renderTerminalPanel(agent: AgentView, { focus = false }: { focus?: boolean } = {}): void {
    const panel = $('#terminal-panel');
    if (!panel) return;
    const folder = agent.worktree.split('/').pop() ?? agent.worktree;
    const state = Agents.worktreeState(agent);
    panel.innerHTML = `
        <header class="terminal-head">
            ${agentIcons.terminal}<span class="terminal-title">Terminal</span>
            <span class="terminal-path mono" title="${escapeHtml(agent.worktree)}">${escapeHtml(folder)}</span>
            <button class="icon-button" data-action="toggle-terminal" ${shortcutTitle('Hide the terminal', 'terminal')}>${agentIcons.cross}</button>
        </header>
        ${
            state === 'ready'
                ? '<div class="terminal-slot" id="terminal-slot"></div>'
                : state === 'looking'
                  ? '<div class="terminal-waiting">The agent only reads your project so far. The terminal opens in its own worktree once it changes something.</div>'
                  : '<div class="terminal-waiting"><span class="spinner"></span> The terminal opens in the agent’s worktree once it’s ready.</div>'
        }`;
    const slot = $('#terminal-slot');
    if (slot) mountTerminal(agent.id, slot, { focus });
}

function parentOf(agent: AgentView | null): AgentView | null {
    return agent?.parent_id ? (agentState.agents.find((candidate) => candidate.id === agent.parent_id) ?? null) : null;
}

/** The open task's title: a click opens the menu of what can be done with the task. */
function titleButtonHtml(title: string): string {
    return `<button type="button" class="crumb-menu" data-action="title-menu" aria-haspopup="menu"><span class="crumb-title" title="${escapeHtml(title)}">${escapeHtml(title)}</span>${agentIcons.chevron}</button>`;
}

function parentCrumbHtml(agent: AgentView): string {
    const parent = parentOf(agent);
    if (!parent) return '';
    return `<button class="crumb-link" data-agent="${escapeHtml(parent.id)}" title="Open ${escapeHtml(parent.title)}">${escapeHtml(parent.title)}</button><span class="crumb-separator">/</span>`;
}

/** A small link in a fork's header to the task it came from, or its name once that's gone. */
function forkedFromHtml(agent: AgentView): string {
    const source = Agents.forkSource(agent, agentState.agents);
    if (!source) return '';
    const label = `${agentIcons.fork}<span>Forked from “${escapeHtml(source.title)}”</span>`;
    return source.id
        ? `<button class="crumb-fork" data-open-agent="${escapeHtml(source.id)}" title="Open “${escapeHtml(source.title)}”">${label}</button>`
        : `<span class="crumb-fork" title="“${escapeHtml(source.title)}” is gone">${label}</span>`;
}

/** What agent `id`'s message box holds: the message being recalled, or else its draft. */
function messageShown(id: string): string {
    return recalledText(agentState.recall, id) ?? agentState.drafts[id] ?? '';
}

function composerHtml(agent: AgentView): string {
    const placeholder = isBusy(agent) ? 'Add to this task…' : 'Ask a follow-up…';
    return `
        <form class="composer" id="agent-composer">
            ${commandMenuHtml()}
            ${attachmentsHtml(agent.id)}
            <textarea id="agent-input" rows="1" placeholder="${escapeHtml(placeholder)}" spellcheck="false">${escapeHtml(messageShown(agent.id))}</textarea>
            <div class="composer-bar">
                <div class="composer-options">${attachButtonHtml()}<span id="side-slot">${sideButtonHtml(agent)}</span></div>
                <div class="composer-actions">
                    <span id="context-slot">${contextMeterHtml(agent)}</span>
                    <span id="permission-slot">${permissionChipHtml(agent)}</span>
                    <span id="model-slot">${modelPickerHtml(agent)}</span>
                    <span id="dictation-slot">${dictationButtonHtml()}</span>
                    <button class="send-button" type="submit" ${sendHint('title', 'Send ({key})')}>${agentIcons.send}</button>
                </div>
            </div>
        </form>`;
}

/** How full the chat is, beside the model that reads it: opens what that means, and summarizing it now. */
function contextMeterHtml(agent: AgentView | null): string {
    const meter = Agents.contextMeter(agent?.context);
    if (!agent || !meter) return '';
    const open = agentState.openMenu === 'context';
    const ring =
        meter.percent === null
            ? ''
            : `<svg class="context-ring" viewBox="0 0 16 16" aria-hidden="true"><circle cx="8" cy="8" r="6"/><circle class="context-fill" cx="8" cy="8" r="6" pathLength="100" stroke-dasharray="${meter.percent} 100"/></svg>`;
    return `
        <div class="dropdown context-picker ${meter.high ? 'high' : ''} ${open ? 'open' : ''}">
            <button type="button" class="dropdown-button" data-context-menu="1" aria-haspopup="dialog" aria-expanded="${open}" title="Context: ${escapeHtml(meter.used)}" aria-label="Context ${escapeHtml(meter.label)}">${ring}<span>${ring ? '' : 'Context '}${escapeHtml(meter.label)}</span></button>
            ${open ? contextMenuHtml(agent, meter) : ''}
        </div>`;
}

function contextMenuHtml(agent: AgentView, meter: Agents.ContextMeter): string {
    const waits = Agents.summarizeWaits(agent);
    const bar =
        meter.percent === null
            ? ''
            : `<div class="context-bar" role="meter" aria-label="Context" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${meter.percent}"><span style="width: ${meter.percent}%"></span></div>`;
    return `
        <div class="dropdown-menu context-menu-panel" role="dialog" aria-label="Context">
            <div class="context-head"><strong>Context</strong><span>${escapeHtml(meter.used)}</span></div>
            ${bar}
            ${agent.summarizing ? '<p><span class="spinner"></span> Being summarized now, to make room.</p>' : ''}
            ${waits === null ? '' : `<button type="button" class="context-summarize" data-summarize="1" ${waits ? 'disabled' : ''}>${agentIcons.tokens}<span>Summarize Now${waits && !agent.summarizing ? `<small>${escapeHtml(waits)}</small>` : ''}</span></button>`}
        </div>`;
}

/** Have the agent summarize its chat now, leaving what's being typed where it is. */
async function summarizeChat(agent: AgentView): Promise<void> {
    agentState.openMenu = null;
    renderPickers();
    await once(`send:${agent.id}`, () => call('send_to_agent', { id: agent.id, text: '/compact', images: [] }));
}

/** Whether the Claude limit is what a waiting task waits for. */
function limitHolds(agent: AgentView): boolean {
    return Agents.heldByLimitUntil(agent, agentState.agents, Settings.parseChoice(defaultsOf(agent).model).provider, undefined, claudeAccounts()) !== null;
}

/** That a task spent its own limit, with a way to go on. */
function ownLimitHtml(agent: AgentView, cancel = ''): string {
    const step = escapeHtml(Agents.formatCost(budgetStep(agent)));
    return `<div class="status-line attention">${agentIcons.coin} Reached its ${escapeHtml(Agents.formatCost(agent.budget_usd))} spending limit.<button class="link-button" data-action="raise-budget">Allow ${step} more</button>${cancel}</div>`;
}

function statusLineHtml(agent: AgentView): string {
    if (agentState.removing.has(agent.id)) {
        const what =
            agent.role === 'reviewer' ? 'Discarding the review…' : `Discarding: stopping the agent and removing its worktree${agent.existing_branch ? '' : ' and branch'}…`;
        return `<div class="status-line"><span class="spinner"></span> ${what}</div>`;
    }
    const hold = Hold.heldBy(agent, agentState.agents)?.on_hold;
    if (hold)
        return `<div class="status-line">${agentIcons.pause} ${escapeHtml(Hold.holdLine(hold))}<button class="link-button" data-action="bring-back">Bring back</button></div>`;
    const tools = (agentState.transcripts[agent.id] ?? []).filter((entry) => entry.kind === 'tool').length;
    // What to do with a task that's finished on GitHub comes first.
    const elsewhere = movingTo(agent.id) || (agent.status === 'idle' && !agent.limit_wait && Agents.pullRequestEnding(agent));
    const ownLimit = Agents.budgetState(withSideSpending(agent))?.reached ?? false;
    const limit = elsewhere ? null : limitLine(agent, state.spending?.reached, ownLimit);
    const cancel = agent.limit_wait?.spending ? '<button class="link-button" data-action="cancel-limit-wait" title="Leave it stopped">Cancel</button>' : '';
    if (limit) {
        const anyway = '<button class="link-button" data-action="go-on-over-limit" title="No limit until midnight">Go on today</button>';
        const change = '<button class="link-button" data-action="change-limit">Change limit</button>';
        return `<div class="status-line wraps ${limit.offer ? 'attention' : ''}">${agentIcons.coin} ${escapeHtml(limit.text)}${limit.offer ? anyway + change : ''}${cancel}</div>`;
    }
    // Held back by the limit for all agents too, which no longer stops it.
    if (ownLimit && cancel && !elsewhere && !isBusy(agent)) return ownLimitHtml(agent, cancel);
    if (isStopping(agent.id) && isBusy(agent)) return '<div class="status-line"><span class="spinner"></span> Stopping…</div>';
    switch (agent.status) {
        case 'preparing': {
            const step = Agents.runningSetup(agentState.transcripts[agent.id] ?? []);
            return `<div class="status-line"><span class="spinner"></span> ${escapeHtml(step ?? 'Setting up the worktree')}…</div>`;
        }
        case 'queued': {
            const first = agent.after ? agentState.agents.find((candidate) => candidate.id === agent.after) : null;
            const archivedFirst = agent.after ? agentState.archived.find((candidate) => candidate.id === agent.after) : null;
            const why = agent.after
                ? first
                    ? `Starts once “${escapeHtml(first.title)}” is merged`
                    : archivedFirst
                      ? `Waits for “${escapeHtml(archivedFirst.title)}”, which is archived`
                      : 'The task it waited for was discarded'
                : limitHolds(agent)
                  ? 'Starts once the Claude limit resets'
                  : 'Starts when another agent finishes';
            return `<div class="status-line">${agentIcons.clock} ${why}<button class="link-button" data-action="start-now">Start now</button></div>`;
        }
        case 'working': {
            const doing = shownActivity(agent, agentState.transcripts[agent.id] ?? []);
            // Always drawn, empty before the first call, so the line keeps its shape as it changes.
            const count = `<span class="status-count">${tools ? `· ${tools} tool ${tools === 1 ? 'call' : 'calls'}` : ''}</span>`;
            return `<div class="status-line"><span class="spinner"></span><span class="status-activity">${doing ? activityHtml(doing) : 'Working…'}</span><span class="status-elapsed" id="status-elapsed"></span>${count}<button class="link-button" data-action="stop">Stop</button></div>`;
        }
        case 'needs_you': {
            const waits = Agents.activity(agentState.transcripts[agent.id] ?? [], agent.status)?.verb ?? '';
            return `<div class="status-line attention">${agentIcons.shield} ${escapeHtml(waits)}<button class="link-button" data-action="stop">Stop</button></div>`;
        }
        case 'failed':
            return `<div class="status-line error">${agentIcons.alert} The agent stopped with an error.<button class="link-button" data-action="continue">Try again</button></div>`;
        default:
            if (ownLimit) return ownLimitHtml(agent);
            if (movingTo(agent.id)) {
                return `<div class="status-line"><span class="spinner"></span> Moving to “${escapeHtml(movingTo(agent.id))}”…</div>`;
            }
            if (agent.limit_wait) {
                return `<div class="status-line wraps">${agentIcons.clock} ${escapeHtml(Agents.limitWaitLabel(agent.limit_wait))}<button class="link-button" data-action="continue">Continue now</button><button class="link-button" data-action="other-account" aria-haspopup="menu">Continue on another account</button><button class="link-button" data-action="cancel-limit-wait" title="Leave it stopped after the reset">Cancel</button></div>`;
            }
            const ending = Agents.pullRequestEnding(agent);
            if (ending) {
                return `<div class="status-line">${agentIcons.pullRequest} ${escapeHtml(ending)}<button class="link-button" data-action="archive">Archive</button></div>`;
            }
            if (agent.waits_to_continue) {
                const why = limitHolds(agent) ? 'Continues once the Claude limit resets' : 'Continues when another agent finishes';
                return `<div class="status-line">${agentIcons.clock} ${why}<button class="link-button" data-action="continue">Continue now</button></div>`;
            }
            return agent.interrupted
                ? `<div class="status-line">${agentIcons.clock} Vixen closed while this agent was working.<button class="link-button" data-action="continue">Continue</button></div>`
                : '';
    }
}

function sidePanelHtml(agent: AgentView): string {
    const project = projectOf(agent);
    const ready = !!agent.base_commit;
    const totals = agentState.diffFor === agent.id && agentState.diff ? Agents.diffTotals(agentState.diff) : null;
    const looking = Agents.worktreeState(agent) === 'looking';
    return `
        <div class="panel-section">
            ${menuRowHtml('open-in', agentIcons.editor, 'Open in…', !ready)}
            <button class="panel-row" data-action="run-again" title="Start again with this task's first message">${agentIcons.repeat}<span>Run again</span></button>
            ${agent.role === 'reviewer' ? '' : `<button class="panel-row" data-action="fork" ${Agents.canFork(agent) ? '' : 'disabled'} title="A new task from this one as it is now">${agentIcons.fork}<span>Fork</span></button>`}
            ${looking ? `<div class="panel-row static" title="Gets its own worktree once it changes something">${agentIcons.branch}<span>No worktree yet</span></div>` : ''}
        </div>
        ${
            Agents.isScratch(project)
                ? ''
                : `<div class="panel-section">
            <button class="panel-row" data-action="project-settings">${agentIcons.gear}<span>Project settings</span></button>
            <button class="panel-row" data-action="project-env" title="The project’s own .env, which new tasks copy">${agentIcons.key}<span>Edit .env</span></button>
        </div>`
        }
        ${appSectionHtml(agent, ready)}
        ${actionsSectionHtml(agent)}
        ${standingHtml(agent)}
        ${looking ? '' : pullRequestHtml(agent, canFinishNow(agent))}
        <div class="panel-section">
            ${looking ? '' : worktreeRowsHtml(agent, totals)}
            <div class="panel-row static" title="${escapeHtml(agentModelLabel(agent))}">${agentIcons.bot}<span>Model</span><span class="panel-value panel-model">${escapeHtml(agentModelLabel(agent))}</span></div>
            ${accountRowHtml(agent)}
            ${withSideSpending(agent).cost_usd > 0 || agent.budget_usd ? `<div class="panel-row static">${agentIcons.coin}<span>Cost</span><span class="panel-value">${escapeHtml(Agents.budgetState(withSideSpending(agent))?.label ?? Agents.formatCost(withSideSpending(agent).cost_usd))}</span></div>` : ''}
            ${Agents.tokenTotal(agent.tokens) > 0 ? `<div class="panel-row static" title="${escapeHtml(Agents.tokenBreakdown(agent.tokens))}">${agentIcons.tokens}<span>Tokens</span><span class="panel-value">${escapeHtml(Agents.formatTokens(Agents.tokenTotal(agent.tokens)))}</span></div>` : ''}
            ${savedRowHtml(agent)}
        </div>`;
}

/** The Claude account a task runs on, when that isn't the default one. */
function accountRowHtml(agent: AgentView): string {
    const name = accountName(agent, claudeAccounts());
    return name
        ? `<div class="panel-row static" id="panel-account" title="The Claude account this task runs on">${agentIcons.key}<span>Account</span><span class="panel-value panel-text">${escapeHtml(name)}</span></div>`
        : '';
}

/** What the code map saved this chat in all, once the chat used tokens. */
function savedRowHtml(agent: AgentView): string {
    if (Agents.tokenTotal(agent.tokens) === 0 && agent.code_map_saved.tokens <= 0) return '';
    const saved = Agents.savedLabel(agent.code_map_saved);
    return `<div class="panel-row static" id="panel-code-map-saved" title="Code the chat left out, counted with every request like Tokens.">${agentIcons.codeMap}<span>Saved</span><span class="panel-value">${escapeHtml(saved)}</span></div>`;
}

/** The branch and its changes: only once the agent has a worktree. */
function worktreeRowsHtml(agent: AgentView, totals: ReturnType<typeof Agents.diffTotals> | null): string {
    const changed = totals && (totals.additions || totals.deletions);
    const compared = comparisonsOf(agent).length;
    return `
            ${copyRowHtml(agentIcons.branch, 'branch name', agent.branch, `Branched from ${agent.base_branch}. Click to copy.`)}
            ${belowRowHtml(agent)}
            <button class="panel-row" data-agent-view="changes">${agentIcons.diff}<span>Changes</span>
                <span class="panel-value">${changed ? `<span class="additions">+${totals.additions}</span> <span class="deletions">−${totals.deletions}</span>` : totals ? 'None' : agentState.diffLoading ? '<span class="spinner"></span>' : ''}</span>
            </button>
            ${compared ? `<button type="button" class="panel-row" data-agent-view="compare">${agentIcons.compare}<span>Before and after</span><span class="panel-value">${Comparisons.pagesLabel(compared)}</span></button>` : ''}`;
}

/** For a stacked task, the task it builds on, to open; it merges into that task's branch. */
function belowRowHtml(agent: AgentView): string {
    const below = agent.stacked_on ? agentState.agents.find((candidate) => candidate.id === agent.stacked_on) : null;
    if (!below) return '';
    return `<button class="panel-row" data-open-agent="${escapeHtml(below.id)}" title="Merges into ${escapeHtml(below.branch)} until that task is merged">${agentIcons.layers}<span>Builds on</span><span class="panel-value panel-text">${escapeHtml(below.title)}</span></button>`;
}

/** A panel row with a name to copy, shown whole in its tooltip as it may not fit. */
function copyRowHtml(icon: string, name: string, copied: string, title: string, label = ''): string {
    const value = escapeHtml(copied);
    const text = label ? `<span>${label}</span><span class="panel-value panel-text mono">${value}</span>` : `<span class="mono panel-branch">${value}</span>`;
    return `<button type="button" class="panel-row panel-copy" data-copy="${value}" aria-label="${escapeHtml(`Copy ${name}: ${copied}`)}" title="${value}\n${escapeHtml(title)}">${icon}${text}<span class="panel-copy-icon" aria-hidden="true">${agentIcons.copy}</span></button>`;
}

/** A panel row that opens a menu of what can be done there. */
function menuRowHtml(menu: string, icon: string, label: string, disabled = false, extra = ''): string {
    return `<button class="panel-row panel-menu-row" data-panel-menu="${menu}" ${disabled ? 'disabled' : ''} aria-haspopup="menu">${icon}<span>${label}</span>${extra}<span class="panel-chevron">${agentIcons.chevron}</span></button>`;
}

/** What each menu row offers. Items run the same actions the shortcuts and right-click menus do. */
function panelMenuItems(menu: string | undefined, agent: AgentView): MenuEntry[] {
    const finish = canFinishNow(agent);
    const parent = parentOf(agent);
    const run = (action: string) => () => handleAction(action, agent);
    const discard = (label: string) => ({ label, icon: agentIcons.trash, danger: true, run: run('discard') });
    const archive = { label: 'Archive…', icon: agentIcons.archive, hidden: !!agent.parent_id, disabled: once.has(finishKey(agent.id)), run: run('archive') };
    // No project's repository is Vixen's own, with nowhere to push to.
    const scratch = Agents.isScratch(projectOf(agent));
    const branch = branchOf(agent.id);
    // Until the branch is read, what can't be done says why when it's tried.
    const noPullRequest = scratch || (!agent.pull_request && branch?.pull_requests === false);
    const wording = mergeWordingOf(agent);
    switch (menu) {
        case 'open-in':
            return openInItems((target) => call('open_agent_in', { id: agent.id, target }), !agent.base_commit);
        case 'app':
            return [
                { label: 'Preview Beside Chat', icon: agentIcons.panel, disabled: !agent.base_commit, run: () => showBrowser(agent, true) },
                { label: 'Preview in Your Browser', icon: agentIcons.globe, disabled: !agent.base_commit, run: run('preview') },
                { label: 'Restart in Your Browser', icon: agentIcons.globe, hidden: !agent.app_needs_restart, run: run('dev-restart') },
                { label: 'Show Logs', icon: agentIcons.logs, disabled: !agent.base_commit, run: run('dev-logs') },
                { label: 'Stop App', icon: agentIcons.stopSquare, hidden: !agent.dev_server, run: run('dev-stop') },
            ];
        case 'actions':
            return actionMenuEntries(agent);
        case 'update':
            return [
                { label: `Update from ${agent.base_branch}`, icon: agentIcons.branch, disabled: !finish, run: run('update-from-base') },
                { label: 'Ask Agent to Update', icon: agentIcons.chat, disabled: !agent.base_commit, run: run('ask-update') },
            ];
        case 'finish':
            if (agent.role === 'reviewer')
                return [
                    { label: 'Send Review to Agent', icon: agentIcons.send, disabled: !(finish && parent), run: run('send-review') },
                    ContextMenu.SEPARATOR,
                    discard('Discard Review'),
                ];
            if (agent.role === 'worker') {
                return [
                    { label: 'Commit', icon: agentIcons.check, disabled: !finish, run: run('commit') },
                    { label: 'Commit and Merge into Lead', icon: agentIcons.merge, disabled: !(finish && parent), run: run('merge') },
                    { label: 'Review Changes', icon: agentIcons.review, disabled: !Agents.canReview(agent, agentState.agents), run: run('review') },
                    ContextMenu.SEPARATOR,
                    discard('Discard'),
                ];
            }
            return [
                { label: 'Commit', icon: agentIcons.check, disabled: !finish, run: run('commit') },
                { label: 'Commit and Push', icon: agentIcons.send, hidden: scratch || branch?.to_push === null, disabled: !finish, run: run('push') },
                {
                    label: agent.pull_request ? 'Commit and Push to Pull Request' : 'Commit, Push and Open Pull Request',
                    icon: agentIcons.pullRequest,
                    hidden: noPullRequest,
                    disabled: !finish,
                    run: run('pull-request'),
                },
                { label: wording?.menu ?? '', icon: agentIcons.merge, hidden: !wording, disabled: !finish, run: run('merge') },
                {
                    label: 'Ask Agent to Merge…',
                    icon: agentIcons.chat,
                    hidden: !Finish.canAskToMerge({ task: agent, branch, scratch }),
                    disabled: !finish,
                    run: () => askToMerge(agent).catch(() => {}),
                },
                { label: 'Review Changes', icon: agentIcons.review, disabled: !Agents.canReview(agent, agentState.agents), run: run('review') },
                ContextMenu.SEPARATOR,
                { label: 'New Task on Top…', icon: agentIcons.layers, disabled: !Agents.stackable([agent], agent.project_id).length, run: run('new-task-on-top') },
                ContextMenu.SEPARATOR,
                { label: 'Merge When Ready', icon: agentIcons.clock, checked: Agents.mergesWhenReady(agent, false), run: () => setMergeWhenReady(agent, false) },
                { label: 'Merge When Ready, After a Review', icon: agentIcons.review, checked: Agents.mergesWhenReady(agent, true), run: () => setMergeWhenReady(agent, true) },
                ContextMenu.SEPARATOR,
                archive,
                discard('Discard'),
            ];
        default:
            return [];
    }
}

/** Switch merging when ready on with or without a review, or off when that's what it does already. */
function setMergeWhenReady(agent: AgentView, review: boolean): void {
    const on = !Agents.mergesWhenReady(agent, review);
    call('set_merge_when_ready', { id: agent.id, on, review })
        .then(() => {
            if (on) toast(review ? 'Merges once a reviewer approves and the checks pass.' : 'Merges once its checks pass.');
        })
        .catch(() => {});
}

/** Show on a menu row that its action is under way; the panel's next render clears it. */
function showRowBusy(menu: string, text: string): void {
    const id = selectedAgent()?.id;
    if (menu === 'finish') {
        if (id && once.has(finishKey(id))) finishingLabels.set(id, text);
        renderFinishBar();
        return;
    }
    const row = document.querySelector<HTMLButtonElement>(`[data-panel-menu="${menu}"]`);
    if (!row) return;
    row.disabled = true;
    row.querySelector('.panel-chevron')?.remove();
    row.querySelector('.panel-value')?.remove();
    row.insertAdjacentHTML('beforeend', `<span class="panel-value"><span class="spinner"></span> ${escapeHtml(text)}</span>`);
}

/** Open a panel row's menu just under it. */
function openPanelMenu(row: HTMLElement, agent: AgentView): void {
    const box = (row.closest('.panel-split, .finish-actions') ?? row).getBoundingClientRect();
    ContextMenu.openUnder(box, panelMenuItems(row.dataset.panelMenu, agent), row.matches('.panel-row'));
}

/** Warnings about conflicts to come: other agents changing the same files, and a base branch that moved on. */
function standingHtml(agent: AgentView): string {
    if (agent.role === 'reviewer') return '';
    const overlaps = Agents.overlaps(agent, agentState.agents);
    const clashes = Agents.baseClashes(agent);
    if (!overlaps.length && !agent.behind) return '';
    const rows = overlaps.map(
        (overlap) => `
            <button class="panel-row warning-row" data-open-agent="${escapeHtml(overlap.agent.id)}" title="Also changed by ${escapeHtml(overlap.agent.title)}: ${escapeHtml(overlap.files.join(', '))}">
                ${agentIcons.alert}<span class="panel-name">Also changed by ${escapeHtml(overlap.agent.title)}</span><span class="panel-value mono">${escapeHtml(Agents.fileList(overlap.files, 2))}</span>
            </button>`,
    );
    if (agent.behind) {
        const commits = `${agent.behind} new ${agent.behind === 1 ? 'commit' : 'commits'}`;
        rows.push(`
            <div class="panel-row static ${clashes.length ? 'warning-row' : ''}" title="${escapeHtml(clashes.length ? `${agent.base_conflicts ? 'Conflicts in' : 'Both changed'} ${clashes.join(', ')}` : `Changed since: ${(agent.base_files ?? []).join(', ')}`)}">
                ${agentIcons.branch}<span>${escapeHtml(Agents.newestBase(agent))} has ${commits}</span>${clashes.length ? `<span class="panel-value mono">${escapeHtml(Agents.fileList(clashes, 2))}</span>` : ''}
            </div>
            ${menuRowHtml('update', agentIcons.refresh, 'Update')}`);
    }
    return `<div class="panel-section">${rows.join('')}</div>`;
}

async function updateFromBase(agent: AgentView): Promise<void> {
    showRowBusy('update', 'Updating…');
    try {
        toast(await call<string>('update_agent_from_base', { id: agent.id }));
    } catch {
        renderSidePanel();
    } finally {
        forgetBranch(agent.id);
        void lookAtBranch(agent.id);
    }
}

function askToUpdate(agent: AgentView): void {
    const clashes = Agents.baseClashes(agent);
    // The local branch may lack what was merged on GitHub: then the remote's is the one to take in.
    const base = Agents.newestBase(agent);
    const text =
        `${base} has moved on since you started (${agent.behind} new ${agent.behind === 1 ? 'commit' : 'commits'}). ` +
        `Bring this branch up to date: commit your work, run \`git ${agent.existing_branch ? 'merge' : 'rebase'} ${base}\`, resolve any conflicts keeping what both sides meant, and run the tests.` +
        (clashes.length ? (agent.base_conflicts ? ` These files conflict: ${clashes.join(', ')}.` : ` It changed some of the files you did: ${clashes.join(', ')}.`) : '');
    call('send_to_agent', { id: agent.id, text }).catch(() => {});
}

/** The agent's app: where it runs, its own database and mail username, and the dev server. */
function appSectionHtml(agent: AgentView, ready: boolean): string {
    const env = agent.env;
    if (!env.port && !env.database && !env.mail_user) return '';
    const address = Agents.appAddress(agent);
    const running = agent.dev_server;
    return `
        <div class="panel-section">
            ${
                address
                    ? menuRowHtml(
                          'app',
                          agentIcons.globe,
                          'App',
                          !ready,
                          `<span class="panel-value mono" title="${escapeHtml(address.title)}">${running ? '<span class="live-dot"></span>' : ''}${escapeHtml(address.short)}</span>`,
                      )
                    : ''
            }
            ${env.database ? copyRowHtml(agentIcons.database, 'database name', env.database.name, `Its own ${env.database.connection === 'pgsql' ? 'PostgreSQL' : 'MySQL'} database, dropped when the agent is merged or discarded. Click to copy.`, 'Database') : ''}
            ${env.mail_user ? copyRowHtml(agentIcons.mail, 'mail username', env.mail_user, 'The SMTP username its app sends mail with. Click to copy.', 'Mail as') : ''}
        </div>`;
}

async function previewAgent(agent: AgentView): Promise<void> {
    showRowBusy('app', 'Starting…');
    try {
        await call('preview_agent', { id: agent.id });
    } catch {
        // The error toast says why; the output usually says more.
    } finally {
        renderSidePanel();
    }
}

async function openDevLogs(agent: AgentView): Promise<void> {
    const view = await call<DevServerView>('agent_dev_server', { id: agent.id });
    openLogDrawer({
        key: `agent:${agent.id}`,
        title: `${agent.title} · app`,
        subtitle: view.command ? `$ ${view.command}` : 'No dev command: set one in the project settings',
        lines: view.logs,
        empty: "The app isn't running. Open its preview to start it.",
    });
}

/** The sections of a project's settings, in the order of their menu. */
const PROJECT_SECTIONS = [
    { id: 'agents', label: 'Agents' },
    { id: 'permissions', label: 'Permissions' },
    { id: 'worktrees', label: 'Worktrees' },
    { id: 'app', label: 'App' },
    { id: 'languages', label: 'Languages' },
    { id: 'git', label: 'Checks and Git' },
    { id: 'actions', label: 'Actions' },
];

/** The section shown last, kept while Vixen runs, so settings that failed to save open where they were. */
let projectSection = 'agents';

/** Show one section of the open project settings. The others keep what was typed in them. */
function showProjectSection(id: string): void {
    projectSection = id;
    for (const section of PROJECT_SECTIONS) {
        const shown = section.id === id;
        need(`#ps-section-${section.id}`).hidden = !shown;
        const button = need(`[data-ps-section="${section.id}"]`);
        button.classList.toggle('active', shown);
        button.setAttribute('aria-current', shown ? 'page' : 'false');
    }
    need('.project-settings-panels').scrollTop = 0;
}

/**
 * How a project's worktrees are set up, its app is run, and the user's own actions in it. When
 * a save fails, the dialog opens again with what was typed, as `retry`.
 */
/** Open the settings of a project at its App section, where its dev command is. */
function editProjectApp(projectId: string): Promise<void> {
    projectSection = 'app';
    return editProjectSettings(projectId);
}

async function editProjectSettings(projectId: string | undefined, retry?: ProjectSettings): Promise<void> {
    const project = agentState.projects.find((candidate) => candidate.id === projectId);
    if (!project) return;
    const {
        settings: known,
        repo_script: repoScript,
        repo_teardown: repoTeardown,
        suggested_check: suggestedCheck,
        start_snapshots: startSnapshots,
    } = await call<ProjectSettingsView>('project_settings', { projectId });
    const settings = retry ?? known;
    const offer = Agents.checkOffer(settings.check_command ?? '', suggestedCheck);
    const lines = (list: string[]) => escapeHtml(list.join('\n'));
    const dialog = showDialog({
        title: `${project.name} settings`,
        wide: true,
        body: `
            <div class="project-settings">
                <nav class="settings-nav" id="ps-nav" aria-label="Project settings sections">${PROJECT_SECTIONS.map(
                    ({ id, label }) => `<button type="button" class="settings-nav-item" data-ps-section="${id}">${label}</button>`,
                ).join('')}</nav>
                <div class="project-settings-panels">
                <section class="form-stack" id="ps-section-agents" hidden>
                <div class="field-inline">
                    <span class="field-text"><span class="field-label">Model</span><span class="field-help">For new tasks, unless you pick another.</span></span>
                    ${selectMenuHtml({
                        id: 'ps-model',
                        name: 'Model',
                        value: ProjectDefaults.modelMenuValue(settings.defaults.model),
                        options: ProjectDefaults.modelOptions(agentState.modelGroups, settings.defaults.model),
                    })}
                </div>
                <div class="field-inline">
                    <span class="field-text"><span class="field-label">Effort</span></span>
                    ${selectMenuHtml({
                        id: 'ps-effort',
                        name: 'Effort',
                        value: ProjectDefaults.menuValue(settings.defaults.effort),
                        options: ProjectDefaults.effortOptions,
                    })}
                </div>
                <div class="field-inline">
                    <span class="field-text"><span class="field-label">Spending limit</span><span class="field-help">For each new agent.</span></span>
                    ${selectMenuHtml({
                        id: 'ps-budget',
                        name: 'Spending limit',
                        value: ProjectDefaults.menuValue(settings.defaults.agent_budget),
                        options: ProjectDefaults.budgetOptions,
                    })}
                </div>
                <label class="field">
                    <span class="field-label">Instructions</span>
                    <textarea class="input" id="ps-instructions" rows="3" spellcheck="false" placeholder="For example: use pnpm, never npm.">${escapeHtml(settings.defaults.instructions)}</textarea>
                    <span class="field-help">Added to your instructions from Settings.</span>
                </label>
                </section>
                <section class="form-stack" id="ps-section-permissions" hidden>
                <div class="field-inline">
                    <span class="field-text"><span class="field-label">Permission mode</span><span class="field-help">What agents may do without asking.</span></span>
                    ${selectMenuHtml({
                        id: 'ps-permission',
                        name: 'Permission mode',
                        value: ProjectDefaults.menuValue(settings.defaults.permission_mode),
                        options: ProjectDefaults.permissionOptions,
                    })}
                </div>
                <label class="field">
                    <span class="field-label">Always allow</span>
                    <textarea class="input mono" id="ps-allow" rows="2" spellcheck="false" placeholder="Bash(npm test:*)&#10;WebFetch(domain:docs.rs)">${lines(settings.rules?.allow ?? [])}</textarea>
                    <span class="field-help">Run without asking. One per line, such as <code>Bash(npm test:*)</code> or <code>Edit(src/**)</code>.</span>
                </label>
                <label class="field">
                    <span class="field-label">Never allow</span>
                    <textarea class="input mono" id="ps-deny" rows="2" spellcheck="false" placeholder="Bash(git push:*)&#10;Read(.env)">${lines(settings.rules?.deny ?? [])}</textarea>
                    <span class="field-help">Never run, even if allowed above.</span>
                </label>
                </section>
                <section class="form-stack" id="ps-section-worktrees" hidden>
                <label class="field">
                    <span class="field-label">Files to copy</span>
                    <textarea class="input mono" id="ps-files" rows="2" spellcheck="false">${lines(settings.copy_files)}</textarea>
                    <span class="field-help">Copied into each new worktree, one per line, such as <code>.env</code>.</span>
                </label>
                <label class="field">
                    <span class="field-label">Folders to copy</span>
                    <textarea class="input mono" id="ps-folders" rows="2" spellcheck="false">${lines(settings.copy_folders)}</textarea>
                    <span class="field-help">Cloned into each new worktree, such as <code>node_modules</code>.</span>
                </label>
                <label class="field-inline">
                    <span class="field-text"><span class="field-label">Copy build output</span><span class="field-help">Clone a Rust project's <code>target</code>, so first builds are quick.</span></span>
                    <input type="checkbox" role="switch" id="ps-build" ${(settings.clone_build_output ?? true) ? 'checked' : ''}>
                </label>
                <label class="field">
                    <span class="field-label">Setup script</span>
                    <textarea class="input mono" id="ps-script" rows="4" spellcheck="false" placeholder="npm install&#10;npm run db:migrate">${escapeHtml(settings.setup_script)}</textarea>
                    <span class="field-help">Runs in each new worktree${repoScript ? ', then <code>.vixen/setup.sh</code>' : ', as does a <code>.vixen/setup.sh</code>'}. It can use <code>$PORT</code>, <code>$VIXEN_DATABASE</code> and <code>$VIXEN_PROJECT_PATH</code>.</span>
                </label>
                <label class="field">
                    <span class="field-label">Teardown script</span>
                    <textarea class="input mono" id="ps-teardown" rows="2" spellcheck="false" placeholder="docker compose down">${escapeHtml(settings.teardown_script)}</textarea>
                    <span class="field-help">Runs before a worktree is removed${repoTeardown ? ', then <code>.vixen/teardown.sh</code>' : ', as does a <code>.vixen/teardown.sh</code>'}.</span>
                </label>
                </section>
                <section class="form-stack" id="ps-section-app" hidden>
                <label class="field">
                    <span class="field-label">Dev command</span>
                    <input class="input mono" id="ps-dev" spellcheck="false" value="${escapeHtml(settings.dev_command)}" placeholder="Guessed from the project, such as npm run dev">
                    <span class="field-help">How Preview runs the app on the agent's own <code>$PORT</code>.</span>
                </label>
                <div class="field-inline">
                    <span class="field-text"><span class="field-label">Start the app by itself</span><span class="field-help">When a task's worktree is ready, and when you open it.</span></span>
                    ${selectMenuHtml({
                        id: 'ps-auto-start',
                        name: 'Start the app by itself',
                        value: Agents.autoStartChoice(settings.auto_start_dev_server),
                        options: Agents.AUTO_START_CHOICES,
                    })}
                </div>
                <label class="field-inline">
                    <span class="field-text"><span class="field-label">Own database for each agent</span><span class="field-help">Created on local MySQL or PostgreSQL, dropped when the task ends.</span></span>
                    <input type="checkbox" role="switch" id="ps-db" ${settings.own_database ? 'checked' : ''}>
                </label>
                <div class="field-inline" id="ps-snapshot-row" ${settings.own_database ? '' : 'hidden'}>
                    <span class="field-text"><span class="field-label">New tasks start with this snapshot</span><span class="field-help">${StartSnapshot.helpText(startSnapshots)}</span></span>
                    ${selectMenuHtml({
                        id: 'ps-snapshot',
                        name: 'New tasks start with this snapshot',
                        value: StartSnapshot.menuValue(settings.start_snapshot),
                        options: StartSnapshot.menuOptions(startSnapshots, settings.start_snapshot, relativeTime),
                    })}
                </div>
                </section>
                <section class="form-stack" id="ps-section-languages" hidden>
                <span class="field-help">For all that runs in this project, its tasks included.</span>
                <div class="form-stack" id="ps-languages"></div>
                </section>
                <section class="form-stack" id="ps-section-git" hidden>
                <div class="field">
                    <label class="field-label" for="ps-check">Check</label>
                    <textarea class="input mono" id="ps-check" rows="2" spellcheck="false" placeholder="${escapeHtml(suggestedCheck ?? 'npm test')}">${escapeHtml(settings.check_command ?? '')}</textarea>
                    <span class="field-help">Runs after each turn that changed files; failures go back to the agent. <code>$VIXEN_TEST_PROCESSES</code> is its share of the cores.</span>
                    ${offer ? `<span class="field-help" id="ps-check-offer">Suggested: <code>${escapeHtml(offer)}</code> <button type="button" class="link-button" id="ps-check-use">Use Suggested</button></span>` : ''}
                </div>
                <div class="field-inline">
                    <span class="field-text"><span class="field-label">Tries</span><span class="field-help">How often the check may fail in a row before Vixen hands it to you.</span></span>
                    ${selectMenuHtml({
                        id: 'ps-check-tries',
                        name: 'Check tries',
                        value: String(settings.check_tries ?? 3),
                        options: Agents.CHECK_TRIES.map((tries) => ({ value: String(tries), label: tries === 1 ? 'Once' : `${tries} times` })),
                    })}
                </div>
                <div class="field-inline">
                    <span class="field-text"><span class="field-label">Branch prefix</span><span class="field-help">What new tasks' branches start with, such as <code>shop/</code>.</span></span>
                    <span class="field-control">
                    ${selectMenuHtml({
                        id: 'ps-prefix-from',
                        name: 'Branch prefix',
                        value: settings.defaults.branch_prefix === null ? ProjectDefaults.FOLLOW : 'own',
                        options: ProjectDefaults.prefixOptions,
                    })}
                    <input class="input mono" id="ps-prefix" aria-label="The project’s branch prefix" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" value="${escapeHtml(settings.defaults.branch_prefix ?? '')}" placeholder="No prefix" ${settings.defaults.branch_prefix === null ? 'hidden' : ''}>
                    </span>
                </div>
                <div class="field-inline">
                    <span class="field-text"><span class="field-label">Merge pull requests</span><span class="field-help">How Merge When Ready merges them on GitHub.</span></span>
                    ${selectMenuHtml({
                        id: 'ps-merge',
                        name: 'Merge pull requests',
                        value: settings.merge_method ?? '',
                        options: Settings.projectMergeMethods,
                    })}
                </div>
                </section>
                <section class="form-stack" id="ps-section-actions" hidden>
                <div class="field">
                    <span class="field-help">Your own commands, to run in a task's worktree.</span>
                    <div class="action-list" id="ps-actions"></div>
                </div>
                </section>
                </div>
            </div>`,
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Save', value: 'save', className: 'button-primary' },
        ],
    });
    // The dialog's body is in place as soon as it opens.
    showProjectSection(projectSection);
    need('#ps-nav').onclick = (event) => {
        const section = closest(event, '[data-ps-section]')?.dataset.psSection;
        if (section) showProjectSection(section);
    };
    const actions = editActions(need('#ps-actions'), settings.actions ?? []);
    const languages = editProjectLanguages(need('#ps-languages'), project.id, settings.languages);
    const prefixFrom = need<HTMLInputElement>('#ps-prefix-from');
    const prefix = need<HTMLInputElement>('#ps-prefix');
    prefixFrom.onchange = () => {
        prefix.hidden = prefixFrom.value === ProjectDefaults.FOLLOW;
        if (!prefix.hidden) prefix.focus();
    };
    const ownDatabase = need<HTMLInputElement>('#ps-db');
    ownDatabase.onchange = () => {
        need('#ps-snapshot-row').hidden = !ownDatabase.checked;
    };
    const use = $<HTMLButtonElement>('#ps-check-use');
    if (use && offer)
        use.onclick = () => {
            const field = $<HTMLTextAreaElement>('#ps-check');
            if (field) field.value = offer;
            $('#ps-check-offer')?.remove();
            field?.focus();
        };
    const result = await dialog;
    actions.close();
    languages.close();
    if (!result) return;
    const list = (id: string) =>
        ($<HTMLTextAreaElement>(id)?.value ?? '')
            .split('\n')
            .map((line) => line.trim())
            .filter(Boolean);
    const typed: ProjectSettings = {
        copy_files: list('#ps-files'),
        copy_folders: list('#ps-folders'),
        setup_script: $<HTMLTextAreaElement>('#ps-script')?.value ?? '',
        teardown_script: $<HTMLTextAreaElement>('#ps-teardown')?.value ?? '',
        dev_command: $<HTMLInputElement>('#ps-dev')?.value.trim() ?? '',
        auto_start_dev_server: Agents.autoStartSetting($<HTMLInputElement>('#ps-auto-start')?.value ?? ''),
        own_database: $<HTMLInputElement>('#ps-db')?.checked ?? false,
        start_snapshot: StartSnapshot.pickOf(need<HTMLInputElement>('#ps-snapshot').value),
        clone_build_output: $<HTMLInputElement>('#ps-build')?.checked ?? true,
        rules: { allow: list('#ps-allow'), deny: list('#ps-deny') },
        check_command: $<HTMLTextAreaElement>('#ps-check')?.value.trim() ?? '',
        check_tries: Number($<HTMLInputElement>('#ps-check-tries')?.value ?? 3),
        merge_method: $<HTMLInputElement>('#ps-merge')?.value ?? '',
        actions: actions.typed(),
        languages: languages.picks(),
        defaults: {
            model: ProjectDefaults.modelPickOf(need<HTMLInputElement>('#ps-model').value),
            effort: ProjectDefaults.pickOf(need<HTMLInputElement>('#ps-effort').value),
            permission_mode: ProjectDefaults.pickOf(need<HTMLInputElement>('#ps-permission').value),
            agent_budget: ProjectDefaults.pickOf(need<HTMLInputElement>('#ps-budget').value),
            instructions: need<HTMLTextAreaElement>('#ps-instructions').value.trim(),
            branch_prefix: prefixFrom.value === ProjectDefaults.FOLLOW ? null : prefix.value.trim(),
        },
    };
    try {
        takeSavedProject(await call<Project>('save_project_settings', { projectId, settings: typed }));
    } catch {
        // The toast says why; what was typed isn't lost.
        await editProjectSettings(projectId, typed);
        return;
    }
    // Keys the user agreed to take from Vixen's own shortcuts.
    await giveUpKeys(actions.takenKeys());
    toast('Saved. Rules, merging and actions apply now, the rest as agents start.');
}

/** A project's settings were saved: use them, and show its actions as they are now. */
function takeSavedProject(project: Project): void {
    agentState.projects = Agents.upsertById(agentState.projects, project);
    renderSidePanel();
    // Its agents may start on another model or mode now.
    renderPickers();
}

/**
 * The project's own .env, in its main checkout, edited as text. Rust saves it only if the file
 * still holds what the editor opened; when a save fails, the editor opens again with what was
 * typed, on the file as it is now, and says if it changed meanwhile.
 */
async function editProjectEnv(projectId: string | undefined, retry?: { draft: string; opened: string | null }): Promise<void> {
    const project = agentState.projects.find((candidate) => candidate.id === projectId);
    if (!project || Agents.isScratch(project)) return;
    const env = await call<ProjectEnv>('project_env', { projectId });
    const note = envEditorNote(env.text, retry !== undefined && retry.opened !== env.text);
    const dialog = showDialog({
        title: `${project.name} .env`,
        wide: true,
        body: `
            <div class="form-stack">
                ${note ? `<p class="env-editor-note ${note.warning ? 'warning' : ''}">${escapeHtml(note.text)}</p>` : ''}
                <div class="env-editor">
                    <div class="env-editor-path mono">${agentIcons.file}<span title="${escapeHtml(env.path)}">${escapeHtml(env.path)}</span></div>
                    <div class="env-editor-body"><pre aria-hidden="true"></pre>
                    <textarea id="env-text" aria-label="${escapeHtml(env.path)}" wrap="off" spellcheck="false" autocomplete="off" autocapitalize="off" autocorrect="off" placeholder="APP_ENV=local">${escapeHtml(retry?.draft ?? env.text ?? '')}</textarea></div>
                </div>
                <span class="field-help">New tasks get a copy; running tasks keep theirs.</span>
            </div>`,
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Save', value: 'save', className: 'button-primary' },
        ],
    });
    const area = $<HTMLTextAreaElement>('#env-text');
    const colours = $('.env-editor-body pre');
    if (area && colours) {
        // The coloured text lies under the text box, whose own letters are see-through. It also
        // gives the box its height, and needs a last line to be as tall when the text ends in one.
        const colour = () => {
            colours.innerHTML = `${envPieces(area.value)
                .map(({ kind, text }) => `<span class="env-${kind}">${escapeHtml(text)}</span>`)
                .join('')} `;
        };
        area.addEventListener('input', colour);
        area.addEventListener('scroll', () => {
            colours.style.transform = `translate(${-area.scrollLeft}px, ${-area.scrollTop}px)`;
        });
        colour();
        area.focus();
    }
    const result = await dialog;
    if (!result) return;
    const text = $<HTMLTextAreaElement>('#env-text')?.value ?? '';
    if (text === (env.text ?? '')) return;
    try {
        await call('save_project_env', { projectId, text, expected: env.text });
    } catch {
        // The toast says why; what was typed isn't lost.
        await editProjectEnv(projectId, { draft: text, opened: env.text });
        return;
    }
    toast('Saved. New tasks get this .env.');
}

function renderSidePanel(): void {
    const panel = $('#side-panel');
    const agent = selectedAgent();
    if (panel && agent) panel.innerHTML = sidePanelHtml(agent);
    renderFinishBar();
}

/** Everything the bar that finishes a task goes by. */
export function finishSituation(agent: AgentView): Finish.Situation {
    return {
        task: agent,
        branch: branchOf(agent.id),
        unreadable: isUnreadable(agent.id),
        busy: agentState.removing.has(agent.id) ? 'Discarding…' : (finishingLabels.get(agent.id) ?? ''),
        scratch: Agents.isScratch(projectOf(agent)),
        into: mergeWordingOf(agent),
        orphan: !!agent.parent_id && !parentOf(agent),
        now: new Date(),
    };
}

/** Where merging a task here puts its work. Into its base branch only when no pull request can be made for it. */
function mergeWordingOf(agent: AgentView): Agents.MergeWording | null {
    const branch = branchOf(agent.id);
    const here = !!branch && !branch.pull_requests && !agent.pull_request && !Agents.isScratch(projectOf(agent));
    return Agents.mergeWording(agent, agentState.agents, here, branch?.to_push !== null);
}

// ---- Model picker ---------------------------------------------------------------------

/** The model an agent runs on, for its side panel. */
function agentModelLabel(agent: AgentView): string {
    if (!agent.choice) return Agents.defaultModelLabel(ProjectDefaults.defaultLabel(modelOf(agent), agentState.modelGroups));
    const value = Settings.choiceValue(agent.choice);
    return Settings.choiceLabel(value, agentState.modelGroups) ?? `${agent.choice.model || 'Default'} (provider unavailable)`;
}

/** Which model each agent ran on, for the picker to name what an alias like opus meant. */
function modelRuns(): { value: string; model: string | null; at: string }[] {
    return agentState.agents.map((run) => ({ value: modelOf(run), model: run.model, at: run.updated_at }));
}

/** The model for the next agent, or for the open agent from its next message: its provider's mark, its name and the effort. */
function modelPickerHtml(agent: AgentView | null): string {
    const value = modelOf(agent);
    const runs = modelRuns();
    const full = agent ? agentModelLabel(agent) : ProjectDefaults.defaultLabel(value, agentState.modelGroups);
    const effort = (agent ? agent.effort : agentState.effortChoice) ?? defaultsOf(agent).effort;
    const label = Settings.choiceName(value, agentState.modelGroups, runs) ?? full;
    const open = agentState.openMenu === 'model';
    const title = effort ? `${full}, ${effortLabel(effort).toLowerCase()} effort` : full;
    return `
        <div class="dropdown model-picker ${open ? 'open' : ''}">
            <button type="button" class="dropdown-button" data-agent-model-menu="1" aria-haspopup="dialog" aria-expanded="${open}" title="${escapeHtml(title)}">
                ${providerIcon(Settings.choiceKind(value, agentState.modelGroups) ?? 'claude_code')}<span class="dropdown-button-label">${escapeHtml(label)}</span>${effort ? effortNameHtml(effort, 'dropdown-button-detail') : ''}${pickerChevron}
            </button>
            ${open ? modelMenuHtml(agent, value, label, effort) : ''}
        </div>`;
}

/**
 * The model menu: providers down the left, the chosen one's models (or every match for what's
 * typed) in the middle with ⌘1–⌘9, effort on the right, and what the agent may do at the foot.
 */
function modelMenuHtml(agent: AgentView | null, value: string, label: string, effort: string): string {
    // An agent's conversation can only go on in the runtime it started in.
    const groups = agent ? Settings.choicesForRuntime(agentState.modelGroups, agent.runtime) : agentState.modelGroups;
    const query = agentState.modelQuery;
    const provider = agentState.modelProvider ?? Agents.modelMenuProvider(groups, value);
    const models = Agents.modelMenuModels(groups, provider, query);
    const rail =
        groups.length > 1
            ? `<div class="model-rail" role="tablist" aria-label="Providers">${groups
                  .map(
                      (group) =>
                          `<button type="button" class="model-rail-item ${group.provider === provider && !query ? 'active' : ''}" role="tab" aria-selected="${group.provider === provider && !query}" data-model-rail="${escapeHtml(group.provider)}" title="${escapeHtml(group.label)}">${providerIcon(group.kind)}</button>`,
                  )
                  .join('')}</div>`
            : '';
    const list = modelListHtml(models, value, query);
    const permission = permissionOf(agent);
    const modes = Settings.permissionModes
        .map(
            (mode) =>
                `<button type="button" class="effort-choice ${mode.value === permission ? 'selected' : ''}" data-agent-permission="${escapeHtml(mode.value)}" aria-pressed="${mode.value === permission}" title="${escapeHtml(mode.help)}">${escapeHtml(mode.label)}</button>`,
        )
        .join('');
    return `
        <div class="dropdown-menu dropdown-menu-right model-menu ${rail ? 'with-rail' : ''}" role="dialog" aria-label="Model, effort and permissions">
            <div class="model-menu-body">
                ${rail}
                <div class="model-list-col">
                    <input class="model-search" id="model-search" type="text" placeholder="Search models…" value="${escapeHtml(query)}" autocomplete="off" spellcheck="false">
                    <div class="dropdown-scroll model-menu-list" role="listbox">${list}</div>
                </div>
                <div class="model-effort-col" role="group" aria-label="Effort">
                    <div class="model-col-head"><span>Effort</span><span class="model-col-model">${escapeHtml(label)}</span></div>
                    ${effortListHtml(effort)}
                </div>
            </div>
            <div class="model-menu-foot" role="group" aria-label="Permissions"><span class="model-foot-label">${agentIcons.shield}Permissions</span><div class="effort-row">${modes}</div></div>
        </div>`;
}

/**
 * The models the menu lists, each with ⌘ and its place for the first nine. An alias goes by its
 * own name, marked Latest: named by the version it last ran on, it would look like that version.
 */
function modelListHtml(models: Agents.MenuModel[], value: string, query: string): string {
    if (!models.length) {
        return `<div class="model-none">${query.trim() ? `No model matches “${escapeHtml(query)}”.` : 'Add a provider in Settings for more models.'}</div>`;
    }
    const check = '<svg class="option-check" viewBox="0 0 24 24"><path d="m5 12 5 5L20 7"/></svg>';
    return models
        .map(({ group, option }, index) => {
            const name = Settings.shortModelName(option.label);
            const latest = Settings.followsNewest(group, option) ? '<span class="model-latest">Latest</span>' : '';
            const picked = option.value === value;
            return `
                <button type="button" role="option" aria-selected="${picked}" class="dropdown-option ${picked ? 'selected' : ''}" data-agent-model="${escapeHtml(option.value)}" title="${escapeHtml(option.model || name)}">
                    ${providerIcon(group.kind)}<span class="dropdown-option-label">${escapeHtml(name)}</span>${latest}${picked ? check : ''}${index < 9 ? `<kbd class="model-key">⌘${index + 1}</kbd>` : ''}
                </button>`;
        })
        .join('');
}

/**
 * Show another provider's models, or the matches for what's typed, in the open model menu:
 * only its list and the provider marks change, so the menu doesn't flash or move.
 */
function refreshModelMenu(): void {
    const menu = $('#model-slot .model-menu');
    if (!menu) return renderPickers();
    const agent = selectedAgent();
    const value = modelOf(agent);
    const groups = agent ? Settings.choicesForRuntime(agentState.modelGroups, agent.runtime) : agentState.modelGroups;
    const query = agentState.modelQuery;
    const provider = agentState.modelProvider ?? Agents.modelMenuProvider(groups, value);
    for (const item of menu.querySelectorAll<HTMLElement>('[data-model-rail]')) {
        const active = item.dataset.modelRail === provider && !query;
        item.classList.toggle('active', active);
        item.setAttribute('aria-selected', String(active));
    }
    const list = menu.querySelector('.model-menu-list');
    if (list) {
        list.innerHTML = modelListHtml(Agents.modelMenuModels(groups, provider, query), value, query);
        list.scrollTop = 0;
    }
}

/** The model ⌘1–⌘9 picks while the model menu is open. */
function modelAtKey(index: number): string | null {
    const agent = selectedAgent();
    const value = modelOf(agent);
    const groups = agent ? Settings.choicesForRuntime(agentState.modelGroups, agent.runtime) : agentState.modelGroups;
    const provider = agentState.modelProvider ?? Agents.modelMenuProvider(groups, value);
    return Agents.modelMenuModels(groups, provider, agentState.modelQuery)[index]?.option.value ?? null;
}

async function pickModel(value: string): Promise<void> {
    agentState.openMenu = null;
    const agent = selectedAgent();
    if (!agent) {
        agentState.modelChoice = value === defaultsOf(null).model ? null : value;
        renderPickers();
        $<HTMLTextAreaElement>('#new-agent-input')?.focus();
        return;
    }
    const current = modelOf(agent);
    if (value === current) {
        renderPickers();
        return;
    }
    const previous = agent.choice;
    const picked = Settings.parseChoice(value);
    agent.choice = picked;
    renderPickers();
    renderSidePanel();
    try {
        await call('set_agent_model', { id: agent.id, choice: picked });
        $<HTMLTextAreaElement>('#agent-input')?.focus();
    } catch {
        // Unless another model was picked meanwhile: that one stands.
        if (agent.choice !== picked) return;
        agent.choice = previous;
        renderPickers();
        renderSidePanel();
    }
}

function permissionLabel(value: string): string {
    return Settings.permissionModes.find((mode) => mode.value === value)?.label ?? value;
}

/** What the next agent, or the open agent from its next message, may do without asking. */
/** The agent's permission mode: the one it runs in, or the one the next agent will. */
function permissionOf(agent: AgentView | null): string {
    return (agent ? agent.permission_mode : agentState.permissionChoice) ?? defaultsOf(agent).permission;
}

/** The permission mode, on the bar only while it isn't the default. It's chosen in the model menu. */
/** "What should we build in shop?", naming the project the new task is for. */
function newTaskHeadingHtml(project: Project | null): string {
    return project && !Agents.isScratch(project)
        ? `What should we build in <span class="new-task-project">${escapeHtml(Agents.projectTitle(project.name))}</span>?`
        : 'What should we work on?';
}

/**
 * What the agent may do without asking. Under a new task's box it always shows, as the
 * project does; on an open agent's bar only once it isn't the default.
 */
function permissionChipHtml(agent: AgentView | null): string {
    const value = permissionOf(agent);
    if (!agent) {
        const planKeys = currentShortcuts()['plan-mode'];
        return accessPickerHtml(value, 'under-button access-button', planKeys ? ` Press ${planKeys} for Plan.` : '');
    }
    if (value === defaultsOf(agent).permission) return '';
    return accessPickerHtml(value, 'composer-chip mode-chip');
}

/** The permission mode's button and, once pressed, the modes with what each lets the agent do. */
function accessPickerHtml(value: string, className: string, more = ''): string {
    const open = agentState.openMenu === 'access';
    const modes = Settings.permissionModes
        .map(
            (mode) =>
                `<button type="button" role="menuitemradio" aria-checked="${mode.value === value}" class="access-option ${mode.value === value ? 'selected' : ''}" data-agent-permission="${escapeHtml(mode.value)}"><span>${escapeHtml(mode.label)}<small>${escapeHtml(mode.help)}</small></span>${mode.value === value ? agentIcons.check : ''}</button>`,
        )
        .join('');
    return `
        <div class="dropdown model-picker access-picker ${open ? 'open' : ''}">
            <button type="button" class="${className}" data-access-menu="1" aria-haspopup="menu" aria-expanded="${open}" title="${escapeHtml(Settings.permissionHelp(value) + more)}">${agentIcons.shield}<span>${escapeHtml(permissionLabel(value))}</span>${pickerChevron}</button>
            ${open ? `<div class="dropdown-menu dropdown-menu-right access-menu" role="menu" aria-label="Permissions">${modes}</div>` : ''}
        </div>`;
}

async function pickPermission(value: string): Promise<void> {
    agentState.openMenu = null;
    const agent = selectedAgent();
    if (!agent) {
        agentState.permissionChoice = value === defaultsOf(null).permission ? null : value;
        renderPickers();
        $<HTMLTextAreaElement>('#new-agent-input')?.focus();
        return;
    }
    const previous = agent.permission_mode;
    agent.permission_mode = value;
    renderPickers();
    try {
        await call('set_agent_permission_mode', { id: agent.id, permissionMode: value });
        $<HTMLTextAreaElement>('#agent-input')?.focus();
    } catch {
        // Unless another mode was picked meanwhile: that one stands.
        if (agent.permission_mode !== value) return;
        agent.permission_mode = previous;
        renderPickers();
    }
}

/**
 * Effort as a list that lines up with the models beside it: a short bar that fills further,
 * in purple, from Low to Max, then the level's name.
 */
function effortListHtml(effort: string): string {
    const last = Settings.efforts.length - 1;
    const check = '<svg class="option-check" viewBox="0 0 24 24"><path d="m5 12 5 5L20 7"/></svg>';
    return Settings.efforts
        .map((choice, index) => {
            const picked = choice.value === effort;
            return `<button type="button" class="effort-choice effort-line level-${index} ${picked ? 'selected' : ''}" data-agent-effort="${escapeHtml(choice.value)}" aria-pressed="${picked}" title="${escapeHtml(choice.help)}"><span class="effort-bar" style="--level: ${index / last}; --order: ${index}"><i></i></span>${effortNameHtml(choice.value)}${check}</button>`;
        })
        .join('');
}

/** Show `effort` in the open model menu and on its button without drawing the menu again. */
function showEffort(effort: string): void {
    const list = $('#model-slot .model-effort-col');
    if (!list) return renderPickers();
    list.querySelectorAll<HTMLElement>('[data-agent-effort]').forEach((row) => {
        const picked = row.dataset.agentEffort === effort;
        row.classList.toggle('selected', picked);
        row.setAttribute('aria-pressed', String(picked));
    });
    const button = $('#model-slot .dropdown-button');
    button?.querySelector('.dropdown-button-detail')?.remove();
    if (button && effort) button.querySelector('svg:last-child')?.insertAdjacentHTML('beforebegin', effortNameHtml(effort, 'dropdown-button-detail'));
}

/** An effort's name, dressed for how hard it thinks: a gradient at Extra high, a shimmer at Max. */
function effortNameHtml(value: string, className = ''): string {
    return `<span class="effort-name level-${Settings.effortLevel(value)} ${className}">${escapeHtml(effortLabel(value))}</span>`;
}

function effortLabel(value: string): string {
    return Settings.efforts.find((effort) => effort.value === value)?.label ?? 'Default';
}

/** Pick an effort. The menu stays open, so a model can be picked to go with it. */
async function pickEffort(value: string): Promise<void> {
    const agent = selectedAgent();
    if (!agent) {
        agentState.effortChoice = value === defaultsOf(null).effort ? null : value;
        showEffort(value);
        return;
    }
    const previous = agent.effort;
    agent.effort = value;
    showEffort(value);
    try {
        await call('set_agent_effort', { id: agent.id, effort: value });
    } catch {
        // Unless another effort was picked meanwhile: that one stands.
        if (agent.effort !== value) return;
        agent.effort = previous;
        showEffort(previous ?? defaultsOf(agent).effort);
    }
}

/** Where the next agent's worktree starts: main unless another of the project's branches is picked. */

/** Fetch the project's branches; the list changes as you work, so it's fetched each time. */
/**
 * The branch the next agent starts from, and the branches it could: local ones with the
 * default first, then the most recent; and the remotes', such as origin/main. The default is
 * what's pushed, origin/main, when the remote has it: then local main leads the local ones.
 */
function baseBranches(project: Project | null): { value: string; current: string | null | undefined; local: string[]; remote: string[] } {
    const known = project ? agentState.branches[project.id] : undefined;
    const fallback = known?.default ?? project?.base_branch ?? '';
    const remote = known?.remote ?? [];
    const branches = known?.branches ?? [];
    const pushed = remote.includes(fallback);
    const first = pushed ? fallback.slice(fallback.indexOf('/') + 1) : fallback;
    const local = [...(pushed && !branches.includes(first) ? [] : [first]), ...branches.filter((branch) => branch !== first)].filter(Boolean);
    return { value: agentState.baseChoice ?? fallback, current: known?.current, local, remote };
}

const pickerChevron = '<svg viewBox="0 0 24 24"><path d="m7 10 5 5 5-5"/></svg>';

/** The new agent's project and the branch it starts from, in one menu that finds either as you type. */
function projectPickerHtml(project: Project | null): string {
    const open = agentState.openMenu === 'project';
    const scratch = Agents.isScratch(project);
    const { value } = baseBranches(project);
    // A long project name is cut short, so the branch the agent starts from stays in view.
    const label = project
        ? `<span class="project-label-name">${escapeHtml(project.name)}</span>${value && !scratch ? `<span class="project-label-branch"> · ${escapeHtml(value)}</span>` : ''}`
        : 'Choose a project';
    const title = scratch
        ? 'A chat about no project in particular. Choose a project to work on its code.'
        : project
          ? `${[project.name, value].filter(Boolean).join(' · ')}: the project, and the branch the agent starts from`
          : 'The project, and the branch the agent starts from';
    return `
        <div class="dropdown model-picker project-picker ${open ? 'open' : ''}">
            <button type="button" class="dropdown-button" data-agent-project-menu="1" aria-haspopup="listbox" aria-expanded="${open}" title="${escapeHtml(title)}">
                ${project ? projectBadgeHtml(project) : ''}<span class="dropdown-button-label">${label}</span>${pickerChevron}
            </button>
            ${
                open
                    ? `<div class="dropdown-menu dropdown-menu-left project-menu" role="listbox">
                           <input class="project-search" id="project-search" type="text" placeholder="Find a project or branch" value="${escapeHtml(agentState.projectQuery)}" autocomplete="off" spellcheck="false">
                           <div class="project-menu-list" id="project-menu-list">${projectMenuListHtml(project)}</div>
                           <div class="project-menu-foot">
                           <button type="button" class="dropdown-option add-project-option" data-action="add-project">${agentIcons.folderPlus}<span class="dropdown-option-label">Add project…</span></button>
                           <button type="button" class="dropdown-option add-project-option" data-action="new-project">${agentIcons.plus}<span class="dropdown-option-label">New project…</span></button>
                           </div>
                       </div>`
                    : ''
            }
        </div>`;
}

/** The projects and branches that match what's typed in the project menu. */
function projectMenuListHtml(project: Project | null): string {
    const query = agentState.projectQuery;
    const projects = Agents.projectMenu(agentState.projects, agentState.agents, query)
        .map((candidate) => {
            const selected = candidate.id === project?.id;
            const scratch = Agents.isScratch(candidate);
            const removable = !scratch && !agentState.agents.some((agent) => agent.project_id === candidate.id);
            const title = scratch ? 'Ask anything, without a project' : candidate.path;
            return `
                <div class="dropdown-option project-option ${selected ? 'selected' : ''}" role="option" aria-selected="${selected}" data-choose-project="${escapeHtml(candidate.id)}" title="${escapeHtml(title)}">
                    ${projectBadgeHtml(candidate)}<span class="dropdown-option-label">${escapeHtml(candidate.name)}</span>
                    ${!removable ? '' : `<button type="button" class="chip-remove" data-remove-project="${escapeHtml(candidate.id)}" title="Remove ${escapeHtml(candidate.name)} from Vixen">${agentIcons.cross}</button>`}
                    ${selected ? agentIcons.check : ''}
                </div>`;
        })
        .join('');
    const { value, current, local, remote } = baseBranches(project);
    const branchRows = (branches: string[]) =>
        branches
            .filter((branch) => Agents.matchesWords(branch, query))
            .map(
                (branch) => `
                <button type="button" role="option" aria-selected="${branch === value}" class="dropdown-option ${branch === value ? 'selected' : ''}" data-agent-base="${escapeHtml(branch)}" title="${escapeHtml(branch)}">
                    <span class="dropdown-option-label">${escapeHtml(branch === current ? `${branch} (checked out)` : branch)}</span>${branch === value ? agentIcons.check : ''}
                </button>`,
            )
            .join('');
    const localRows = branchRows(local);
    // One group per remote, origin first, each branch with its remote's name: origin/main.
    const remotes = [...new Set(remote.map((branch) => branch.split('/')[0]))].sort((a, b) => Number(b === 'origin') - Number(a === 'origin') || a.localeCompare(b));
    const remoteGroups = remotes.map((name) => {
        const rows = branchRows(remote.filter((branch) => branch.startsWith(`${name}/`)));
        return rows && `<div class="dropdown-group">${escapeHtml(name)}</div>${rows}`;
    });
    // No project has no branches to pick from.
    const branched = project && !Agents.isScratch(project);
    const sections = [
        projects && `<div class="dropdown-group">Projects</div>${projects}`,
        localRows && branched && `<div class="dropdown-group">Local branches</div>${localRows}`,
        ...(branched ? remoteGroups : []),
    ];
    return sections.filter(Boolean).join('') || `<p class="dropdown-empty">No project or branch matches “${escapeHtml(query)}”.</p>`;
}

/** The pull request the new task's message links to, when it's one of the project's. */
function linkedPullRequest(project: Project | null): Agents.PullRequestLink | null {
    const text = $<HTMLTextAreaElement>('#new-agent-input')?.value ?? agentState.drafts[`new:${project?.id}`] ?? '';
    return project ? Agents.pullRequestIn(text, agentState.branches[project.id]?.repositories ?? []) : null;
}

/** Redraw the composer's chips once the message links to another pull request than it did. */
function showLinkedPullRequest(): void {
    const slot = $('#chips-slot');
    const project = newTaskProject();
    const link = linkedPullRequest(project)?.url ?? '';
    if (!slot || (slot.dataset.link ?? '') === link) return;
    slot.dataset.link = link;
    slot.innerHTML = composerChipsHtml(project);
}

/** What the next task works on, as the composer shows it. */
function workOnShown(project: Project | null): ReturnType<typeof Agents.workOn> {
    const stacked = !!Agents.stackChoiceShown(agentState.agents, project?.id ?? '', agentState.stackChoice);
    return Agents.workOn(linkedPullRequest(project), agentState.dismissedPullRequest, agentState.baseChoice, agentState.onBaseChoice, stacked);
}

/** Whether the next task works on a branch that's there already: a linked pull request's, or the one picked. */
function workOnChipHtml(project: Project | null): string {
    if (Agents.stackChoiceShown(agentState.agents, project?.id ?? '', agentState.stackChoice)) return '';
    const link = linkedPullRequest(project);
    const on = workOnShown(project);
    if (link && on.pullRequest) {
        return `<button type="button" class="composer-chip" data-action="dismiss-pull-request" title="Start a new branch instead">${agentIcons.branch}<span class="composer-chip-label">On pull request #${link.number}</span>${agentIcons.cross}</button>`;
    }
    const base = agentState.baseChoice;
    if (!base) return '';
    return on.onBranch
        ? `<button type="button" class="composer-chip" data-action="toggle-on-base" aria-pressed="true" title="Start a new branch instead">${agentIcons.branch}<span class="composer-chip-label">Works on ${escapeHtml(base)}</span>${agentIcons.cross}</button>`
        : `<button type="button" class="composer-chip" data-action="toggle-on-base" aria-pressed="false" title="Work on ${escapeHtml(base)} itself instead">${agentIcons.branch}<span class="composer-chip-label">New branch</span></button>`;
}

/** What's switched on in the + menu, each with a way to switch it off. */
function composerChipsHtml(project: Project | null): string {
    const after = Agents.followable(agentState.agents, project?.id ?? '').find((agent) => agent.id === agentState.afterChoice);
    const below = Agents.stackable(agentState.agents, project?.id ?? '').find((agent) => agent.id === agentState.stackChoice);
    return [
        workOnChipHtml(project),
        below
            ? `<button type="button" class="composer-chip" data-action="unstack" title="Start from the project's branch instead">${agentIcons.branch}<span class="composer-chip-label">On ${escapeHtml(below.title)}</span>${agentIcons.cross}</button>`
            : '',
        agentState.leadChoice
            ? `<span class="hint-anchor"><button type="button" class="composer-chip" data-action="toggle-lead" aria-describedby="lead-hint" aria-label="Lead a team (click to turn off)">${agentIcons.team}<span>Lead</span>${agentIcons.cross}</button><span class="hover-card" id="lead-hint" role="tooltip">${agentIcons.team}<span>${escapeHtml(Agents.LEAD_NOTE)}</span></span></span>`
            : '',
        after
            ? `<button type="button" class="composer-chip" data-action="start-right-away" title="Start right away instead">${agentIcons.clock}<span class="composer-chip-label">After ${escapeHtml(after.title)}</span>${agentIcons.cross}</button>`
            : '',
    ].join('');
}

/** The + menu: templates, leading a team, and waiting for another task. */
function openComposerMore(button: HTMLElement | null): void {
    if (!button) return;
    const followable = Agents.followable(agentState.agents, newTaskProject()?.id ?? '');
    const stackable = Agents.stackable(agentState.agents, newTaskProject()?.id ?? '');
    ContextMenu.openOver(button, [
        { label: 'Templates…', icon: agentIcons.template, help: 'Start from a prompt you saved.', run: () => openTemplates(button) },
        {
            label: 'Schedule…',
            icon: agentIcons.clock,
            help: 'Start this task at a set time.',
            disabled: !newTaskProject(),
            run: () => void scheduleTyped().catch(() => {}),
        },
        ContextMenu.SEPARATOR,
        { label: 'Lead a team', icon: agentIcons.team, help: 'Splits the work over other agents.', checked: agentState.leadChoice, run: () => handleAction('toggle-lead', null) },
        {
            label: 'Start after another task…',
            icon: agentIcons.corner,
            help: 'Waits until that task is merged.',
            hidden: followable.length === 0,
            run: () => openStartAfter(button, followable),
        },
        {
            label: 'Build on another task…',
            icon: agentIcons.layers,
            help: 'Starts from that task’s branch.',
            hidden: stackable.length === 0,
            run: () => openBuildOn(button, stackable),
        },
    ]);
}

/** Pick the task the new one builds on: it starts from that task's branch, with its work so far. */
function openBuildOn(button: HTMLElement, stackable: AgentView[]): void {
    const choose = (id: string | null) => {
        agentState.stackChoice = id;
        renderPickers();
        $<HTMLTextAreaElement>('#new-agent-input')?.focus();
    };
    ContextMenu.openOver(button, [
        { label: 'Start from the project’s branch', checked: !agentState.stackChoice, run: () => choose(null) },
        ContextMenu.SEPARATOR,
        ...stackable.map((agent) => ({ label: `On top of “${agent.title}”`, checked: agent.id === agentState.stackChoice, run: () => choose(agent.id) })),
    ]);
}

/** A new task on top of this one, in the composer. */
function newTaskOnTop(agent: AgentView): void {
    showNewTask(agent.project_id);
    agentState.stackChoice = agent.id;
    renderPickers();
}

/** Make a schedule from what's typed in the composer, for the project picked there. */
async function scheduleTyped(): Promise<void> {
    const project = newTaskProject();
    if (!project) return;
    const input = $<HTMLTextAreaElement>('#new-agent-input');
    cancelDictation();
    const saved = await scheduleFromComposer(project.id, input?.value ?? '', agentState.projects);
    if (saved && input) {
        input.value = '';
        input.dispatchEvent(new Event('input', { bubbles: true }));
    }
}

function openStartAfter(button: HTMLElement, followable: AgentView[]): void {
    const choose = (id: string | null) => {
        agentState.afterChoice = id;
        renderPickers();
        $<HTMLTextAreaElement>('#new-agent-input')?.focus();
    };
    ContextMenu.openOver(button, [
        { label: 'Start now', checked: !agentState.afterChoice, run: () => choose(null) },
        ContextMenu.SEPARATOR,
        ...followable.map((agent) => ({ label: `After “${agent.title}” is merged`, checked: agent.id === agentState.afterChoice, run: () => choose(agent.id) })),
    ]);
}

/** Let the user pick files from disk, as if dropped on the composer. */
function pickFiles(form: HTMLElement): void {
    const input = document.createElement('input');
    input.type = 'file';
    input.multiple = true;
    input.addEventListener('change', () => void attachFiles(form, Attachments.picked([...(input.files ?? [])])).catch(() => {}));
    input.click();
}

async function loadBranches(projectId: string | undefined): Promise<void> {
    if (!projectId) return;
    let known: Branches;
    try {
        known = await call<Branches>('project_branches', { projectId });
    } catch {
        return;
    }
    agentState.branches[projectId] = known;
    if (agentState.baseChoice && ![...known.branches, ...(known.remote ?? [])].includes(agentState.baseChoice)) agentState.baseChoice = null;
    if (agentState.baseChoice === known.default) agentState.baseChoice = null;
    if (!agentState.baseChoice) agentState.onBaseChoice = false;
    if (!selectedAgent() && newTaskProject()?.id === projectId) renderPickers();
}

/** Redraw the composer's menus: project and branch, what the + menu switched on, and the model with its permissions and effort. */
function renderPickers(): void {
    const agent = selectedAgent();
    const slots: [string, (agent: AgentView | null) => string][] = [
        ['#project-slot', () => projectPickerHtml(newTaskProject())],
        ['#chips-slot', () => composerChipsHtml(newTaskProject())],
        ['#context-slot', contextMeterHtml],
        ['#permission-slot', permissionChipHtml],
        ['#model-slot', modelPickerHtml],
    ];
    const searching = document.activeElement?.id === 'project-search';
    const searchingModels = document.activeElement?.id === 'model-search';
    for (const [selector, html] of slots) {
        const slot = $(selector);
        if (!slot) continue;
        slot.innerHTML = html(agent);
        slot.querySelector('.dropdown-option.selected')?.scrollIntoView({ block: 'nearest' });
    }
    const heading = $('#new-task-heading');
    if (heading && !agent) heading.innerHTML = newTaskHeadingHtml(newTaskProject());
    if (searching || agentState.openMenu === 'project') $<HTMLInputElement>('#project-search')?.focus();
    const modelSearch = $<HTMLInputElement>('#model-search');
    if (searchingModels && modelSearch) {
        modelSearch.focus();
        modelSearch.setSelectionRange(modelSearch.value.length, modelSearch.value.length);
    }
    for (const menu of document.querySelectorAll<HTMLElement>('.model-picker.open > .dropdown-menu')) fitMenu(menu);
}

/** Size an open composer menu to the room the window has, and open it the way there's more of it. */
function fitMenu(menu: HTMLElement): void {
    const button = menu.parentElement?.querySelector('button');
    if (!button) return;
    // The stylesheet's limit still holds when the window has room for more.
    const limit = Number.parseFloat(getComputedStyle(menu).maxHeight) || Number.POSITIVE_INFINITY;
    menu.style.maxHeight = 'none';
    const natural = Math.min(menu.scrollHeight + 2, limit);
    const { up, maxHeight } = Agents.menuPlacement(button.getBoundingClientRect(), window.innerHeight, natural);
    menu.classList.toggle('opens-down', !up);
    menu.style.maxHeight = `${maxHeight}px`;
}

function toggleMenu(menu: Menu): void {
    agentState.openMenu = agentState.openMenu === menu ? null : menu;
    agentState.modelProvider = null;
    agentState.modelQuery = '';
    renderPickers();
    if (agentState.openMenu === 'model') $<HTMLInputElement>('#model-search')?.focus();
}

function takeModelChoices({ providers, kinds, preferences, clis }: ProvidersChanged): void {
    agentState.defaults = {
        model: Settings.choiceValue({ provider: preferences.provider, model: preferences.model }),
        effort: preferences.effort ?? '',
        permission: preferences.permission_mode ?? 'auto',
        budget: preferences.agent_budget ?? '',
    };
    agentState.modelGroups = Settings.modelChoices(providers, kinds, clis);
    agentState.terminalBelow = preferences.terminal_position === 'bottom';
    // Moved in place: the terminal keeps its shell and fits its new size.
    $('#terminal-panel')?.closest('.agent-split')?.classList.toggle('terminal-below', agentState.terminalBelow);
    const defaults = defaultsOf(null);
    if (agentState.effortChoice === defaults.effort) agentState.effortChoice = null;
    if (agentState.permissionChoice === defaults.permission) agentState.permissionChoice = null;
    const offered = (value: string) => Settings.choiceLabel(value, agentState.modelGroups) !== null;
    if (agentState.modelChoice && (!offered(agentState.modelChoice) || agentState.modelChoice === defaults.model)) agentState.modelChoice = null;
    renderPickers();
    renderSidePanel();
}

function renderNewTask(main: HTMLElement): void {
    const project = newTaskProject();
    main.innerHTML = `
        <header class="topbar" data-tauri-drag-region></header>
        <div class="new-task">
            <h2 id="new-task-heading">${newTaskHeadingHtml(project)}</h2>
            <form class="composer composer-large" id="new-agent-composer" data-project="${escapeHtml(project?.id ?? '')}">
                ${commandMenuHtml()}
                ${attachmentsHtml(`new:${project?.id}`)}
                <textarea id="new-agent-input" rows="3" placeholder="Describe the task, or paste a link to an issue or pull request…" spellcheck="false">${escapeHtml(agentState.drafts[`new:${project?.id}`] ?? '')}</textarea>
                <div class="composer-bar">
                    <div class="composer-options">
                        <button type="button" class="plus-button" data-action="composer-more" aria-haspopup="menu" title="Templates, teams and more">${agentIcons.plus}</button>
                        ${attachButtonHtml()}
                        <span id="chips-slot" class="composer-chips">${composerChipsHtml(project)}</span>
                    </div>
                    <div class="composer-actions">
                        <span id="model-slot">${modelPickerHtml(null)}</span>
                        <span id="dictation-slot">${dictationButtonHtml()}</span>
                        <button class="send-button" type="submit" ${sendHint('title', 'Start ({key})')}>${agentIcons.send}</button>
                    </div>
                </div>
            </form>
            <div class="composer-under">
                <span id="project-slot">${projectPickerHtml(project)}</span>
                <span id="permission-slot">${permissionChipHtml(null)}</span>
            </div>
        </div>`;
    autosize($<HTMLTextAreaElement>('#new-agent-input'));
    if (!Agents.isScratch(project)) void loadBranches(project?.id);
}

// ---- Transcript ---------------------------------------------------------------------

function toolRowHtml(entry: ToolEntry, index: number, agent: AgentView): string {
    const key = `${agent.id}:${index}`;
    const open = agentState.expanded.has(key);
    const icon = agentIcons.tools[entry.name] ?? agentIcons.tools.default;
    const state =
        entry.output == null
            ? isBusy(agent)
                ? '<span class="spinner"></span>'
                : ''
            : entry.is_error
              ? `<span class="tool-state error">${agentIcons.cross}</span>`
              : `<span class="tool-state ok">${agentIcons.check}</span>`;
    return `
        <div class="tool ${open ? 'open' : ''} ${entry.is_error ? 'error' : ''}">
            <button class="tool-row" data-toggle="${key}">
                <span class="tool-icon">${icon}</span>
                <span class="tool-name">${escapeHtml(Agents.toolLabel(entry.name))}</span>
                <span class="tool-summary mono">${escapeHtml(entry.summary === entry.name ? '' : entry.summary)}</span>
                ${state}
            </button>
            ${open ? toolDetailHtml(entry) : ''}
        </div>`;
}

/** What an opened tool call was called with, and what came back. A change that worked says so with its check mark. */
function toolDetailHtml(entry: ToolEntry): string {
    const input = Agents.toolInput(entry.input, entry.summary);
    const plain = !entry.is_error && input.changes.length > 0;
    const output = entry.output == null || plain ? '' : `<pre class="tool-output ${entry.is_error ? 'error' : ''}">${escapeHtml(entry.output || '(no output)')}</pre>`;
    const html = toolInputHtml(input) + output;
    return html && `<div class="tool-detail">${html}</div>`;
}

/** A tool's input: what it's for, its command, the lines it changes and everything else by name. */
function toolInputHtml({ note, command, changes, fields }: Agents.ToolInput): string {
    const signs = { added: '+', removed: '−', context: ' ' };
    const parts = [
        note && `<p class="tool-note">${escapeHtml(note)}</p>`,
        command && `<pre class="tool-command">${escapeHtml(command)}</pre>`,
        fields.length && `<dl class="tool-fields">${fields.map(({ name, value }) => `<div><dt>${escapeHtml(name)}</dt><dd>${escapeHtml(value)}</dd></div>`).join('')}</dl>`,
        changes.length &&
            `<div class="tool-changes">${changes.map(({ kind, text }) => `<div class="${kind}"><span aria-hidden="true">${signs[kind]}</span><code>${escapeHtml(text)}</code></div>`).join('')}</div>`,
    ].filter(Boolean);
    return parts.length ? `<div class="tool-input">${parts.join('')}</div>` : '';
}

/** Whether a thought is still going on: the agent's last entry, while it works. */
function isLiveThought(entries: Entry[], index: number, agent: AgentView): boolean {
    const entry = entries[index];
    return entry?.kind === 'thinking' && entry.live && index === entries.length - 1 && agent.status === 'working';
}

/** A thought that ended: "Thought for 12s", which opens to its text when there is one. */
function thoughtHtml(entry: ThinkingEntry, index: number, agent: AgentView, block: boolean): string {
    const key = `${agent.id}:t${index}`;
    const text = entry.text.trim();
    const open = !!text && agentState.expanded.has(key);
    const label = `<span>${escapeHtml(Agents.thoughtLabel(entry))}</span>`;
    const marker = text ? `<span class="tool-group-chevron">${agentIcons.chevron}</span>` : '<span class="thought-dot"></span>';
    const row = text ? `<button class="thought-row" data-toggle="${key}" aria-expanded="${open}">${marker}${label}</button>` : `<div class="thought-row">${marker}${label}</div>`;
    return `
        <div class="${block ? 'block ' : ''}thought ${open ? 'open' : ''}" data-entry="${index}">
            ${row}
            ${open ? `<div class="thought-text markdown">${Agents.renderMarkdown(text)}</div>` : ''}
        </div>`;
}

/**
 * A row of an open tool group: a tool call, or a thought between calls. A thought still going
 * on isn't drawn: the status line says "Thinking…" until it ends.
 */
function groupRowHtml(entries: Entry[], index: number, agent: AgentView): string {
    const entry = entries[index];
    if (entry?.kind === 'tool') return toolRowHtml(entry, index, agent);
    if (entry?.kind === 'thinking' && !isLiveThought(entries, index, agent)) return thoughtHtml(entry, index, agent, false);
    return '';
}

/** A screenshot in the conversation; one kept to compare says which side of which page it is. */
function shotHtml(path: string, label: ReturnType<typeof Comparisons.shotLabel>): string {
    const image = `<img class="tool-image" data-attachment="${escapeHtml(path)}" alt="${escapeHtml(label?.text ?? 'Screenshot the agent took')}">`;
    return label ? `<figure class="tool-shot"><figcaption class="compare-tag ${label.side}">${escapeHtml(label.text)}</figcaption>${image}</figure>` : image;
}

/**
 * A run of tool calls as one quiet row that opens to them. It stays still while the agent
 * works: what it does right now is the status line's, so a quick call doesn't flash a row in
 * and out of the conversation, and no second spinner turns. Settings may hide calls: a group
 * with nothing left to show is empty.
 */
function toolGroupHtml(entries: Entry[], indices: number[], agent: AgentView): string {
    const key = `${agent.id}:g${indices[0]}`;
    const open = agentState.expanded.has(key);
    const show = agentState.revealed.has(key) ? 'all' : look().toolCalls;
    const shown = Agents.shownCalls(entries, indices, show);
    const tools = shown.flatMap((index) => {
        const entry = entries[index];
        return entry?.kind === 'tool' ? [entry] : [];
    });
    const errors = tools.filter((entry) => entry.is_error).length;
    const count = tools.length;
    // Screenshots show without opening the group: they're what the agent saw.
    const images = Agents.toolImages(entries, indices, show);
    const shots = images.length ? `<div class="tool-images">${images.map((path) => shotHtml(path, Comparisons.shotLabel(entries, path))).join('')}</div>` : '';
    if (!count) return shots && `<div class="block tool-group">${shots}</div>`;
    // With only failed calls left, saying how many failed says it all.
    const label =
        show === 'hide_successful'
            ? `<span class="tool-group-errors">${count === 1 ? 'A tool' : `${count} tools`} failed</span>`
            : `<span>Used ${count === 1 ? 'a tool' : `${count} tools`}</span>`;
    return `
        <div class="block tool-group ${open ? 'open' : ''}">
            <button class="tool-group-row" data-toggle="${key}">
                <span class="tool-group-chevron">${agentIcons.chevron}</span>
                ${label}
                <span class="tool-group-names">${escapeHtml(Agents.toolNames(entries, shown))}</span>
                ${errors && show === 'all' ? `<span class="tool-group-errors">${errors} failed</span>` : ''}
            </button>
            ${open ? `<div class="tool-list">${shown.map((index) => groupRowHtml(entries, index, agent)).join('')}</div>` : ''}
            ${shots}
        </div>`;
}

function entryHtml(entry: Entry | undefined, index: number, agent: AgentView): string {
    switch (entry?.kind) {
        case 'user': {
            const images = entry.images ?? [];
            const files = entry.files ?? [];
            if (entry.text.startsWith('[GitHub] ')) {
                // News from the agent's pull request, passed on by Vixen.
                return `<div class="block message-report" data-entry="${index}"><div class="report-head">${agentIcons.pullRequest} From GitHub</div><div class="markdown">${Agents.renderMarkdown(entry.text.slice(9))}</div></div>`;
            }
            if (entry.text.startsWith(Agents.CHECK_PREFIX)) {
                // The project's check failed, and Vixen passed it on.
                return `<div class="block message-report" data-entry="${index}"><div class="report-head">${agentIcons.alert} From the check</div><div class="markdown">${Agents.renderMarkdown(entry.text.slice(Agents.CHECK_PREFIX.length))}</div></div>`;
            }
            if (entry.text.startsWith(Agents.TASK_PREFIX) && !entry.typed_by_user) {
                // A follow-up from the agent that started this task.
                return `<div class="block message-report" data-entry="${index}"><div class="report-head">${agentIcons.team} From another agent</div><div class="markdown">${Agents.renderMarkdown(entry.text.slice(Agents.TASK_PREFIX.length))}</div></div>`;
            }
            if (entry.text.startsWith('[Vixen] ')) {
                // A report from one of its agents, sent by Vixen.
                return `<div class="block message-report" data-entry="${index}"><div class="report-head">${agentIcons.team} From your team</div><div class="markdown">${Agents.renderMarkdown(entry.text.slice(8))}</div></div>`;
            }
            return `
                <div class="block message-user" data-entry="${index}">
                    <div class="message-user-body">
                        ${images.length ? `<div class="message-images">${images.map((path) => `<img class="message-image" data-attachment="${escapeHtml(path)}" alt="Attached image">`).join('')}</div>` : ''}
                        ${files.length ? `<div class="message-files">${files.map((file) => fileChipHtml(file, fileSize(file.size))).join('')}</div>` : ''}
                        <div class="bubble">${escapeHtml(entry.text)}</div>
                    </div>
                    ${copyButtonHtml(index, 'Copy Message')}
                    ${Agents.canForkFrom(agent, index) ? `<button class="message-restore" data-fork-from="${index}" aria-label="Fork From Here" title="Fork From Here: a new task from just before this message">${agentIcons.fork}</button>` : ''}
                    ${Agents.canRestore(agent, index) ? `<button class="message-restore" data-restore="${index}" aria-label="Restore Files" title="Restore Files: back to before this message">${agentIcons.undo}</button>` : ''}
                </div>`;
        }
        case 'assistant':
            // A reply being written can be empty for a moment (a retried request).
            if (!entry.text.trim()) return '';
            return `
                <div class="block message-assistant" data-entry="${index}">
                    <div class="markdown">${markdownOf(entry)}</div>
                    <div class="message-actions">${replyActionsHtml(agentState.transcripts[agent.id] ?? [], index, agent)}</div>
                </div>`;
        case 'thinking': {
            // A thought still going on is the status line's "Thinking…"; it shows once it ends.
            const entries = agentState.transcripts[agent.id] ?? [];
            return isLiveThought(entries, index, agent) ? '' : thoughtHtml(entry, index, agent, true);
        }
        case 'permission': {
            if (Agents.isPlan(entry)) return planCardHtml(entry, agent);
            if (Agents.isQuestion(entry)) return questionCardHtml(entry, agent);
            const decided = entry.decision != null;
            return `
                <div class="block permission ${decided ? 'decided' : ''}">
                    <div class="permission-head">
                        <span class="permission-icon">${agentIcons.shield}</span>
                        <span>Allow <strong>${escapeHtml(entry.tool_name)}</strong>?</span>
                        ${decided ? `<span class="permission-decision ${entry.decision ? 'allowed' : 'denied'}">${entry.decision ? 'Allowed' : 'Denied'}</span>` : ''}
                    </div>
                    ${toolInputHtml(Agents.toolInput(entry.input))}
                    ${
                        decided || agent.archived
                            ? ''
                            : `<div class="permission-actions">
                                   <button class="button" data-permission="${escapeHtml(entry.request_id)}" data-allow="false">Deny</button>
                                   <button class="button button-primary" data-permission="${escapeHtml(entry.request_id)}" data-allow="true">Allow</button>
                               </div>`
                    }
                </div>`;
        }
        case 'turn_ended': {
            const tokens = Agents.tokenTotal(entry.tokens);
            return `<div class="block turn ${entry.is_error ? 'error' : ''}"${tokens ? ` title="${escapeHtml(Agents.tokenBreakdown(entry.tokens))}"` : ''}>${entry.is_error ? 'Stopped' : 'Worked'} for ${escapeHtml(Agents.formatDuration(entry.duration_ms))}${entry.cost_usd > 0 ? ` · ${escapeHtml(Agents.formatCost(entry.cost_usd))}` : ''}${tokens ? ` · ${escapeHtml(Agents.formatTokens(tokens))} tokens` : ''}</div>`;
        }
        case 'notice':
            return `<div class="block notice ${entry.is_error ? 'error' : ''}">${escapeHtml(entry.text)}</div>`;
        default:
            return '';
    }
}

/** The buttons under a reply: Copy, and on one that ended a turn also thumbs up, thumbs down and Redo. */
function replyActionsHtml(entries: Entry[], index: number, agent: AgentView): string {
    if (Agents.isLiveReply(entries, index, agent.status)) return '';
    const copy = copyButtonHtml(index, 'Copy Reply');
    if (agent.archived || !Agents.endsTurn(entries, index, agent.status)) return copy;
    const rating = Agents.ratingOf(agent, index);
    const thumb = (good: boolean, label: string, icon: string) =>
        `<button type="button" class="message-restore message-rate ${rating === good ? 'rated' : ''}" data-rate-entry="${index}" data-good="${good}" aria-pressed="${rating === good}" aria-label="${label}" title="${label}">${icon}</button>`;
    const redo = Agents.redoOf(agent, entries, index)
        ? `<button type="button" class="message-restore" data-redo-entry="${index}" aria-label="Redo Reply" title="Redo Reply">${agentIcons.refresh}</button>`
        : '';
    return thumb(true, 'Good Reply', agentIcons.thumbsUp) + thumb(false, 'Bad Reply', agentIcons.thumbsDown) + redo + copy;
}

/** Give a reply a thumbs up or down, or take it back when it has that one already. */
async function rateReply(agent: AgentView, entry: number, good: boolean): Promise<void> {
    await call('rate_reply', { id: agent.id, entry, good: Agents.ratingOf(agent, entry) === good ? null : good });
}

/** Have the agent answer again, after asking when that undoes changes to its files. */
async function redoReply(agent: AgentView, reply: number): Promise<void> {
    const redo = Agents.redoOf(agent, agentState.transcripts[agent.id] ?? [], reply);
    if (!redo) return;
    if (redo.restores) {
        const result = await showDialog({
            title: 'Redo this reply?',
            body: `<p class="dialog-text">The files and the branch go back to how they were before your message, your own changes since and commits too. Then the agent gets your message again.</p>`,
            actions: [
                { label: 'Cancel', value: null },
                { label: 'Redo reply', value: 'redo', className: 'button-danger' },
            ],
        });
        if (!result) return;
    }
    await call('redo_reply', { id: agent.id, reply });
}

/** The Copy button of a message, shown when the pointer is on the message. */
function copyButtonHtml(index: number, label: string): string {
    return `<button type="button" class="message-restore message-copy" data-copy-entry="${index}" aria-label="${escapeHtml(label)}" title="${escapeHtml(label)}">${agentIcons.copy}</button>`;
}

/** Copy a message and show on its button, for a moment, that it was copied. */
function copyMessage(button: HTMLElement): void {
    const text = Agents.copyableText(shownEntry(Number(button.dataset.copyEntry)) ?? undefined);
    if (text === null) return;
    void copyText(text, { quiet: true }).then(() => {
        const label = button.getAttribute('aria-label') ?? 'Copy';
        button.classList.add('copied');
        button.innerHTML = agentIcons.check;
        button.title = 'Copied';
        setTimeout(() => {
            button.classList.remove('copied');
            button.innerHTML = agentIcons.copy;
            button.title = label;
        }, COPIED_FOR_MS);
    });
}

/** Where a plan's unsent choices are kept: per agent and plan, so a re-render keeps them. */
function planDraftKey(agentId: string, requestId: string): string {
    return `${agentId}:${requestId}`;
}

function planDraft(agentId: string, requestId: string): PlanDraft {
    const key = planDraftKey(agentId, requestId);
    agentState.planDrafts[key] ??= { mode: null, feedback: '', edit: null };
    return agentState.planDrafts[key];
}

/**
 * A plan the agent handed over: the plan itself, read as Markdown, and while it waits the
 * user's two answers. Approve carries it out in the mode picked, never Plan; Keep Planning
 * sends what should change back to the agent. The plan can be edited before it's approved.
 */
function planCardHtml(entry: Agents.PermissionEntry, agent: AgentView): string {
    const outcome = Agents.planOutcome(entry, Settings.permissionModes);
    const text = Agents.planText(entry.input);
    const request = escapeHtml(entry.request_id);
    const head = `
        <div class="permission-head">
            <span class="permission-icon">${agentIcons.template}</span>
            <span><strong>Plan</strong></span>
            ${outcome ? `<span class="plan-outcome ${outcome.tone}">${escapeHtml(outcome.label)}</span>` : ''}
        </div>`;
    // An archived task's plan can only be read: the agent that asked has stopped.
    if (outcome || agent.archived) {
        return `
            <div class="block permission plan-card decided">
                ${head}
                <div class="plan-text markdown">${Agents.renderMarkdown(text || 'The agent handed over an empty plan.')}</div>
                ${outcome?.feedback ? `<blockquote class="plan-feedback-sent">${escapeHtml(outcome.feedback)}</blockquote>` : ''}
            </div>`;
    }
    const draft = planDraft(agent.id, entry.request_id);
    const choice = Agents.modesAfterPlan(Settings.permissionModes, defaultsOf(agent).permission);
    const picked = draft.mode && choice.modes.some((mode) => mode.value === draft.mode) ? draft.mode : choice.picked;
    const modes = choice.modes
        .map(
            (mode) =>
                `<button type="button" class="${mode.value === picked ? 'active' : ''}" data-plan-mode="${escapeHtml(mode.value)}" data-plan-request="${request}" aria-pressed="${mode.value === picked}">${escapeHtml(mode.label)}</button>`,
        )
        .join('');
    const body =
        draft.edit === null
            ? `<div class="plan-text markdown">${Agents.renderMarkdown(text || 'The agent handed over an empty plan.')}</div>`
            : `<textarea class="input plan-edit" data-plan-edit="${request}" rows="6" aria-label="The plan">${escapeHtml(draft.edit)}</textarea>`;
    return `
        <div class="block permission plan-card">
            ${head}
            ${body}
            <div class="plan-answer">
                <textarea class="input plan-feedback" data-plan-feedback="${request}" rows="1" ${sendHint('placeholder', 'What should change? {key} sends it back.')} aria-label="What should change in the plan">${escapeHtml(draft.feedback)}</textarea>
                <div class="plan-actions">
                    <span class="plan-mode-label">Then work in</span>
                    <div class="segmented plan-modes" role="group" aria-label="Mode to carry out the plan in">${modes}</div>
                </div>
                <div class="plan-actions">
                    <button type="button" class="button" data-plan-toggle-edit="${request}">${draft.edit === null ? 'Edit Plan' : 'Undo Edits'}</button>
                    <span class="plan-spacer"></span>
                    <button type="button" class="button" data-plan-revise="${request}">Keep Planning</button>
                    <button type="button" class="button button-primary" data-plan-approve="${request}">Approve</button>
                </div>
            </div>
        </div>`;
}

/** The answer being given to an agent's question. */
function questionDraft(agentId: string, requestId: string): Agents.QuestionDraft {
    const key = planDraftKey(agentId, requestId);
    agentState.questionDrafts[key] ??= { picked: [], text: '' };
    return agentState.questionDrafts[key];
}

/**
 * A question the agent asked: the options to pick from, and a box for the user's own words or a
 * note with their pick. Once it's answered, the card shows what they picked and wrote.
 */
function questionCardHtml(entry: Agents.PermissionEntry, agent: AgentView): string {
    const outcome = Agents.questionOutcome(entry);
    const question = Agents.questionOf(entry.input);
    const request = escapeHtml(entry.request_id);
    // An archived task's question can only be read: the agent that asked has stopped.
    const closed = outcome !== null || !!agent.archived;
    const draft = closed ? { picked: entry.answer?.picked ?? [], text: entry.answer?.text ?? '' } : questionDraft(agent.id, entry.request_id);
    const options = question.options
        .map((option) => {
            const picked = draft.picked.includes(option.label);
            return `
                <button type="button" class="question-option ${picked ? 'picked' : ''}" data-question-option="${escapeHtml(option.label)}" data-question-request="${request}" aria-pressed="${picked}" ${closed ? 'disabled' : ''}>
                    <span class="question-mark ${question.multiple ? 'several' : ''}">${picked ? agentIcons.check : ''}</span>
                    <span class="question-option-text">
                        <strong>${escapeHtml(option.label)}</strong>
                        ${option.description ? `<span>${escapeHtml(option.description)}</span>` : ''}
                    </span>
                </button>`;
        })
        .join('');
    const answer = closed
        ? draft.text && `<blockquote class="question-written">${escapeHtml(draft.text)}</blockquote>`
        : `<div class="plan-answer">
               <textarea class="input plan-feedback" data-question-text="${request}" rows="1" placeholder="${question.options.length ? 'Something else, or a note' : 'Your answer'}" aria-label="Your answer">${escapeHtml(draft.text)}</textarea>
               <div class="plan-actions">
                   <span class="question-hint">${question.multiple ? 'Pick one or more.' : ''}</span>
                   <span class="plan-spacer"></span>
                   <button type="button" class="button button-primary" data-question-send="${request}" ${Agents.hasAnswer(draft) ? '' : 'disabled'}>Send Answer</button>
               </div>
           </div>`;
    return `
        <div class="block permission plan-card question-card ${closed ? 'decided' : ''}">
            <div class="permission-head">
                <span class="permission-icon">${agentIcons.question}</span>
                <span><strong>Question</strong></span>
                ${outcome ? `<span class="plan-outcome ${outcome.tone}">${outcome.label}</span>` : ''}
            </div>
            <div class="question-text markdown">${Agents.renderMarkdown(question.question)}</div>
            ${options ? `<div class="question-options" role="group" aria-label="Options">${options}</div>` : ''}
            ${answer}
        </div>`;
}

/** Send the answer given on a question's card; without one yet, gives false. */
async function sendAnswer(agent: AgentView, requestId: string): Promise<boolean> {
    const draft = questionDraft(agent.id, requestId);
    if (!Agents.hasAnswer(draft)) return false;
    await call('answer_question', { id: agent.id, requestId, picked: draft.picked, text: draft.text });
    delete agentState.questionDrafts[planDraftKey(agent.id, requestId)];
    return true;
}

/** Questions answered, as an agent's id and the request's: their buttons may show until the agent's next update. */
const answered = new Set<string>();

/**
 * Answer a permission question or plan once: a double click, Deny right after Allow, or a click
 * before the buttons go sends nothing more. One that couldn't be sent can be answered again.
 */
async function answerOnce(question: string, send: () => Promise<unknown>): Promise<void> {
    if (answered.has(question)) return;
    await once(`answer:${question}`, async () => {
        // False: nothing was sent yet, as a plan sent back without a word on what should change.
        if ((await send()) !== false) answered.add(question);
    }).catch(() => {});
}

/** Approve a plan in the mode picked on its card, as the user may have edited it. */
async function approvePlan(agent: AgentView, requestId: string): Promise<void> {
    const draft = planDraft(agent.id, requestId);
    const mode = draft.mode ?? Agents.modesAfterPlan(Settings.permissionModes, defaultsOf(agent).permission).picked;
    await call('approve_plan', { id: agent.id, requestId, mode, plan: draft.edit });
    delete agentState.planDrafts[planDraftKey(agent.id, requestId)];
}

/** Send a plan back with what should change; an empty note asks for one first, and gives false. */
async function revisePlan(agent: AgentView, requestId: string): Promise<boolean> {
    const draft = planDraft(agent.id, requestId);
    if (!draft.feedback.trim()) {
        $<HTMLTextAreaElement>(`[data-plan-feedback="${CSS.escape(requestId)}"]`)?.focus();
        return false;
    }
    await call('revise_plan', { id: agent.id, requestId, feedback: draft.feedback });
    delete agentState.planDrafts[planDraftKey(agent.id, requestId)];
    return true;
}

/** How to find a plan's or question's text box again after a re-render, or null for any other box. */
function planBoxSelector(box: HTMLTextAreaElement): string | null {
    const { planEdit, planFeedback, questionText } = box.dataset;
    if (questionText !== undefined) return `[data-question-text="${CSS.escape(questionText)}"]`;
    if (planEdit !== undefined) return `[data-plan-edit="${CSS.escape(planEdit)}"]`;
    if (planFeedback !== undefined) return `[data-plan-feedback="${CSS.escape(planFeedback)}"]`;
    return null;
}

function markdownOf(entry: Extract<Entry, { kind: 'assistant' }>): string {
    let html = markdownCache.get(entry);
    if (html === undefined) {
        html = Agents.renderMarkdown(entry.text);
        markdownCache.set(entry, html);
    }
    return html;
}

/** One element made from HTML a block function wrote. */
function elementFrom(html: string): Element {
    const template = document.createElement('template');
    template.innerHTML = html;
    return template.content.firstElementChild ?? document.createElement('div');
}

/**
 * Draw the conversation, staying pinned to the bottom when the reader was there. Only the
 * blocks whose HTML changed are replaced, so an update while the agent works doesn't redraw
 * the whole conversation.
 */
function renderTranscript(jumpToBottom = false): void {
    const body = $('#agent-body');
    const archived = selectedArchived();
    const agent = selectedAgent() ?? (archived ? Archive.asAgentView(archived) : null);
    if (!body || !agent || agentState.view !== 'chat') return;

    const entries = agentState.transcripts[agent.id] ?? [];
    if (jumpToBottom) following.on = true;
    const stick = following.on;
    const previousScroll = body.scrollTop;
    const blocks = Agents.groupEntries(entries).map((block) => {
        const html = block.kind === 'tools' ? toolGroupHtml(entries, block.indices, agent) : entryHtml(entries[block.index], block.index, agent);
        // Every block is one element, an empty one hidden, so blocks and elements line up.
        return html.trim() || '<div hidden></div>';
    });
    // A plan's text box being typed in keeps its focus and caret through the re-render.
    const typing = document.activeElement instanceof HTMLTextAreaElement && body.contains(document.activeElement) ? document.activeElement : null;
    const planBox = typing ? planBoxSelector(typing) : null;
    const caret = typing ? [typing.selectionStart, typing.selectionEnd] : [0, 0];

    const list = body.firstElementChild;
    if (!list || list !== shownTranscript.list || !list.classList.contains('transcript')) {
        body.innerHTML = `<div class="transcript">${blocks.join('')}</div>`;
        shownTranscript.list = body.firstElementChild;
        watchSize(body);
    } else {
        blocks.forEach((html, position) => {
            const shown = list.children[position];
            if (!shown) list.append(elementFrom(html));
            else if (shownTranscript.blocks[position] !== html) shown.replaceWith(elementFrom(html));
        });
        while (list.children.length > blocks.length) list.lastElementChild?.remove();
    }
    shownTranscript.blocks = blocks;
    body.scrollTop = stick ? body.scrollHeight : previousScroll;
    following.top = body.scrollTop;
    showToLatest(body);
    loadImages(body);
    // An archived task's worktree is gone, and its files with it.
    if (!archived) linkFiles(body, agent.id);
    if (planBox) {
        const again = body.querySelector<HTMLTextAreaElement>(planBox);
        autosize(again);
        again?.focus();
        again?.setSelectionRange(caret[0], caret[1]);
    }
    refreshFind(agent.id);
}

/**
 * Whether the conversation scrolls to new text, and where it was last: the reader scrolling up
 * stops it, so they can read back while the agent writes.
 */
const following = { on: true, top: 0 };

function noteScroll(body: HTMLElement): void {
    if (agentState.view !== 'chat') return;
    following.on = Agents.followsAfterScroll(following.on, following.top, body.scrollTop, fromBottom(body));
    following.top = body.scrollTop;
    showToLatest(body);
}

/** How far the conversation is scrolled up from its newest words, in pixels. */
function fromBottom(body: HTMLElement): number {
    return body.scrollHeight - body.scrollTop - body.clientHeight;
}

/** Go to the conversation's newest words, and follow what comes after them. */
function scrollToLatest(body: HTMLElement): void {
    following.on = true;
    body.scrollTop = body.scrollHeight;
    following.top = body.scrollTop;
    showToLatest(body);
}

/** The arrow back to the newest words, over the end of the conversation. */
function toLatestHtml(): string {
    return `<button type="button" class="icon-button to-latest" id="to-latest" data-to-latest title="Scroll to the latest message" aria-label="Scroll to the latest message" hidden>${agentIcons.down}</button>`;
}

/** Show the arrow only once the reader is far up. */
function showToLatest(body: HTMLElement): void {
    const button = $('#to-latest');
    if (button) button.hidden = !Agents.isFarUp(fromBottom(body), body.clientHeight);
}

/**
 * Keeps the conversation at its newest words when it, or the room it has, changes size after it was
 * drawn: a picture that loads, the finish bar that appears, or its view that shows again.
 */
const conversationSize = new ResizeObserver(() => {
    const body = $('#agent-body');
    if (!body || agentState.view !== 'chat') return;
    if (following.on) scrollToLatest(body);
    else showToLatest(body);
});

/** Watch the size of the conversation just drawn in `body`, instead of the one before it. */
function watchSize(body: HTMLElement): void {
    conversationSize.disconnect();
    conversationSize.observe(body);
    if (body.firstElementChild) conversationSize.observe(body.firstElementChild);
}

/** Timers that look again once a step that just began has lasted long enough to show, by agent. */
const activityChecks = new Map<string, ReturnType<typeof setTimeout>>();

/**
 * What an agent is doing, as its status line and card say it: a new step only once it has
 * lasted a moment, so quick tool calls don't flash by.
 */
function shownActivity(agent: AgentView, entries: Entry[]): Agents.Activity | null {
    const doing = Agents.activity(entries, agent.status, agent.summarizing);
    if (!doing) {
        delete agentState.shown[agent.id];
        return null;
    }
    const shown = Agents.steadyActivity(agentState.shown[agent.id], doing, Date.now());
    agentState.shown[agent.id] = shown;
    if (shown.next && !activityChecks.has(agent.id)) {
        const wait = Math.max(0, shown.next.since + Agents.STEADY_MS - Date.now()) + 20;
        activityChecks.set(
            agent.id,
            setTimeout(() => {
                activityChecks.delete(agent.id);
                noteActivity(agent.id, null);
                if (selectedAgent()?.id === agent.id) renderStatusLine();
            }, wait),
        );
    }
    return shown.activity;
}

/** "Running `npm test`…": the part of a tool call it quotes in code style. */
function activityHtml(doing: Agents.Activity): string {
    if (!doing.detail) return escapeHtml(Agents.activityText(doing));
    const ellipsis = doing.detail.endsWith('…') ? '' : '…';
    return `${escapeHtml(doing.verb)} <code>${escapeHtml(doing.detail)}</code>${ellipsis}`;
}

/** The correction Vixen offers to keep as an instruction of the project, above the message box. */
function renderInstructionOffer(): void {
    const slot = $('#instruction-offer');
    const agent = selectedAgent();
    if (!slot || !agent) return;
    const offer = agent.instruction_offer;
    const shown = offer ? JSON.stringify(offer) : '';
    // Drawn again only for another offer, so the field keeps its caret.
    if ((slot.dataset.shown ?? '') === shown) return;
    slot.dataset.shown = shown;
    slot.innerHTML = offer
        ? `<form class="instruction-offer" id="instruction-form" data-entry="${offer.entry}">
            <label class="instruction-offer-title" for="instruction-text">Save as a project instruction?</label>
            <div class="instruction-offer-row">
                <input class="input" id="instruction-text" value="${escapeHtml(Corrections.offerText(offer, agentState.offerEdits[agent.id]))}" title="Later tasks in this project follow it." autocomplete="off" spellcheck="false">
                <button class="button button-primary" type="submit">Save</button>
                <button class="button" type="button" data-action="dismiss-instruction">Dismiss</button>
            </div>
        </form>`
        : '';
}

/** Keep the instruction Vixen offered, as the user left it. */
function saveOffered(agent: AgentView, offer: InstructionOffer): Promise<void> {
    return once(`instruction:${agent.id}`, async () => {
        const text = Corrections.offerText(offer, agentState.offerEdits[agent.id]);
        takeKept(await call<KeptInstruction>('keep_instruction', { id: agent.id, text, offered: offer.entry }));
        delete agentState.offerEdits[agent.id];
    });
}

function dismissOffered(agent: AgentView, offer: InstructionOffer): Promise<void> {
    return once(`instruction:${agent.id}`, async () => {
        await call('dismiss_instruction', { id: agent.id, entry: offer.entry });
        delete agentState.offerEdits[agent.id];
    });
}

/** Save an instruction the user starts from their message at `entry`; `typed` is theirs from a try that failed. */
async function keepFromMessage(agent: AgentView, entry: number, typed?: string): Promise<void> {
    const value = typed ?? (await call<string>('suggest_instruction', { id: agent.id, entry }));
    const result = await showDialog({
        title: 'Save as a project instruction',
        body: `<p class="dialog-text">Later tasks in ${escapeHtml(projectOf(agent)?.name ?? 'this project')} follow it.</p>`,
        input: { value, placeholder: 'One sentence, like “Use pnpm, never npm.”' },
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Save', value: 'save', className: 'button-primary' },
        ],
    });
    const text = result?.value?.trim();
    if (!text) return;
    let kept: KeptInstruction;
    try {
        kept = await call<KeptInstruction>('keep_instruction', { id: agent.id, text, offered: null });
    } catch {
        // The toast says why; what was typed isn't lost.
        return keepFromMessage(agent, entry, text);
    }
    takeKept(kept);
}

function takeKept(kept: KeptInstruction): void {
    takeSavedProject(kept.project);
    toast(Corrections.keptNotice(kept));
}

function renderStatusLine(): void {
    const line = $('#status-line');
    const agent = selectedAgent();
    if (line && agent) {
        const html = statusLineHtml(agent);
        if (html !== shownStatusLine || !line.firstElementChild) {
            if (!changeStatusWords(line, html)) line.innerHTML = html;
            shownStatusLine = html;
        }
        showStepTime();
    }
    keepStepTimer();
}

/**
 * Change only the words of a working agent's status line, so its spinner keeps turning
 * rather than starting over. False when the line isn't one to change that way.
 */
function changeStatusWords(line: HTMLElement, html: string): boolean {
    const wanted = elementFrom(html);
    const [activity, count] = [line.querySelector('.status-activity'), line.querySelector('.status-count')];
    const [newActivity, newCount] = [wanted.querySelector('.status-activity'), wanted.querySelector('.status-count')];
    if (!activity || !newActivity || !count || !newCount) return false;
    activity.innerHTML = newActivity.innerHTML;
    count.textContent = newCount.textContent;
    return true;
}

/** The time the current step has taken, next to what the agent is doing. */
function showStepTime(): void {
    const agent = selectedAgent();
    const elapsed = $('#status-elapsed');
    const step = agent ? agentState.shown[agent.id] : undefined;
    if (elapsed) elapsed.textContent = step ? Agents.formatDuration(Date.now() - step.since) : '';
}

/** Tick once a second only while a working agent's conversation is on screen. */
function keepStepTimer(): void {
    const agent = selectedAgent();
    const wanted = agent?.status === 'working' && agentState.view === 'chat' && document.visibilityState === 'visible' && !!$('#status-elapsed');
    if (wanted && !stepTimer) stepTimer = setInterval(showStepTime, 1000);
    if (!wanted && stepTimer) {
        clearInterval(stepTimer);
        stepTimer = null;
    }
}

/**
 * Keep the task list's line about what an agent is doing up to date, changing only that
 * card when it's drawn.
 */
function noteActivity(agentId: string, latest: Entry | null, redraw = true): void {
    const agent = agentState.agents.find((candidate) => candidate.id === agentId);
    if (!agent) return;
    // Without its conversation loaded, the latest entry tells enough for one line.
    const doing = shownActivity(agent, agentState.transcripts[agentId] ?? (latest ? [latest] : []));
    const text = doing ? Agents.activityText(doing) : '';
    if (agentState.activities[agentId] === text || !redraw) {
        agentState.activities[agentId] = text;
        return;
    }
    agentState.activities[agentId] = text;
    const card = document.querySelector(`.task-card[data-agent="${CSS.escape(agentId)}"]`);
    const line = card?.querySelector('.task-activity');
    if (line && text) {
        line.textContent = text;
        line.setAttribute('title', text);
    } else if (card && agent.status === 'working') {
        renderTaskList();
    }
}

// ---- Diff ------------------------------------------------------------------------------

/** The space left and right of the changes, in pixels: the padding of `.diff`. */
const DIFF_MARGINS = 48;

const fileStatusLetters: Record<FileStatus, string> = { added: 'A', deleted: 'D', modified: 'M', renamed: 'R' };

/** Where the user is in the box for a diff comment: whether they're typing in it, what is selected, and how far down the window it is. */
type CommentBoxPlace = { typing: boolean; start: number; end: number; top: number };

/** The comment box as it is on screen, to put the user back in it once it's drawn again; null while there is none. */
function commentBoxPlace(): CommentBoxPlace | null {
    const box = $<HTMLTextAreaElement>('#comment-input');
    if (!box) return null;
    return { typing: document.activeElement === box, start: box.selectionStart, end: box.selectionEnd, top: box.getBoundingClientRect().top };
}

/**
 * Draw the changes. The comment being written keeps its text, and its caret if the user was
 * typing in it; `focusComment` puts them in its box, as when they just opened it. Otherwise the
 * focus stays where it is: this also runs while the agent works.
 */
function renderDiff({ focusComment = false, place = commentBoxPlace() }: { focusComment?: boolean; place?: CommentBoxPlace | null } = {}): void {
    const body = $('#agent-body');
    const agent = selectedAgent();
    if (!body || !agent || agentState.view !== 'changes') return;
    const files = agentState.diffFor === agent.id ? agentState.diff : null;
    const error = agentState.diffFor === agent.id ? agentState.diffError : null;
    const empty = (title: string, text: string, action = ''): string => `
        <div class="empty">
            <div class="empty-icon">${agentIcons.diff}</div>
            <div class="empty-title">${escapeHtml(title)}</div>
            <div>${escapeHtml(text)}</div>
            ${action}
        </div>`;

    switch (Agents.changesView(agent, files, error)) {
        case 'looking':
            body.innerHTML = empty('No changes yet', 'No changes yet. The agent gets a worktree once it changes something.');
            return;
        case 'preparing':
            body.innerHTML = '<div class="task-empty"><span class="spinner"></span> Setting up the agent’s worktree…</div>';
            return;
        case 'error':
            body.innerHTML = empty('Couldn’t load the changes', error ?? '', '<button class="button button-ghost empty-action" data-action="refresh-diff">Try again</button>');
            return;
        case 'loading':
            body.innerHTML = '<div class="task-empty"><span class="spinner"></span> Loading changes…</div>';
            return;
        case 'empty':
        case 'files':
            break;
    }
    if (!files) return;

    const comments = agentState.diffComments[agent.id] ?? [];
    const { shown, hidden } = shownFiles(files, agent.id);
    // A comment whose line is hidden goes to the top too, so none is sent unseen.
    const stray = strayCommentsHtml(
        shown.map(({ file }) => file),
        comments,
        agent,
    );
    if (!files.length && !stray) {
        body.innerHTML = empty('No changes yet', 'No changes yet.');
        return;
    }
    const totals = Agents.diffTotals(files);
    const marks = marksOf(agent.id);
    // Keep the place, the files the user folded or opened, and the checkbox with the keyboard across the redraw.
    const scroll = body.scrollTop;
    const before = new Map(
        [...body.querySelectorAll<HTMLDetailsElement>('details.diff-file')].map((file) => [
            file.querySelector('summary')?.dataset.path,
            { open: file.open, viewed: file.dataset.viewed === 'true' },
        ]),
    );
    const focused = document.activeElement instanceof HTMLInputElement ? document.activeElement.dataset.viewedPath : undefined;
    drawnSideBySide = sideBySideIn(body);
    diffWidth.disconnect();
    diffWidth.observe(body);
    body.innerHTML = `
        <div class="diff ${drawnSideBySide ? 'diff-wide' : ''}">
            <div class="diff-summary">
                ${totals.files} ${totals.files === 1 ? 'file' : 'files'} changed
                <span class="additions">+${totals.additions}</span>
                <span class="deletions">−${totals.deletions}</span>
                <span class="diff-viewed">${files.length ? escapeHtml(Viewed.viewedLabel(marks, files)) : ''}</span>
                ${comments.length ? `<button class="button button-primary diff-send" data-action="send-comments">Send ${comments.length === 1 ? 'comment' : `${comments.length} comments`}</button>` : ''}
                <button class="icon-button" data-action="refresh-diff" title="Refresh" aria-label="Refresh">${agentIcons.refresh}</button>
            </div>
            ${hiddenHtml(hidden, agent.id)}
            ${stray}
            ${shown
                .map((file) => {
                    const mark = Viewed.markOf(marks, file.file);
                    const lines = file.file.hunks.reduce((sum, hunk) => sum + hunk.lines.length, 0);
                    return fileDiffHtml(file, comments, drawnSideBySide, mark === 'viewed', Viewed.isOpen(mark, lines, before.get(file.file.path)));
                })
                .join('')}
        </div>`;
    body.scrollTop = scroll;
    if (focused !== undefined) viewedBox(body, focused)?.focus({ preventScroll: true });

    const box = body.querySelector<HTMLTextAreaElement>('#comment-input');
    // Folded away with its file, it keeps its text but has no size and can't be typed in.
    if (!box || box.closest('details:not([open])')) return;
    autosize(box);
    if (!focusComment && !place?.typing) return;
    if (place?.typing) {
        // Lines that came or went above the box don't move it while it's typed in.
        body.scrollTop += box.getBoundingClientRect().top - place.top;
        box.focus({ preventScroll: true });
    } else {
        box.focus();
    }
    box.setSelectionRange(place?.start ?? box.value.length, place?.end ?? box.value.length);
}

function diffCommentHtml(comment: DiffComment, index: number, where = ''): string {
    return `<div class="diff-comment"><span>${where}${escapeHtml(comment.text)}</span><button class="link-button" data-remove-comment="${index}">Remove</button></div>`;
}

/** The box a comment is written in, with its text so far. */
function commentEditorHtml(text: string): string {
    return `
        <div class="diff-comment-editor">
            <textarea class="input" id="comment-input" rows="2" placeholder="What should the agent change here?">${escapeHtml(text)}</textarea>
            <div class="diff-comment-actions">
                <button class="button button-ghost" data-action="cancel-comment">Cancel</button>
                <button class="button button-primary" data-action="add-comment">Add comment</button>
            </div>
        </div>`;
}

/**
 * The comments whose line isn't among the changes shown, and the one being written if its line
 * went: they stay at the top, to send, finish or remove. Empty when every line is still there.
 */
function strayCommentsHtml(files: FileDiff[], comments: DiffComment[], agent: AgentView): string {
    const where = (comment: DiffComment) => `<span class="diff-stray-line mono">${escapeHtml(comment.path)}, ${escapeHtml(Agents.lineName(comment))}</span>`;
    const stray = comments.flatMap((comment, index) => (Agents.lineInDiff(files, comment) ? [] : [diffCommentHtml(comment, index, where(comment))]));
    const draft = agentState.commentDrafts[agent.id];
    if (draft?.text.trim() && !Agents.lineInDiff(files, draft)) stray.push(where(draft) + commentEditorHtml(draft.text));
    if (!stray.length) return '';
    return `
        <div class="diff-stray">
            <div class="diff-tip">Comments on lines that aren’t shown</div>
            ${stray.join('')}
        </div>`;
}

/** The comment being written on the open task's diff. */
function commentDraft(): CommentDraft | null {
    return agentState.commentDrafts[selectedAgent()?.id ?? ''] ?? null;
}

/** The comments on one diff line, and the box to write one if it's open there. */
function lineCommentsHtml(file: FileDiff, line: Line, comments: DiffComment[]): string {
    const spot = Agents.lineSpot(line);
    const here = comments.map((comment, index) => ({ comment, index })).filter(({ comment }) => Agents.commentOn(comment, file.path, spot));
    const draft = commentDraft();
    const writing = Agents.writingCommentOn(draft, selectedAgent()?.id, file.path, spot);
    return here.map(({ comment, index }) => diffCommentHtml(comment, index)).join('') + (writing ? commentEditorHtml(draft?.text ?? '') : '');
}

/** The + on a diff line's number, which opens the box to comment on it. */
function addCommentHtml(file: FileDiff, line: Line): string {
    const spot = Agents.lineSpot(line);
    return `<button class="diff-comment-add" data-comment-path="${escapeHtml(file.path)}" data-comment-line="${spot.number}" data-comment-side="${spot.side}" data-comment-code="${escapeHtml(line.text)}" title="Comment on this line">+</button>`;
}

function fileDiffHtml(shown: ShownDiff, comments: DiffComment[], sideBySide: boolean, viewed: boolean, open: boolean): string {
    const { file, hidden } = shown;
    const nameAt = file.path.lastIndexOf('/') + 1;
    const table = diffTableHtml(shown, sideBySide, {
        beside: (line) => addCommentHtml(file, line),
        under: (line) => lineCommentsHtml(file, line, comments),
    });
    return `
        <details class="diff-file" data-viewed="${viewed}" ${open ? 'open' : ''}>
            <summary data-path="${escapeHtml(file.path)}">
                <span class="diff-fold" aria-hidden="true">${agentIcons.chevron}</span>
                <span class="diff-status ${file.status}" title="${escapeHtml(file.status)}">${fileStatusLetters[file.status]}</span>
                <span class="diff-path mono" title="${escapeHtml(file.path)}">${file.old_path ? `<span class="diff-folder">${escapeHtml(file.old_path)} → </span>` : ''}<span class="diff-folder">${escapeHtml(file.path.slice(0, nameAt))}</span>${escapeHtml(file.path.slice(nameAt))}</span>
                ${hidden ? `<span class="diff-tip" title="${escapeHtml(hiddenLabel(hidden))}">${hidden} hidden</span>` : ''}
                <span class="diff-unsent">${escapeHtml(unsentOn(file, comments))}</span>
                <span class="additions">+${file.additions}</span>
                <span class="deletions">−${file.deletions}</span>
                ${editButtonHtml(file)}
                <label class="checkbox" ${shortcutTitle('Fold until it changes', 'view-file')}><input type="checkbox" data-viewed-path="${escapeHtml(file.path)}" data-fingerprint="${escapeHtml(file.fingerprint)}" ${viewed ? 'checked' : ''}> Viewed</label>
            </summary>
            ${table}
        </details>`;
}

/** What a file's header says, once it's folded, of the comments on it still to send. */
function unsentOn(file: FileDiff, comments: DiffComment[]): string {
    return Viewed.unsentLabel(file, comments, commentDraft());
}

/** Say on a file's header that the comment being written on it came or went: typing doesn't draw the changes again. */
function showUnsent(box: HTMLElement): void {
    const agent = selectedAgent();
    const details = box.closest('.diff-file');
    const label = details?.querySelector('.diff-unsent');
    const path = details?.querySelector('summary')?.dataset.path;
    const file = diffsShown()?.find((candidate) => candidate.path === path);
    if (agent && label && file) label.textContent = unsentOn(shownDiff(file, agent.id).file, agentState.diffComments[agent.id] ?? []);
}

/** The files of task `id` marked as viewed. */
function marksOf(id: string): Map<string, string> {
    return agentState.viewed.get(id) ?? new Map<string, string>();
}

/** The Viewed checkbox of the file at `path`. */
function viewedBox(body: HTMLElement, path: string): HTMLInputElement | null {
    return body.querySelector<HTMLInputElement>(`[data-viewed-path="${CSS.escape(path)}"]`);
}

/** Mark a file as viewed with the `fingerprint` its changes had on screen, or take its mark away with null. */
function setViewed(agent: AgentView, path: string, fingerprint: string | null): void {
    const marks = new Map(marksOf(agent.id));
    if (fingerprint === null) marks.delete(path);
    else marks.set(path, fingerprint);
    agentState.viewed.set(agent.id, marks);
    renderDiff();
    // Folded from further down, its header would be left above the window.
    const body = $('#agent-body');
    if (body) viewedBox(body, path)?.closest('summary')?.scrollIntoView({ block: 'nearest' });
    void call('set_file_viewed', { id: agent.id, path, fingerprint });
}

/** Mark the file with the keyboard, or the first in sight that isn't viewed. */
function markFileInSight(): void {
    const body = $('#agent-body');
    if (!body) return;
    const files = [...body.querySelectorAll<HTMLElement>('details.diff-file')];
    const places = files.map((file) => {
        const { top, bottom } = file.getBoundingClientRect();
        return { top, bottom, viewed: file.dataset.viewed === 'true', focused: file.contains(document.activeElement) };
    });
    files[Viewed.fileToMark(places, body.getBoundingClientRect())]?.querySelector<HTMLInputElement>('[data-viewed-path]')?.click();
}

/** The task's files as the Changes view draws them, and how many whitespace changes that leaves out. */
function shownFiles(files: FileDiff[], id: string): { shown: ShownDiff[]; hidden: number } {
    const shown = files.map((file) => shownDiff(file, id));
    return { shown, hidden: shown.reduce((sum, file) => sum + file.hidden, 0) };
}

/** Says how many whitespace changes aren't shown, with a way to see them, or to hide them again. */
function hiddenHtml(hidden: number, id: string): string {
    const asked = whitespaceAsked(id);
    if (!hidden && !asked) return '';
    return `<div class="diff-hidden">${hidden ? escapeHtml(hiddenLabel(hidden)) : 'Whitespace changes shown'}<button type="button" class="link-button" data-action="toggle-whitespace">${asked ? 'Hide' : 'Show'}</button></div>`;
}

/** What the changes were last drawn for, of the look in Settings: other parts of it don't draw them again. */
let shownDiffLook = '';

/** Whether the changes were last drawn side by side, to draw them again once the room for that changes. */
let drawnSideBySide = false;

/** Whether the Changes view draws side by side in `body` now. Out of sight it has no width, and stays as it was. */
function sideBySideIn(body: HTMLElement): boolean {
    if (!body.clientWidth) return drawnSideBySide;
    const style = getComputedStyle(body);
    return drawsSideBySide(body.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight) - DIFF_MARGINS);
}

const diffWidth = new ResizeObserver(() => {
    const body = $('#agent-body');
    if (body && sideBySideIn(body) !== drawnSideBySide) renderDiff();
});

/** A diff load waiting for a burst of tool calls to settle. */
let diffRefresh: ReturnType<typeof setTimeout> | undefined;

/** The newest diff load: an older one answering later, or for a task no longer open, is dropped. */
let diffRequest = 0;

async function loadDiff(): Promise<void> {
    const agent = selectedAgent();
    if (!agent) return;
    // Without a worktree there's nothing to load; the view says why.
    if (!agent.base_commit) {
        renderDiff();
        return;
    }
    // What changed the files, such as an edit saved in Vixen, changed what's left to commit.
    if (Agents.canFinish(agent) && agent.role !== 'reviewer') void lookAtBranch(agent.id);
    const request = ++diffRequest;
    const current = () => request === diffRequest && selectedAgent()?.id === agent.id;
    agentState.diffLoading = true;
    renderSidePanel();
    try {
        const diff = await call<AgentDiff>('agent_diff', { id: agent.id });
        if (current()) {
            agentState.diff = diff.files;
            agentState.diffFingerprint = diff.fingerprint;
            agentState.diffFor = agent.id;
            agentState.diffError = null;
            // Only the first time: a later answer may have left before the newest mark was made.
            if (!agentState.viewed.has(agent.id)) agentState.viewed.set(agent.id, new Map(Object.entries(diff.viewed)));
        }
    } catch (error) {
        if (current()) {
            agentState.diff = null;
            agentState.diffFingerprint = null;
            agentState.diffFor = agent.id;
            agentState.diffError = error instanceof Error ? error.message : String(error);
        }
    } finally {
        // Only the newest load says when loading is over.
        if (request === diffRequest) {
            agentState.diffLoading = false;
            renderSidePanel();
            renderDiff();
            drawFile(diffsShown());
            void readFile(diffsShown);
        }
    }
}

function renderAgentsAll(): void {
    renderTaskList();
    renderAgentMain();
}

/** Draw what shows Claude's accounts again, and leave the message being typed alone. */
function renderAccounts(): void {
    renderTaskList();
    renderStatusLine();
    renderSidePanel();
}

// ---- Actions ----------------------------------------------------------------------------

function autosize(textarea: HTMLTextAreaElement | null): void {
    if (!textarea) return;
    textarea.style.height = 'auto';
    textarea.style.height = `${Math.min(textarea.scrollHeight, 240)}px`;
    textarea.style.overflowY = textarea.scrollHeight > 240 ? 'auto' : 'hidden';
}

/** What is selected in a message box that is being typed in; null when it isn't. */
function caretIn(selector: string): [number, number] | null {
    const input = $<HTMLTextAreaElement>(selector);
    return input && input === document.activeElement ? [input.selectionStart, input.selectionEnd] : null;
}

/** Type in a message box, at `caret`, or after what it holds. */
function typeIn(selector: string, caret: [number, number] | null = null): void {
    const input = $<HTMLTextAreaElement>(selector);
    if (!input) return;
    input.focus();
    input.setSelectionRange(...(caret ?? [input.value.length, input.value.length]));
}

/** For each agent whose conversation is loading, what each load has heard reported since it began. */
const reportedWhileLoading = new Map<string, Set<Agents.ReportedEntry[]>>();

/** An agent's conversation, with the entries that came while it loaded put in their places. */
async function loadTranscript(id: string): Promise<Entry[]> {
    const reported: Agents.ReportedEntry[] = [];
    const loads = reportedWhileLoading.get(id) ?? new Set();
    loads.add(reported);
    reportedWhileLoading.set(id, loads);
    try {
        return Agents.replayEntries(await call<Entry[]>('agent_transcript', { id }), reported);
    } finally {
        loads.delete(reported);
        if (!loads.size) reportedWhileLoading.delete(id);
    }
}

async function selectAgent(id: string | null | undefined): Promise<void> {
    if (!id) return;
    setView('agents');
    const switching = agentState.selectedAgentId !== id;
    if (switching) {
        closeFind();
        agentState.closedOverTask.clear();
    }
    keptUnread = null;
    agentState.selectedAgentId = id;
    agentState.view = 'chat';
    if (agentState.diffFor !== id) {
        agentState.diff = null;
        agentState.diffFingerprint = null;
        agentState.diffFor = null;
        agentState.diffError = null;
    }
    renderTaskList();
    if (switching) {
        void call('agent_opened', { id });
        void loadRuns(id);
    }
    // Show the task at once, with what is known of its conversation, so nothing typed or sent
    // while it loads goes to the task shown before.
    if (switching) renderAgentMain();
    agentState.transcripts[id] = await loadTranscript(id);
    noteActivity(id, null);
    if (agentState.selectedAgentId !== id) return;
    // Typing may have begun while it loaded, and goes on where it was.
    const caret = caretIn('#agent-input');
    renderAgentMain();
    markSeenIfLooking();
    void loadDiff();
    typeIn('#agent-input', caret);
}

/** Open a task's conversation at one of its entries, opening its group of tool calls if it's in one. */
async function showEntry(id: string, entry: number): Promise<void> {
    await selectAgent(id);
    if (agentState.selectedAgentId !== id) return;
    const found = Agents.blockOf(agentState.transcripts[id] ?? [], entry);
    if (!found) return;
    if (found.group !== null) {
        agentState.expanded.add(`${id}:g${found.group}`);
        // Also when Settings hides it: the user asked for this one.
        agentState.revealed.add(`${id}:g${found.group}`);
        renderTranscript();
    }
    const block = $('#agent-body .transcript')?.children[found.position];
    if (!(block instanceof HTMLElement)) return;
    following.on = false;
    block.scrollIntoView({ block: 'center' });
    // Taken off first and put back on the next frame, so the same place shown twice lights up again.
    block.classList.remove('found');
    requestAnimationFrame(() => block.classList.add('found'));
}

function showNewTask(projectId?: string | null): void {
    setView('agents');
    agentState.selectedAgentId = null;
    if (projectId && projectId !== agentState.newTaskProjectId) {
        agentState.baseChoice = null;
        agentState.onBaseChoice = false;
        agentState.afterChoice = null;
        agentState.stackChoice = null;
    }
    if (projectId) agentState.newTaskProjectId = projectId;
    renderTaskList();
    renderAgentMain();
    typeIn('#new-agent-input');
}

/** The open task the user marked unread: it stays so until it's opened again or does something. */
let keptUnread: string | null = null;

function markSeenIfLooking(): void {
    markSideSeen();
    const agent = selectedAgent();
    if (agent?.unseen && agent.id !== keptUnread && state.view === 'agents' && document.hasFocus()) {
        agent.unseen = false;
        renderTaskList();
        call('mark_agent_seen', { id: agent.id }).catch(() => {});
    }
}

/** A project added somewhere else, such as the setup page: list it. */
function takeProject(project: Project): void {
    agentState.projects = Agents.upsertById(agentState.projects, project);
    renderTaskList();
    renderAgentMain();
}

/**
 * Add the project at `path` and start a new task in it. A folder that isn't a git repository
 * yet can be made one, as agents need git.
 */
async function addProjectAt(path: string): Promise<void> {
    if (!(await invoke<boolean>('is_git_repository', { path }))) {
        const name = path.split('/').filter(Boolean).at(-1) ?? path;
        const result = await showDialog({
            title: `Make “${name}” a git repository?`,
            body: '<p class="dialog-text">Agents need git. Vixen runs <code>git init</code> there and commits the files as they are.</p>',
            actions: [
                { label: 'Cancel', value: null },
                { label: 'Make It a Repository', value: 'create', className: 'button-primary' },
            ],
        });
        if (!result) return;
        await createProjectAt(path);
        return;
    }
    takeAddedProject(await call<Project>('add_project', { path }), 'Added');
}

/** Make a project at `path`: a new folder, or one without git yet. */
async function createProjectAt(path: string): Promise<void> {
    takeAddedProject(await call<Project>('create_project', { path }), 'Created');
}

/** Name a new project and pick its folder in a macOS dialog, then start a task in it. */
async function newProject(): Promise<void> {
    const path = await call<string | null>('choose_new_project_folder');
    if (path) await createProjectAt(path);
}

function takeAddedProject(project: Project, verb: 'Added' | 'Created'): void {
    agentState.projects = Agents.upsertById(agentState.projects, project);
    showNewTask(project.id);
    toast(`${verb} ${project.name}`);
}

async function renameProject(id: string | undefined): Promise<void> {
    const project = agentState.projects.find((candidate) => candidate.id === id);
    if (!project) return;
    const result = await showDialog({
        title: `Rename ${project.name}`,
        body: 'Its folder keeps its own name.',
        input: { value: project.name, placeholder: 'Project name', spellcheck: false },
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Rename', value: 'rename', className: 'button-primary' },
        ],
    });
    const name = result?.value?.trim();
    if (!name || name === project.name) return;
    const renamed = await call<Project>('rename_project', { id: project.id, name });
    agentState.projects = Agents.upsertById(agentState.projects, renamed);
    renderAgentsAll();
}

async function renameAgent(agent: AgentView): Promise<void> {
    const result = await showDialog({
        title: 'Rename this task',
        body: 'Its branch keeps its own name.',
        input: { value: agent.title, placeholder: 'Task name', maxLength: 120 },
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Rename', value: 'rename', className: 'button-primary' },
        ],
    });
    const title = result?.value?.trim();
    if (!title || title === agent.title) return;
    await call('rename_agent', { id: agent.id, title });
}

/** Have a model name the task again: the new title shows once it comes. */
function regenerateTitle(agent: AgentView): Promise<void> {
    return once(retitleKey(agent.id), async () => {
        toast('Thinking of a title…');
        await call('regenerate_agent_title', { id: agent.id });
    });
}

/** What naming a task again runs under, in `once`. */
function retitleKey(id: string): string {
    return `retitle:${id}`;
}

async function markUnread(agent: AgentView): Promise<void> {
    // Before the call: the screen hears of the change before the call returns.
    if (agent.id === agentState.selectedAgentId) keptUnread = agent.id;
    try {
        await call('mark_agent_unseen', { id: agent.id });
    } catch (error) {
        if (keptUnread === agent.id) keptUnread = null;
        throw error;
    }
}

function togglePin(agent: AgentView): void {
    // A worker or reviewer is listed under the task it belongs to.
    if (agent.parent_id) return;
    call('pin_agent', { id: agent.id, pinned: !agent.pinned }).catch(() => {});
}

/** Whether a task can be put on hold now: it leads its team, all of it between turns, and Vixen isn't finishing it. */
function canHoldNow(agent: AgentView): boolean {
    const team = new Set(Agents.goingWith(agentState.agents, agent.id));
    return !agent.parent_id && !once.has(finishKey(agent.id)) && Hold.canHold(agentState.agents.filter((other) => team.has(other.id)));
}

/** Put a task on hold until the user brings it back, or until a time. */
async function holdAgent(agent: AgentView, until: Date | null): Promise<void> {
    const warning = await call<string | null>('hold_agent', { id: agent.id, until: until?.toISOString() ?? null });
    toast(warning ?? (until ? `Snoozed until ${Hold.returnTime(until)}` : 'On hold'));
}

async function bringBack(agent: AgentView): Promise<void> {
    await call('bring_back_agent', { id: agent.id });
    // The open task's app starts again, when it starts by itself.
    if (agentState.selectedAgentId === agent.id) void call('agent_opened', { id: agent.id });
}

/** Put a task on hold, or bring back one that is. */
function toggleHold(agent: AgentView): void {
    (Hold.heldBy(agent, agentState.agents) ? bringBack(agent) : holdAgent(agent, null)).catch(() => {});
}

/** The times to snooze a task until. */
function snoozeItems(agent: AgentView): MenuEntry[] {
    return Hold.snoozeChoices().map(({ label, until }) => ({ label, shortcut: Hold.returnTime(until), run: () => holdAgent(agent, until) }));
}

/** What ⌘K offers to do with the open task: put it on hold, snooze it, or bring it back. */
function holdPaletteItems(): Item[] {
    const agent = state.view === 'agents' ? selectedAgent() : null;
    return agent ? Palette.holdItems(agent.id, !!Hold.heldBy(agent, agentState.agents), canHoldNow(agent), currentShortcuts()['hold-task']) : [];
}

/** Put the task ⌘K was about on hold, or bring it back. */
function holdFromPalette(id: string, until: Date | null | 'back'): void {
    const agent = agentState.agents.find((candidate) => candidate.id === id);
    if (agent) (until === 'back' ? bringBack(agent) : holdAgent(agent, until)).catch(() => {});
}

/** Search the open task's conversation, going back to it from its changes first. */
function findInConversation(): void {
    const id = agentState.selectedAgentId;
    if (!id) return;
    if (agentState.view !== 'chat') {
        agentState.view = 'chat';
        renderAgentMain();
    }
    openFind(id, () => (following.on = false));
}

/** A new task that starts from the branch this one started from. */
function newTaskOnBase(agent: AgentView): void {
    showNewTask(agent.project_id);
    agentState.stackChoice = null;
    agentState.baseChoice = agent.base_branch;
    agentState.onBaseChoice = false;
    renderPickers();
}

async function removeProject(id: string | undefined): Promise<void> {
    const project = agentState.projects.find((candidate) => candidate.id === id);
    if (!project) return;
    const result = await showDialog({
        title: `Remove ${project.name}?`,
        body: 'The folder itself isn’t touched.',
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Remove', value: 'remove', className: 'button-danger' },
        ],
    });
    if (!result) return;
    await call('remove_project', { id });
    agentState.projects = agentState.projects.filter((candidate) => candidate.id !== id);
    if (agentState.newTaskProjectId === id) agentState.newTaskProjectId = null;
    renderAgentsAll();
}

/** Runs an action unless the same one, such as `send:` and an agent's id, is still under way, as when Enter is pressed twice. */
const once = Agents.oneAtATime();

function startAgent(projectId: string | undefined, prompt: string): Promise<void> {
    if (!prompt.trim()) return Promise.resolve();
    if (!projectId) {
        toast('Choose a project below the box first, or No project to just ask.', 'error');
        return Promise.resolve();
    }
    return once(`start:${projectId}`, () => createAgent(projectId, prompt));
}

async function createAgent(projectId: string, prompt: string): Promise<void> {
    const attached = agentState.attachments[`new:${projectId}`] ?? [];
    // Starting can take a while: what's picked, typed or opened meanwhile isn't this task's.
    const picked = newTaskPicks();
    const opened = agentState.selectedAgentId;
    const choice = agentState.modelChoice ? Settings.parseChoice(agentState.modelChoice) : null;
    const effort = agentState.effortChoice;
    const permissionMode = agentState.permissionChoice;
    const baseBranch = agentState.baseChoice;
    const on = workOnShown(agentState.projects.find((project) => project.id === projectId) ?? null);
    if (on.pullRequest) toast('Getting the pull request’s branch…');
    // Only what the composer showed: a task that started working, say, is no longer a choice.
    const asked = {
        projectId,
        prompt,
        choice,
        effort,
        permissionMode,
        baseBranch,
        ownWords: ownWordsIn(`new:${projectId}`, prompt),
        lead: agentState.leadChoice,
        after: Agents.afterChoiceShown(agentState.agents, projectId, agentState.afterChoice),
        stackedOn: Agents.stackChoiceShown(agentState.agents, projectId, agentState.stackChoice),
        images: Attachments.imagesOf(attached),
        ...on,
    };
    const created = await call<AgentView>('create_agent', { ...asked, files: await Attachments.filesOf(attached) });
    agentState.attachments[`new:${projectId}`] = (agentState.attachments[`new:${projectId}`] ?? []).filter((attachment) => !attached.includes(attachment));
    if (JSON.stringify(newTaskPicks()) === JSON.stringify(picked)) {
        agentState.baseChoice = null;
        agentState.onBaseChoice = false;
        agentState.dismissedPullRequest = null;
        agentState.afterChoice = null;
        agentState.stackChoice = null;
        agentState.leadChoice = false;
        agentState.modelChoice = null;
        agentState.effortChoice = null;
        agentState.permissionChoice = null;
    }
    const left = Agents.draftAfterStart(prompt, agentState.drafts[`new:${projectId}`] ?? '');
    agentState.drafts[`new:${projectId}`] = left;
    agentState.agents = Agents.upsertById(agentState.agents, created);
    if (!left && state.view === 'agents' && agentState.selectedAgentId === opened && newTaskProject()?.id === picked.projectId) {
        await selectAgent(created.id);
        return;
    }
    renderTaskList();
    toast(`Started “${created.title}”.`);
    const input = $<HTMLTextAreaElement>('#new-agent-input');
    if (!input || newTaskProject()?.id !== projectId) return;
    // Only the message that went leaves the box, so typing goes on where it was.
    const fromEnd = input.value.length - input.selectionStart;
    input.value = left;
    input.setSelectionRange(Math.max(0, left.length - fromEnd), Math.max(0, left.length - fromEnd));
    autosize(input);
    const form = input.form;
    if (form) refreshAttachments(form);
}

/** What the new-task composer has picked, for which project. */
function newTaskPicks() {
    const { baseChoice, onBaseChoice, dismissedPullRequest, afterChoice, stackChoice, leadChoice, modelChoice, effortChoice, permissionChoice } = agentState;
    return { projectId: newTaskProject()?.id, baseChoice, onBaseChoice, dismissedPullRequest, afterChoice, stackChoice, leadChoice, modelChoice, effortChoice, permissionChoice };
}

/** Whose commands the message box offers. */
function commandsFor(): CommandsFor {
    const agent = selectedAgent();
    if (agent) return { id: agent.id, projectId: agent.project_id, choice: agent.choice };
    return { id: null, projectId: newTaskProject()?.id ?? '', choice: agentState.modelChoice ? Settings.parseChoice(agentState.modelChoice) : null };
}

/** Do what a message box asks of Vixen itself, such as /model. Whether it did. */
function runOwnCommand(box: HTMLTextAreaElement): boolean {
    const action = ownAction(box.value);
    if (!action) return false;
    if (action === 'skills') {
        reopenCommandMenu(box, commandsFor());
        return true;
    }
    const task = selectedAgent();
    if (action === 'side' && !task) {
        toast('Start the task first, then ask beside it.', 'error');
        return true;
    }
    const question = sideQuestion(box.value) ?? '';
    closeCommandMenu();
    box.value = '';
    agentState.recall = null;
    const key = box.form ? composerKey(box.form) : undefined;
    if (key) agentState.drafts[key] = '';
    autosize(box);
    if (action === 'side') {
        if (task) openSide(task, question);
    } else if (action === 'plan') pickPermission(Agents.togglePlan(permissionOf(selectedAgent()), defaultsOf(selectedAgent()).permission)).catch(() => {});
    else if (agentState.openMenu !== 'model') toggleMenu('model');
    return true;
}

function sendToAgent(text: string): Promise<void> {
    const agent = selectedAgent();
    if (!agent) return Promise.resolve();
    return once(`send:${agent.id}`, () => sendMessage(agent, text));
}

/** Send what was typed and attached; if it can't go, put it back in the composer. */
async function sendMessage(agent: AgentView, text: string): Promise<void> {
    // Taken now: what's attached while this one is on its way goes with the next message.
    const attached = agentState.attachments[agent.id] ?? [];
    if (!text.trim() && !attached.length) return;
    const words = Corrections.follow(agentState.words[agent.id], text, false);
    agentState.drafts[agent.id] = '';
    agentState.attachments[agent.id] = [];
    showComposer(agent.id);
    try {
        const files = await Attachments.filesOf(attached);
        await call('send_to_agent', { id: agent.id, text, images: Attachments.imagesOf(attached), files, ownWords: Corrections.ownWords(words) });
    } catch {
        agentState.drafts[agent.id] = Agents.restoredDraft(text, agentState.drafts[agent.id] ?? '');
        agentState.words[agent.id] = words;
        agentState.attachments[agent.id] = [...attached, ...(agentState.attachments[agent.id] ?? [])].filter(isAttached);
        showComposer(agent.id);
    }
}

/** The user's own words in the message `text` from the composer `key` (the drafts' keys). */
function ownWordsIn(key: string, text: string): string {
    return Corrections.ownWords(Corrections.follow(agentState.words[key], text, false));
}

/** Show agent `id`'s draft and what's attached in the composer, if it's the one open. */
function showComposer(id: string): void {
    if (selectedAgent()?.id !== id) return;
    agentState.recall = null;
    const input = $<HTMLTextAreaElement>('#agent-input');
    if (input) {
        input.value = agentState.drafts[id] ?? '';
        autosize(input);
    }
    const form = $('#agent-composer');
    if (form) refreshAttachments(form);
}

/** Step through the messages the user sent earlier with ↑ and ↓. Whether the key did that. */
function recallKey(event: KeyboardEvent, box: HTMLTextAreaElement): boolean {
    const agent = selectedAgent();
    if (!agent) return false;
    const recall = stepRecall(event, box.value, agent.id, agentState.recall, () => sentMessages(agentState.transcripts[agent.id] ?? [], agent.role));
    if (recall === undefined) return false;
    event.preventDefault();
    agentState.recall = recall;
    // Without an input event: that would keep it as a draft, and open the commands on a slash.
    box.value = messageShown(agent.id);
    box.setSelectionRange(box.value.length, box.value.length);
    autosize(box);
    return true;
}

// ---- Attached images and files --------------------------------------------------------

function attachButtonHtml(): string {
    return `<button type="button" class="plus-button" data-action="attach" title="Attach files">${agentIcons.paperclip}</button>`;
}

/** A file in the composer or in a message that was sent: its name, its size or what it waits for, and a button to remove it. */
function fileChipHtml(file: Pick<AttachedFile, 'name'>, detail: string, button = ''): string {
    return `<span class="file-chip" title="${escapeHtml(file.name)}">${agentIcons.file}<span class="file-chip-name">${escapeHtml(file.name)}</span><span class="file-chip-size">${escapeHtml(detail)}</span>${button}</span>`;
}

/** What waits to go with the message typed in the composer `key` (the drafts' keys): images as thumbnails, other files by name. */
function attachmentsHtml(key: string | undefined): string {
    const attachments = (key ? agentState.attachments[key] : undefined) ?? [];
    const removeHtml = (index: number, what: string) =>
        `<button type="button" class="attachment-remove" data-remove-attachment="${index}" title="Remove this ${what}">${agentIcons.cross}</button>`;
    return `<div class="composer-attachments" ${attachments.length ? '' : 'hidden'}>${attachments
        .map((attachment, index) =>
            attachment.kind === 'image'
                ? `<span class="composer-image"><img src="${escapeHtml(attachment.url)}" alt="Attached image">${removeHtml(index, 'image')}</span>`
                : fileChipHtml(attachment, attachment.state === 'adding' ? 'Adding…' : fileSize(attachment.size), removeHtml(index, 'file')),
        )
        .join('')}</div>`;
}

/** Whether an attachment can still go with a message: a file that couldn't be read can't. */
function isAttached(attachment: Attachments.WaitingAttachment): boolean {
    return attachment.kind === 'image' || attachment.state === 'adding' || attachment.state === 'ready';
}

function composerKey(form: HTMLElement): string | undefined {
    return form.id === 'new-agent-composer' ? `new:${form.dataset.project}` : selectedAgent()?.id;
}

/** The composer whose message is on screen, by the drafts' keys, going by the state that is about to be drawn. */
function shownComposerKey(): string | null {
    if (!agentState.projects.length || selectedArchived()) return null;
    const agent = selectedAgent();
    if (!agent) return `new:${newTaskProject()?.id ?? ''}`;
    return agentState.view === 'chat' ? agent.id : null;
}

/** The message box on screen, if there is one, and the drafts' key of what's in it. */
function openComposer(): { key: string; box: HTMLTextAreaElement } | null {
    const box = state.view === 'agents' ? $<HTMLTextAreaElement>('#agent-input, #new-agent-input') : null;
    const key = box?.form ? composerKey(box.form) : undefined;
    return box && key ? { key, box } : null;
}

function refreshAttachments(form: HTMLElement): void {
    const strip = form.querySelector('.composer-attachments');
    if (strip) strip.outerHTML = attachmentsHtml(composerKey(form));
}

async function attachFiles(form: HTMLElement, picked: Attachments.PickedFile[]): Promise<void> {
    const key = composerKey(form);
    if (!key) return;
    const images = (agentState.attachments[key] ?? []).filter((attachment) => attachment.kind === 'image').length;
    const { take, problem } = attachable(picked, { images, files: (agentState.attachments[key] ?? []).length - images });
    if (problem) toast(problem, 'error');
    const waiting = await Promise.all(take.map((file) => Attachments.waitFor(file, () => settleAttachments(key))));
    // One may have turned out unreadable while the others were read.
    agentState.attachments[key] = [...(agentState.attachments[key] ?? []), ...waiting].filter(isAttached);
    // The message box may have been drawn again meanwhile, as when the conversation loaded.
    if (form.isConnected) refreshAttachments(form);
    else settleAttachments(key);
}

/** Show that a file of composer `key` is all there, or drop it when it couldn't be read. */
function settleAttachments(key: string): void {
    agentState.attachments[key] = (agentState.attachments[key] ?? []).filter(isAttached);
    const form = $('#new-agent-composer') ?? $('#agent-composer');
    if (form && composerKey(form) === key) refreshAttachments(form);
}

/** Let go of an agent's conversation and its pictures, once it's archived or gone. */
function forgetConversation(id: string): void {
    for (const path of Agents.imagePaths(agentState.transcripts[id] ?? [])) delete agentState.imageUrls[path];
    delete agentState.transcripts[id];
}

/** Fill in the conversation's images, which Vixen keeps as files. */
function loadImages(root: ParentNode): void {
    // The pictures are put in here rather than in the conversation's HTML, which is built again
    // on every entry and would otherwise carry each picture's whole data each time.
    root.querySelectorAll<HTMLImageElement>('img[data-attachment]:not([src])').forEach((image) => {
        const path = image.dataset.attachment ?? '';
        const loaded = agentState.imageUrls[path];
        if (loaded) {
            image.src = loaded;
            return;
        }
        call<string>('attachment_data', { path })
            .then((url) => {
                agentState.imageUrls[path] = url;
                image.src = url;
            })
            .catch(() => (image.closest('.tool-shot') ?? image).remove());
    });
}

/**
 * The commit message a model writes for the agent's work, for a dialog to show while the user
 * reads it; with `wholeBranch`, a pull request's title and description. Empty if it couldn't,
 * and Vixen writes one again as it commits.
 */
function writeCommitMessage(agent: AgentView, wholeBranch: boolean): Promise<string> {
    return call<string>('write_commit_message', { id: agent.id, wholeBranch }).catch(() => '');
}

/**
 * One of the selected task's actions that finish its work: committing, pushing, merging, opening a
 * pull request or archiving. Only one runs at a time, and the menus offer none while it does.
 */
function finishing<A extends unknown[]>(action: (...args: A) => Promise<void>): (...args: A) => Promise<void> {
    return async (...args) => {
        const id = selectedAgent()?.id;
        if (!id) return;
        let ran = false;
        let changed = false;
        await once(finishKey(id), async () => {
            ran = true;
            try {
                await withoutUnsaved(id, () => action(...args));
            } finally {
                // Not when its dialog was cancelled. Also when it failed, maybe halfway: the bar
                // shows how it is now, not how it was.
                changed = finishingLabels.delete(id);
                if (changed) forgetBranch(id);
            }
        }).finally(() => {
            if (!changed) return;
            void lookAtBranch(id);
            if (selectedAgent()?.id === id) renderSidePanel();
        });
        // Once it's over, the menus and the bar offer finishing again.
        if (ran && selectedAgent()?.id === id) renderSidePanel();
    };
}

/** What each task's finishing action says it's doing while it runs, so the bar keeps saying so when it's drawn again. */
const finishingLabels = new Map<string, string>();

/** What a task's finishing action runs under, in `once`. */
function finishKey(id: string): string {
    return `finish:${id}`;
}

/** Whether a task can be committed, merged and the like now: it's between turns and isn't finishing already. */
function canFinishNow(agent: AgentView): boolean {
    return Agents.canFinish(agent) && !once.has(finishKey(agent.id));
}

const commitAgent = finishing(commitAgentNow);
const mergeAgent = finishing(mergeAgentNow);
const openPullRequest = finishing(openPullRequestNow);
const archiveAgent = finishing(archiveAgentNow);
/** Merge the open task's pull request on GitHub, only at `head`, the commit the bar showed. */
export const mergePullRequest = finishing(mergePullRequestNow);

/** Commit the agent's work on its branch, and with `push` push the branch, with a message written from the changes. */
async function commitAgentNow(push: boolean): Promise<void> {
    const agent = selectedAgent();
    if (!agent || !Agents.canFinish(agent)) return;
    showRowBusy('finish', push ? 'Pushing…' : 'Committing…');
    try {
        // An empty message is written from the changes.
        toast(push ? await call<string>('push_agent', { id: agent.id, message: '' }) : await call<string>('commit_agent', { id: agent.id, message: '' }));
    } finally {
        renderSidePanel();
    }
}

async function mergePullRequestNow(head: string): Promise<void> {
    const agent = selectedAgent();
    if (!agent || !Agents.canFinish(agent)) return;
    showRowBusy('finish', 'Merging…');
    toast(await call<string>('merge_pull_request', { id: agent.id, head }));
}

/** Ask the agent to get its work merged, in words the user can change first; `typed` are theirs from a try that failed. */
async function askToMerge(agent: AgentView, typed?: string): Promise<void> {
    const result = await showDialog({
        title: 'Ask the agent to merge',
        body: `${branchRouteHtml(agent.branch, Finish.mergesInto(agent))}<p class="dialog-text">It also fixes conflicts and failed checks.</p>`,
        input: { value: typed ?? Finish.askToMergeText(agent, branchOf(agent.id)), rows: 8, multiline: true },
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Send', value: 'send', className: 'button-primary' },
        ],
    });
    const text = result?.value?.trim();
    if (!text) return;
    let sent = false;
    try {
        await once(`send:${agent.id}`, async () => {
            await call('send_to_agent', { id: agent.id, text });
            sent = true;
        });
    } catch {
        // The toast says why; what was typed isn't lost.
    }
    if (sent) return;
    if (selectedAgent()?.id === agent.id) return askToMerge(agent, text);
    agentState.drafts[agent.id] = Agents.restoredDraft(text, agentState.drafts[agent.id] ?? '');
}

/** The words typed for a merge, push or pull request that failed, by that and its task: the next try starts with them. */
const typedToFinish = new Map<string, string>();

async function mergeAgentNow(): Promise<void> {
    const agent = selectedAgent();
    if (!agent || !Agents.canFinish(agent)) return;
    const wording = mergeWordingOf(agent);
    if (!wording) return;
    // What the user reviewed: the files the diff shows, or else those there as they click. Taken
    // now, so changes made while the dialog is open aren't merged.
    const shown = agentState.diffFor === agent.id ? agentState.diffFingerprint : null;
    // Everything is merged, also what the Changes view hides: say so.
    const { hidden } = shownFiles(diffsShown() ?? [], agent.id);
    const reviewed = shown || (await call<AgentDiff>('agent_diff', { id: agent.id })).fingerprint;
    const key = `merge:${agent.id}`;
    const typed = typedToFinish.get(key);
    const written = typed === undefined ? writeCommitMessage(agent, false) : Promise.resolve(typed);
    const result = await showDialog({
        title: wording.title,
        body: `<p class="dialog-text">Commits everything on <code>${escapeHtml(agent.branch)}</code>, merges it into ${escapeHtml(wording.into)} (<code>${escapeHtml(agent.base_branch)}</code>)${wording.pushes ? ', pushes that' : ''}, and removes the worktree.</p>${hidden ? `<p class="dialog-text dialog-note">Including ${escapeHtml(hiddenLabel(hidden))} in the Changes view.</p>` : ''}`,
        input: { value: '', placeholder: 'Commit message', waiting: 'Writing the commit message from the changes…', multiline: true },
        filling: written,
        actions: [
            { label: 'Cancel', value: null },
            { label: wording.button, value: 'merge', className: 'button-primary' },
        ],
    });
    if (!result) return;

    showRowBusy('finish', 'Merging…');
    try {
        const message = result.value?.trim() || (await written);
        toast(await call<string>('merge_agent', { id: agent.id, message, reviewed }));
        typedToFinish.delete(key);
    } catch {
        keepTyped(key, result.value, await written);
        renderSidePanel();
        // Refused as the files changed since: the next try is about how they are now.
        if (selectedAgent()?.id === agent.id) void loadDiff();
    }
}

/** Keep the comment written on a diff line, and close its box. */
function addDiffComment(agent: AgentView): void {
    const draft = agentState.commentDrafts[agent.id];
    if (!draft) return;
    const text = draft.text.trim();
    if (text) agentState.diffComments[agent.id] = [...(agentState.diffComments[agent.id] ?? []), { path: draft.path, line: draft.line, side: draft.side, code: draft.code, text }];
    delete agentState.commentDrafts[agent.id];
    renderDiff();
}

/** Send the comments on the diff as one follow-up, and go back to the conversation. */
function sendDiffComments(agent: AgentView): Promise<void> {
    return once(`comments:${agent.id}`, async () => {
        const comments = agentState.diffComments[agent.id] ?? [];
        if (!comments.length) return;
        await call('send_to_agent', { id: agent.id, text: Agents.commentsMessage(comments) });
        // Only the ones sent: a comment added meanwhile waits for the next Send.
        agentState.diffComments[agent.id] = (agentState.diffComments[agent.id] ?? []).filter((comment) => !comments.includes(comment));
        // Another task may have been opened while they were sent.
        if (agentState.selectedAgentId !== agent.id) return;
        agentState.view = 'chat';
        renderAgentMain();
    });
}

/** Put a message sent before in the message box, to change and send again. */
async function editAsNew(agent: AgentView, text: string): Promise<void> {
    // Its files stay with the message, so only the text can be lost.
    if (Agents.losesDraft($<HTMLTextAreaElement>('#agent-input')?.value, undefined, text)) {
        const result = await showDialog({
            title: 'Replace the message you’re writing?',
            body: '<p class="dialog-text">You have a message for this task that you haven’t sent. Editing this one replaces its text.</p>',
            actions: [
                { label: 'Cancel', value: null },
                { label: 'Replace', value: 'replace', className: 'button-danger' },
            ],
        });
        if (!result) return;
    }
    const input = $<HTMLTextAreaElement>('#agent-input');
    if (!input || agentState.selectedAgentId !== agent.id) return;
    input.value = text;
    input.dispatchEvent(new Event('input', { bubbles: true }));
    typeIn('#agent-input');
}

/** Open the new-task composer with an agent's task, to change and start again. */
async function runAgain(agent: AgentView): Promise<void> {
    const draft = Agents.rerunDraft(agent, agentState.transcripts[agent.id]);
    const key = `new:${draft.projectId}`;
    if (Agents.losesDraft(agentState.drafts[key], agentState.attachments[key], draft.text)) {
        const result = await showDialog({
            title: 'Replace the task you’re writing?',
            body: '<p class="dialog-text">You have a new task for this project that you haven’t started. Running this one again replaces its text and files.</p>',
            actions: [
                { label: 'Cancel', value: null },
                { label: 'Replace', value: 'replace', className: 'button-danger' },
            ],
        });
        if (!result) return;
    }
    agentState.newTaskProjectId = draft.projectId;
    agentState.drafts[key] = draft.text;
    delete agentState.attachments[key];
    agentState.modelChoice = draft.choice ? Settings.choiceValue(draft.choice) : null;
    agentState.effortChoice = draft.effort;
    agentState.permissionChoice = draft.permission;
    agentState.baseChoice = draft.base;
    agentState.onBaseChoice = false;
    agentState.afterChoice = null;
    agentState.stackChoice = null;
    agentState.leadChoice = draft.lead;
    showNewTask(draft.projectId);
}

/** The composer's templates: put one in, or save what's typed as one. */
function openTemplates(button: HTMLElement | null): void {
    const input = $<HTMLTextAreaElement>('#new-agent-input');
    if (!button || !input) return;
    const box = button.getBoundingClientRect();
    const typed = input.value.trim();
    const use = (template: Template) => {
        input.value = Agents.insertTemplate(input.value, template.text);
        input.dispatchEvent(new Event('input', { bubbles: true }));
        input.focus();
    };
    ContextMenu.open(
        box.left,
        box.bottom + 4,
        Agents.templateMenu(agentState.templates, typed, use, () => void saveTemplate(typed).catch(() => {})),
    );
}

async function saveTemplate(text: string): Promise<void> {
    const result = await showDialog({
        title: 'Save as a template',
        body: '<p class="dialog-text">Start agents from it with Templates in the composer. A template with the same name is replaced; change or remove them in Settings.</p>',
        input: { value: '', placeholder: 'Name, like “Upgrade dependencies”' },
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Save template', value: 'save', className: 'button-primary' },
        ],
    });
    if (!result?.value?.trim()) return;
    takeTemplates(await call<Template[]>('save_template', { name: result.value, text }));
    toast('Template saved.');
}

/**
 * Start a new task from this one: as it is now, or from before the user message at `entry`, with
 * that message in its composer to change and send. This task stays as it is.
 */
async function forkAgent(agent: AgentView, entry: number | null): Promise<void> {
    const created = await call<AgentView>('fork_agent', { id: agent.id, entry });
    agentState.agents = Agents.upsertById(agentState.agents, created);
    if (entry !== null) agentState.drafts[created.id] = Agents.forkDraft(agentState.transcripts[agent.id], entry);
    await selectAgent(created.id);
    const input = $<HTMLTextAreaElement>('#agent-input');
    input?.focus();
    input?.setSelectionRange(input.value.length, input.value.length);
}

/** Put the agent's files back to how they were before one of the user's messages. */
async function restoreFiles(agent: AgentView, entry: number): Promise<void> {
    const result = await showDialog({
        title: 'Restore the files?',
        body: `<p class="dialog-text">The files and the branch go back to how they were before this message. Everything you and the agent changed since is undone, commits too. Files git ignores, like installed dependencies, stay as they are.</p><p class="dialog-text dialog-note">The conversation stays, and the agent hears about it with your next message.</p>`,
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Restore files', value: 'restore', className: 'button-danger' },
        ],
    });
    if (!result) return;
    await call('restore_checkpoint', { id: agent.id, entry });
    toast('Files restored.');
    if (selectedAgent()?.id === agent.id) void loadDiff();
}

/** Keep what the user made of the text `written` for them, for the next try at the action `key` of `typedToFinish`. */
function keepTyped(key: string, text: string | undefined, written: string): void {
    const typed = text?.trim();
    if (typed && typed !== written.trim()) typedToFinish.set(key, typed);
}

/** Which branch goes into which, over a dialog's text. */
function branchRouteHtml(branch: string, into: string): string {
    const name = (text: string) => `<code title="${escapeHtml(text)}">${escapeHtml(text)}</code>`;
    return `<div class="branch-route">${agentIcons.branch}${name(branch)}<span class="branch-into" role="img" aria-label="into">${agentIcons.send}</span>${name(into)}</div>`;
}

async function openPullRequestNow(): Promise<void> {
    const agent = selectedAgent();
    if (!agent || !Agents.canFinish(agent)) return;
    const pushing = !!agent.pull_request;
    // Everything is committed: there's no message to write, and nothing to ask.
    const onlyPush = pushing && branchOf(agent.id)?.to_commit === 0;
    const key = `${pushing ? 'push' : 'pull-request'}:${agent.id}`;
    const typed = onlyPush ? '' : typedToFinish.get(key);
    const written = typed === undefined ? writeCommitMessage(agent, !pushing) : Promise.resolve(typed);
    const result = onlyPush
        ? { value: '' }
        : await showDialog({
              title: pushing ? 'Commit & push to the pull request' : 'Open a pull request',
              body: pushing
                  ? `<p class="dialog-text">Commits everything on <code>${escapeHtml(agent.branch)}</code> and pushes it to the open pull request. The worktree stays.</p>`
                  : `${branchRouteHtml(agent.branch, agent.base_branch)}<p class="dialog-text">Commits and pushes everything first. The first line is the title.</p>`,
              input: {
                  value: '',
                  placeholder: pushing ? 'Commit message' : 'Title, then the description',
                  waiting: pushing ? 'Writing the commit message from the changes…' : 'Writing the title and description from the changes…',
                  multiline: true,
                  rows: pushing ? 4 : 7,
              },
              filling: written,
              actions: [
                  { label: 'Cancel', value: null },
                  { label: pushing ? 'Commit & push' : 'Open pull request', value: 'pull-request', className: 'button-primary' },
              ],
          });
    if (!result) return;

    showRowBusy('finish', pushing ? 'Pushing…' : 'Opening…');
    try {
        const message = result.value?.trim() || (await written);
        const url = await call<string>('open_pull_request', { id: agent.id, message });
        typedToFinish.delete(key);
        toast(pushing ? 'Pushed to the pull request' : 'Pull request opened');
        if (!pushing) call('open_url', { url }).catch(() => {});
    } catch {
        keepTyped(key, result.value, await written);
        renderSidePanel();
    }
}

function childNote(agent: AgentView): string {
    const children = agentState.agents.filter((candidate) => candidate.parent_id === agent.id);
    if (!children.length) return '';
    return `<p class="dialog-text dialog-note">Its ${children.length === 1 ? 'agent goes' : `${children.length} agents go`} with it: ${children.map((child) => escapeHtml(child.title)).join(', ')}.</p>`;
}

async function discardAgent(): Promise<void> {
    const agent = selectedAgent();
    if (agent) await withoutUnsaved(agent.id, discardAgentNow);
}

async function discardAgentNow(): Promise<void> {
    const agent = selectedAgent();
    if (!agent || agentState.removing.has(agent.id)) return;
    const result = await showDialog({
        title: agent.role === 'reviewer' ? 'Discard this review?' : 'Discard this agent?',
        body:
            agent.role === 'reviewer'
                ? '<p class="dialog-text">The reviewer stops and its review is deleted. The changes it reviewed stay.</p>'
                : `<p class="dialog-text">${Agents.discardNote(agent)}</p>${childNote(agent)}`,
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Discard', value: 'discard', className: 'button-danger' },
        ],
    });
    if (!result) return;
    await whileRemoving(Agents.goingWith(agentState.agents, agent.id), async () => {
        const warning = await call<string | null>('discard_agent', { id: agent.id });
        toast(warning ? `Agent discarded. ${warning}` : 'Agent discarded');
    });
}

/**
 * Show the tasks in `ids` as being discarded or deleted while `remove` runs: stopping an
 * agent, its teardown and removing its worktree can take a few seconds, and until then they
 * stay on screen. They come back as they were if it fails.
 */
async function whileRemoving(ids: string[], remove: () => Promise<void>): Promise<void> {
    const shown = () => {
        renderTaskList();
        const selected = agentState.selectedAgentId;
        if (!selected || !ids.includes(selected)) return;
        const archived = selectedArchived();
        const bar = $('#archived-bar');
        if (archived && bar) bar.innerHTML = archivedBarHtml(archived);
        renderStatusLine();
        renderSidePanel();
    };
    for (const id of ids) agentState.removing.add(id);
    shown();
    try {
        await remove();
    } finally {
        for (const id of ids) agentState.removing.delete(id);
        shown();
    }
}

async function archiveAgentNow(): Promise<void> {
    const agent = selectedAgent();
    if (!agent) return;
    const result = await showDialog({
        title: 'Archive this task?',
        body: `<p class="dialog-text">Stops the agent and its app, runs the teardown, and removes its worktree and database. Restore brings the task back: its branch <code>${escapeHtml(agent.branch)}</code>, uncommitted changes and conversation stay.</p>${childNote(agent)}`,
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Archive', value: 'archive', className: 'button-primary' },
        ],
    });
    if (!result) return;
    showRowBusy('finish', 'Archiving…');
    try {
        const warning = await call<string | null>('archive_agent', { id: agent.id });
        toast(warning ? `Archived. ${warning}` : 'Archived');
    } catch {
        renderSidePanel();
    }
}

async function restoreArchived(task: ArchivedTask | null): Promise<void> {
    if (!task) return;
    const restored = await call<AgentView>('restore_agent', { id: task.id });
    // Its worktree couldn't be made, and it was archived again before this answer came.
    if (!Archive.archivedAgain(agentState.archived, task)) {
        agentState.archived = Archive.without(agentState.archived, task.id);
        agentState.agents = Agents.upsertById(agentState.agents, restored);
    }
    await selectAgent(restored.id);
}

async function deleteArchived(task: ArchivedTask | null): Promise<void> {
    if (!task || agentState.removing.has(task.id)) return;
    const result = await showDialog({
        title: 'Delete this task?',
        body: `<p class="dialog-text">${Agents.deleteNote(task)}</p>`,
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Delete', value: 'delete', className: 'button-danger' },
        ],
    });
    if (!result) return;
    await whileRemoving([task.id], async () => {
        await call('discard_agent', { id: task.id });
        toast('Task deleted');
    });
}

async function reviewAgent(agent: AgentView): Promise<void> {
    const created = await call<AgentView>('review_agent', { id: agent.id });
    agentState.agents = Agents.upsertById(agentState.agents, created);
    await selectAgent(created.id);
}

// ---- Events -------------------------------------------------------------------------------

function handleAction(action: string, agent: AgentView | null): void {
    switch (action) {
        case 'add-project':
            openPalette('add');
            break;
        case 'new-project':
            agentState.openMenu = null;
            renderPickers();
            newProject().catch(() => {});
            break;
        case 'new-task':
            showNewTask();
            break;
        case 'side':
            if (agent) toggleSide(agent);
            break;
        case 'stop':
            if (agent) void stopAgent(agent.id, renderStatusLine);
            break;
        case 'merge':
            void mergeAgent();
            break;
        case 'pull-request':
            void openPullRequest();
            break;
        case 'commit':
            commitAgent(false).catch(() => {});
            break;
        case 'push':
            commitAgent(true).catch(() => {});
            break;
        case 'discard':
            discardAgent().catch(() => {});
            break;
        case 'bring-back':
            if (agent) bringBack(agent).catch(() => {});
            break;
        case 'archive':
            archiveAgent().catch(() => {});
            break;
        case 'restore':
            restoreArchived(selectedArchived()).catch(() => {});
            break;
        case 'delete-archived':
            deleteArchived(selectedArchived()).catch(() => {});
            break;
        case 'toggle-whitespace':
            if (!agent) break;
            toggleWhitespace(agent.id);
            renderDiff();
            drawFile(diffsShown());
            // The button was drawn again: the keyboard stays on it.
            $('[data-action="toggle-whitespace"]')?.focus();
            break;
        case 'refresh-diff':
            agentState.diff = null;
            agentState.diffFingerprint = null;
            agentState.diffError = null;
            renderDiff();
            void loadDiff();
            break;
        case 'preview':
            if (agent) void previewAgent(agent);
            break;
        case 'dev-logs':
            if (agent) openDevLogs(agent).catch(() => {});
            break;
        case 'dev-stop':
            if (agent) void call('stop_agent_dev_server', { id: agent.id });
            break;
        case 'dev-restart':
            if (agent)
                void call('stop_agent_dev_server', { id: agent.id })
                    .then(() => previewAgent(agent))
                    .catch(() => {});
            break;
        case 'project-settings':
            editProjectSettings(agent?.project_id ?? newTaskProject()?.id).catch(() => {});
            break;
        case 'project-env':
            editProjectEnv(agent?.project_id ?? newTaskProject()?.id).catch(() => {});
            break;
        case 'run-again':
            if (agent) void runAgain(agent);
            break;
        case 'fork':
            if (agent) forkAgent(agent, null).catch(() => {});
            break;
        case 'attach': {
            const form = $('#new-agent-composer') ?? $('#agent-composer');
            if (form) pickFiles(form);
            break;
        }
        case 'composer-more':
            openComposerMore(document.querySelector('[data-action="composer-more"]'));
            break;
        case 'start-right-away':
            agentState.afterChoice = null;
            renderPickers();
            break;
        case 'toggle-on-base':
            agentState.onBaseChoice = !agentState.onBaseChoice;
            renderPickers();
            break;
        case 'dismiss-pull-request':
            agentState.dismissedPullRequest = linkedPullRequest(newTaskProject())?.url ?? null;
            renderPickers();
            break;
        case 'unstack':
            agentState.stackChoice = null;
            renderPickers();
            break;
        case 'new-task-on-top':
            if (agent) newTaskOnTop(agent);
            break;
        case 'add-comment':
            if (agent) addDiffComment(agent);
            break;
        case 'cancel-comment':
            if (agent) delete agentState.commentDrafts[agent.id];
            renderDiff();
            break;
        case 'send-comments':
            if (agent) sendDiffComments(agent).catch(() => {});
            break;
        case 'dismiss-instruction':
            if (agent?.instruction_offer) dismissOffered(agent, agent.instruction_offer).catch(() => {});
            break;
        case 'raise-budget':
            if (agent) call('raise_budget', { id: agent.id, more: budgetStep(agent) }).catch(() => {});
            break;
        case 'continue':
            if (agent) call('continue_agent', { id: agent.id }).catch(() => {});
            break;
        case 'continue-all':
            continueAll().catch(() => {});
            break;
        case 'other-account': {
            const button = $('#status-line [data-action="other-account"]');
            if (agent && button) void openAccountMenu(button, agent, () => agentState.agents).catch(() => {});
            break;
        }
        case 'go-on-over-limit':
            call('go_on_over_limit').catch(() => {});
            break;
        case 'change-limit':
            openSettingsSection('agents');
            break;
        case 'cancel-limit-wait':
            if (agent) call('cancel_limit_wait', { id: agent.id }).catch(() => {});
            break;
        case 'start-now':
            if (agent) call('start_agent_now', { id: agent.id }).catch(() => {});
            break;
        case 'update-from-base':
            if (agent) void updateFromBase(agent);
            break;
        case 'ask-update':
            if (agent) askToUpdate(agent);
            break;
        case 'toggle-lead':
            agentState.leadChoice = !agentState.leadChoice;
            renderPickers();
            break;
        case 'review':
            if (agent) reviewAgent(agent).catch(() => {});
            break;
        case 'send-review':
            if (agent)
                call('send_review', { id: agent.id })
                    .then(() => selectAgent(agent.parent_id))
                    .catch(() => {});
            break;
        case 'title-menu':
            openTitleMenu(document.querySelector('[data-action="title-menu"]'));
            break;
        case 'toggle-terminal':
            if (!agent) break;
            agentState.terminalOpen = !besideShown(agent).terminal;
            if (agentState.terminalOpen && !agentState.terminalBelow) clearBeside(agent);
            localStorage.setItem('vixen.terminal', agentState.terminalOpen ? 'open' : 'closed');
            renderAgentMain();
            if (agentState.terminalOpen) focusTerminal(agent.id);
            else $<HTMLTextAreaElement>('#agent-input')?.focus();
            break;
        case 'toggle-browser':
            if (agent) showBrowser(agent, !besideShown(agent).browser);
            break;
        case 'toggle-panel':
            agentState.panelOpen = !agent || !besideShown(agent).panel;
            if (agentState.panelOpen) clearBeside(agent);
            localStorage.setItem('vixen.panel', agentState.panelOpen ? 'open' : 'closed');
            renderAgentMain();
            break;
    }
}

function bindAgentEvents(): void {
    need('#task-pane').addEventListener('click', (event) => {
        const card = closest(event, '[data-agent], [data-archived]');
        if (card) {
            void selectAgent(card.dataset.agent ?? card.dataset.archived);
            return;
        }
        const toggle = closest(event, '[data-toggle-group]');
        const key = toggle?.dataset.toggleGroup;
        if (key === 'working' || key === 'settled' || key === 'held' || key === 'archived' || key === 'projects') {
            // What it shows decides, not what was kept: the open task may hold a closed group open.
            const open = toggle?.getAttribute('aria-expanded') !== 'true';
            agentState.groupsOpen[key] = open;
            if (open) agentState.closedOverTask.delete(key);
            else agentState.closedOverTask.add(key);
            localStorage.setItem(`vixen.${key}`, open ? 'open' : 'closed');
            renderTaskList();
            return;
        }
        const settings = closest(event, '[data-project-settings]');
        if (settings) {
            editProjectSettings(settings.dataset.projectSettings).catch(() => {});
            return;
        }
        const project = closest(event, '[data-new-agent-in]');
        if (project) {
            showNewTask(project.dataset.newAgentIn);
            return;
        }
        const button = closest(event, 'button');
        if (button?.dataset.action) handleAction(button.dataset.action, selectedAgent());
    });

    const search = need<HTMLInputElement>('#task-search');
    search.addEventListener('input', () => {
        agentState.search = search.value;
        renderTaskList();
    });

    const main = need('#agent-main');

    // Scroll doesn't bubble, so it's caught on the way down; the wheel stops following at once,
    // before a reply's next words can pull the reader back.
    main.addEventListener(
        'scroll',
        (event) => {
            if (event.target instanceof HTMLElement && event.target.id === 'agent-body') noteScroll(event.target);
        },
        { capture: true, passive: true },
    );
    main.addEventListener(
        'wheel',
        (event) => {
            const body = $('#agent-body');
            if (event.deltaY < 0 && event.target instanceof Node && body?.contains(event.target) && body.scrollTop > 0) following.on = false;
        },
        { passive: true },
    );

    installFiles(main, {
        agentId: () => selectedAgent()?.id ?? null,
        diffs: diffsShown,
        redraw: renderAgentMain,
        canEdit: () => canEdit(selectedAgent()),
        changed: () => void loadDiff(),
    });
    main.addEventListener('click', (event) => {
        const parent = closest(event, '.crumb-link[data-agent], [data-open-agent]');
        if (parent) {
            void selectAgent(parent.dataset.agent ?? parent.dataset.openAgent);
            return;
        }
        const link = closest(event, 'a[data-href]');
        if (link) {
            event.preventDefault();
            void call('open_url', { url: link.dataset.href });
            return;
        }
        const remove = closest(event, '[data-remove-project]');
        if (remove) {
            event.stopPropagation();
            removeProject(remove.dataset.removeProject).catch(() => {});
            return;
        }
        const chip = closest(event, '[data-choose-project]');
        if (chip) {
            agentState.openMenu = null;
            agentState.projectQuery = '';
            showNewTask(chip.dataset.chooseProject);
            return;
        }

        const target = closest<HTMLButtonElement>(event, 'button');
        if (!target || target.disabled) return;
        const agent = selectedAgent();

        if (target.dataset.toLatest !== undefined) {
            const body = $('#agent-body');
            if (body) scrollToLatest(body);
            // The arrow goes away, and the keyboard's focus with it.
            $('#agent-input')?.focus();
            return;
        }
        if (target.dataset.copyEntry !== undefined) {
            copyMessage(target);
            return;
        }
        if (target.dataset.rateEntry !== undefined) {
            if (agent) rateReply(agent, Number(target.dataset.rateEntry), target.dataset.good === 'true').catch(() => {});
            return;
        }
        if (target.dataset.redoEntry !== undefined) {
            if (agent) redoReply(agent, Number(target.dataset.redoEntry)).catch(() => {});
            return;
        }

        if (target.dataset.agentProjectMenu) {
            agentState.projectQuery = '';
            toggleMenu('project');
            return;
        }
        if (target.dataset.agentBase !== undefined) {
            agentState.openMenu = null;
            agentState.projectQuery = '';
            const projectId = newTaskProject()?.id;
            const fallback = projectId ? agentState.branches[projectId]?.default : undefined;
            agentState.baseChoice = target.dataset.agentBase === fallback ? null : target.dataset.agentBase;
            agentState.onBaseChoice = false;
            renderPickers();
            $<HTMLTextAreaElement>('#new-agent-input')?.focus();
            return;
        }
        if (target.dataset.agentPermission !== undefined) {
            pickPermission(target.dataset.agentPermission).catch(() => {});
            return;
        }
        if (target.dataset.agentEffort !== undefined) {
            pickEffort(target.dataset.agentEffort).catch(() => {});
            return;
        }
        if (target.dataset.contextMenu) {
            toggleMenu('context');
            return;
        }
        if (target.dataset.summarize) {
            if (agent) summarizeChat(agent).catch(() => {});
            return;
        }
        if (target.dataset.accessMenu) {
            toggleMenu('access');
            return;
        }
        if (target.dataset.agentModelMenu) {
            toggleMenu('model');
            return;
        }
        if (target.dataset.modelRail !== undefined) {
            agentState.modelProvider = target.dataset.modelRail;
            agentState.modelQuery = '';
            const search = $<HTMLInputElement>('#model-search');
            if (search) search.value = '';
            refreshModelMenu();
            search?.focus();
            return;
        }
        if (target.dataset.agentModel !== undefined) {
            pickModel(target.dataset.agentModel).catch(() => {});
            return;
        }

        if (target.dataset.toggle) {
            if (agentState.expanded.has(target.dataset.toggle)) agentState.expanded.delete(target.dataset.toggle);
            else agentState.expanded.add(target.dataset.toggle);
            renderTranscript();
        }
        if (target.dataset.planMode && target.dataset.planRequest && agent) {
            planDraft(agent.id, target.dataset.planRequest).mode = target.dataset.planMode;
            renderTranscript();
            return;
        }
        if (target.dataset.planToggleEdit && agent) {
            const draft = planDraft(agent.id, target.dataset.planToggleEdit);
            const entry = (agentState.transcripts[agent.id] ?? []).find((item) => Agents.isPlan(item) && item.request_id === target.dataset.planToggleEdit);
            draft.edit = draft.edit === null ? Agents.planText(entry?.kind === 'permission' ? entry.input : undefined) : null;
            renderTranscript();
            const editor = $<HTMLTextAreaElement>(`[data-plan-edit="${CSS.escape(target.dataset.planToggleEdit)}"]`);
            autosize(editor);
            editor?.focus();
            return;
        }
        const answer = (requestId: string, send: () => Promise<unknown>) => answerOnce(`${agent?.id}:${requestId}`, send);
        if (target.dataset.planApprove && agent) {
            const requestId = target.dataset.planApprove;
            void answer(requestId, () => approvePlan(agent, requestId));
            return;
        }
        if (target.dataset.questionOption !== undefined && target.dataset.questionRequest && agent) {
            const requestId = target.dataset.questionRequest;
            const entry = (agentState.transcripts[agent.id] ?? []).find((item) => Agents.isQuestion(item) && item.request_id === requestId);
            if (entry?.kind !== 'permission') return;
            const draft = questionDraft(agent.id, requestId);
            draft.picked = Agents.togglePicked(Agents.questionOf(entry.input), draft.picked, target.dataset.questionOption);
            const label = target.dataset.questionOption;
            renderTranscript();
            // The option was drawn again: the keyboard stays on it.
            $(`[data-question-request="${CSS.escape(requestId)}"][data-question-option="${CSS.escape(label)}"]`)?.focus();
            return;
        }
        if (target.dataset.questionSend && agent) {
            const requestId = target.dataset.questionSend;
            void answer(requestId, () => sendAnswer(agent, requestId));
            return;
        }
        if (target.dataset.planRevise && agent) {
            const requestId = target.dataset.planRevise;
            void answer(requestId, () => revisePlan(agent, requestId));
            return;
        }
        if (target.dataset.permission && agent) {
            const requestId = target.dataset.permission;
            const allow = target.dataset.allow === 'true';
            void answer(requestId, () => call('answer_permission', { id: agent.id, requestId, allow }));
        }
        if (target.dataset.agentView && target.dataset.agentView !== agentState.view) {
            const { agentView } = target.dataset;
            agentState.view = agentView === 'changes' || agentView === 'compare' ? agentView : 'chat';
            renderAgentMain();
            if (agentState.view === 'changes') void loadDiff();
        }
        if (target.dataset.panelMenu && agent) openPanelMenu(target, agent);
        const action = agent && target.dataset.runAction && listedFor(agent).find((candidate) => candidate.id === target.dataset.runAction);
        if (action) runAction(agent, action);
        if (target.dataset.commentLine && agent) {
            const { commentPath: path = '', commentSide: side, commentCode: code = '' } = target.dataset;
            // Text already written for another line of this diff moves along rather than being lost.
            const text = agentState.commentDrafts[agent.id]?.text ?? '';
            agentState.commentDrafts[agent.id] = { agentId: agent.id, path, line: Number(target.dataset.commentLine), side: side === 'old' ? 'old' : 'new', code, text };
            renderDiff({ focusComment: true });
            return;
        }
        if (target.dataset.removeComment !== undefined && agent) {
            agentState.diffComments[agent.id] = (agentState.diffComments[agent.id] ?? []).filter((_, index) => index !== Number(target.dataset.removeComment));
            // The button that had the focus is gone: back to the comment being written, if any.
            renderDiff({ focusComment: true });
            return;
        }
        if (target.dataset.removeAttachment !== undefined) {
            const form = target.closest('form');
            const key = form ? composerKey(form) : undefined;
            if (form && key) {
                const attachments = agentState.attachments[key] ?? [];
                const removed = attachments[Number(target.dataset.removeAttachment)];
                if (removed) Attachments.remove(removed);
                agentState.attachments[key] = attachments.filter((attachment) => attachment !== removed);
                refreshAttachments(form);
            }
            return;
        }
        if (target.dataset.restore && agent) restoreFiles(agent, Number(target.dataset.restore)).catch(() => {});
        if (target.dataset.forkFrom && agent) forkAgent(agent, Number(target.dataset.forkFrom)).catch(() => {});
        if (target.dataset.openIn && agent) void call('open_agent_in', { id: agent.id, target: target.dataset.openIn });
        if (target.dataset.action) handleAction(target.dataset.action, agent);
    });

    main.addEventListener('change', (event) => {
        const agent = selectedAgent();
        if (!(event.target instanceof HTMLInputElement) || !agent) return;
        const { viewedPath, fingerprint = '' } = event.target.dataset;
        if (viewedPath !== undefined) setViewed(agent, viewedPath, event.target.checked ? fingerprint : null);
    });

    main.addEventListener('submit', (event) => {
        event.preventDefault();
        const form = event.target;
        if (!(form instanceof HTMLFormElement)) return;
        if (form.id === 'instruction-form') {
            const agent = selectedAgent();
            if (agent?.instruction_offer) saveOffered(agent, agent.instruction_offer).catch(() => {});
            return;
        }
        const box = form.querySelector<HTMLTextAreaElement>('#new-agent-input, #agent-input');
        // What's in the box is what's sent: words still on their way aren't.
        if (box) cancelDictation();
        if (box && runOwnCommand(box)) return;
        closeCommandMenu();
        if (form.id === 'new-agent-composer') {
            startAgent(form.dataset.project, $<HTMLTextAreaElement>('#new-agent-input')?.value ?? '').catch(() => {});
        }
        if (form.id === 'agent-composer') {
            sendToAgent($<HTMLTextAreaElement>('#agent-input')?.value ?? '').catch(() => {});
        }
    });

    main.addEventListener('keydown', (event) => {
        const target = event.target;
        // The terminal takes its own keys, Enter included.
        if (!(target instanceof HTMLElement) || target.closest('.terminal-panel')) return;
        if (target.id === 'comment-input' && event.key === 'Escape') {
            handleAction('cancel-comment', selectedAgent());
            return;
        }
        if (commandMenuKey(event)) return;
        if (target instanceof HTMLTextAreaElement && target.id === 'agent-input' && recallKey(event, target)) return;
        // Enter picks the first match; in the composer's form it would start the agent.
        if (target.id === 'project-search' && event.key === 'Enter') {
            event.preventDefault();
            $<HTMLElement>('#project-menu-list :is([data-choose-project], [data-agent-base])')?.click();
            return;
        }
        // ⇧Tab, unless the user changed it, switches Plan on or off in the message box.
        if ((target.id === 'new-agent-input' || target.id === 'agent-input') && Shortcuts.togglesPlan(event, currentShortcuts())) {
            event.preventDefault();
            const agent = selectedAgent();
            pickPermission(Agents.togglePlan(permissionOf(agent), defaultsOf(agent).permission)).catch(() => {});
            return;
        }
        // A plan or a file being edited takes Enter as a new line, whichever key sends.
        if (target.dataset.planEdit !== undefined || target.closest('.file-edit')) return;
        if (!(target instanceof HTMLTextAreaElement) || !sendsMessage(event)) return;
        event.preventDefault();
        if (target.dataset.planFeedback !== undefined) {
            const agent = selectedAgent();
            const requestId = target.dataset.planFeedback;
            if (agent) void answerOnce(`${agent.id}:${requestId}`, () => revisePlan(agent, requestId));
            return;
        }
        if (target.dataset.questionText !== undefined) {
            const agent = selectedAgent();
            const requestId = target.dataset.questionText;
            if (agent) void answerOnce(`${agent.id}:${requestId}`, () => sendAnswer(agent, requestId));
            return;
        }
        if (target.id === 'comment-input') handleAction('add-comment', selectedAgent());
        else closest<HTMLFormElement>(event, 'form')?.requestSubmit();
    });

    main.addEventListener('paste', (event) => {
        const form = closest(event, 'form.composer');
        const files = Attachments.pickedFrom(event.clipboardData);
        if (!form || !files.length) return;
        event.preventDefault();
        attachFiles(form, files).catch(() => {});
    });
    main.addEventListener('dragover', (event) => {
        if (closest(event, 'form.composer') && event.dataTransfer?.types.includes('Files')) event.preventDefault();
    });
    main.addEventListener('drop', (event) => {
        const form = closest(event, 'form.composer');
        if (!form) return;
        event.preventDefault();
        attachFiles(form, Attachments.pickedFrom(event.dataTransfer)).catch(() => {});
    });

    main.addEventListener('input', (event) => {
        if (event.target instanceof HTMLInputElement && event.target.id === 'project-search') {
            agentState.projectQuery = event.target.value;
            const list = $('#project-menu-list');
            if (list) list.innerHTML = projectMenuListHtml(newTaskProject());
            return;
        }
        if (event.target instanceof HTMLInputElement && event.target.id === 'instruction-text') {
            const agent = selectedAgent();
            if (agent?.instruction_offer) agentState.offerEdits[agent.id] = { entry: agent.instruction_offer.entry, text: event.target.value };
            return;
        }
        const target = event.target;
        // The file editor fills its panel, and keeps its own text.
        if (!(target instanceof HTMLTextAreaElement) || target.closest('.terminal-panel, .file-edit')) return;
        autosize(target);
        if (target.id === 'new-agent-input') showLinkedPullRequest();
        // A plan's own boxes keep their text with the plan, not as the message draft.
        const { planEdit, planFeedback } = target.dataset;
        if (planEdit !== undefined || planFeedback !== undefined) {
            const agent = selectedAgent();
            if (!agent) return;
            const draft = planDraft(agent.id, planEdit ?? planFeedback ?? '');
            if (planEdit !== undefined) draft.edit = target.value;
            else draft.feedback = target.value;
            return;
        }
        if (target.dataset.questionText !== undefined) {
            const agent = selectedAgent();
            if (!agent) return;
            const draft = questionDraft(agent.id, target.dataset.questionText);
            draft.text = target.value;
            const send = $<HTMLButtonElement>(`[data-question-send="${CSS.escape(target.dataset.questionText)}"]`);
            if (send) send.disabled = !Agents.hasAnswer(draft);
            return;
        }
        if (target.id === 'comment-input') {
            const draft = commentDraft();
            if (!draft) return;
            const hadText = !!draft.text.trim();
            draft.text = target.value;
            if (hadText !== !!draft.text.trim()) showUnsent(target);
            return;
        }
        // Only the composers hold a message: any other box keeps its text itself.
        const form = target.id === 'new-agent-input' || target.id === 'agent-input' ? closest(event, 'form.composer') : null;
        const key = form ? composerKey(form) : undefined;
        if (key) {
            // What the box held before this may have been put there, such as a recalled message or a template.
            const before = Corrections.follow(agentState.words[key], key.startsWith('new:') ? (agentState.drafts[key] ?? '') : messageShown(key), false);
            const typed = event instanceof InputEvent && Corrections.isTyping(event.inputType) && !target.dataset.pasting;
            agentState.words[key] = Corrections.follow(before, target.value, typed);
            agentState.recall = null;
            agentState.drafts[key] = target.value;
            updateCommandMenu(target, commandsFor());
        }
    });

    document.addEventListener('keydown', (event) => {
        // The sidebar is on every page, so these work from all of them.
        if (!need('#dialog').hidden || event.isComposing) return;
        // In the terminal, some keys are the terminal's own.
        const inTerminal = event.target instanceof Element && !!event.target.closest('.terminal-panel');
        // The project's own come first: only a default a later Vixen added can have the same keys.
        const own = need('#palette').hidden ? actionPressed(event, inTerminal) : null;
        const opened = selectedAgent();
        if (own && opened && !(agentState.openMenu === 'model' && Shortcuts.digitWithCommand(event) !== null)) {
            event.preventDefault();
            // Held down, it runs once.
            if (!event.repeat) runAction(opened, own);
            return;
        }
        const action = inTerminal ? Shortcuts.inTerminal(event, currentShortcuts()) : Shortcuts.actionFor(event, currentShortcuts());
        if (!action) return;
        if (action === 'clear-terminal') {
            const shown = selectedAgent();
            if (shown) clearTerminal(shown.id);
            event.preventDefault();
            return;
        }
        // The open model menu uses ⌘1–⌘9 for its models; the palette takes the keys while it's open.
        if (agentState.openMenu === 'model' && Shortcuts.digitWithCommand(event) !== null) return;
        if (!need('#palette').hidden && action !== 'palette') return;
        const agent = state.view === 'agents' ? selectedAgent() : null;
        switch (action) {
            case 'new-task':
                showNewTask(selectedAgent()?.project_id);
                break;
            case 'palette':
                if (need('#palette').hidden) openPalette();
                else closePalette();
                break;
            case 'terminal':
                if (!agent) return;
                handleAction('toggle-terminal', agent);
                break;
            case 'browser':
                if (!agent) return;
                handleAction('toggle-browser', agent);
                break;
            case 'agents':
            case 'mail':
            case 'services':
            case 'webhooks':
            case 'requests':
            case 'settings':
                setView(action);
                break;
            case 'next-task':
            case 'previous-task': {
                const ids = [...document.querySelectorAll<HTMLElement>('#task-list [data-agent], #task-groups [data-agent]')].map((card) => card.dataset.agent ?? '');
                const next = Shortcuts.stepTask(ids, state.view === 'agents' ? agentState.selectedAgentId : null, action === 'next-task' ? 1 : -1);
                if (!next) return;
                void selectAgent(next);
                break;
            }
            case 'stop':
                if (!agent?.running) return;
                handleAction('stop', agent);
                break;
            case 'focus-message': {
                setView('agents');
                const input = $<HTMLTextAreaElement>('#agent-input, #new-agent-input');
                if (!input) return;
                input.focus();
                input.setSelectionRange(input.value.length, input.value.length);
                break;
            }
            case 'dictate':
                // Held down, it switches once.
                if (!event.repeat && !toggleDictation()) return;
                break;
            case 'find-task':
                if (state.view === 'settings') {
                    focusSettingsSearch();
                    break;
                }
                // Mail, Webhooks and Requests have their own search on the same keys.
                if (state.view !== 'agents') return;
                need<HTMLInputElement>('#task-search').select();
                break;
            case 'find-in-task':
                if (state.view !== 'agents' || !agentState.selectedAgentId) return;
                findInConversation();
                break;
            case 'pin-task':
                if (!agent) return;
                togglePin(agent);
                break;
            case 'hold-task':
                if (!agent) return;
                if (!event.repeat) toggleHold(agent);
                break;
            case 'view-file':
                if (!agent || agentState.view !== 'changes') return;
                if (!event.repeat) markFileInSight();
                break;
            case 'shortcuts':
                showShortcuts();
                break;
        }
        event.preventDefault();
    });

    // The Settings page announces which models agents can use.
    window.addEventListener('vixen:look-changed', () => {
        // The message box is as tall as its text, which may have changed size.
        autosize($<HTMLTextAreaElement>('#agent-input'));
        autosize($<HTMLTextAreaElement>('#new-agent-input'));
        const { sideBySide, hideWhitespace, codeScale, toolCalls } = look();
        if (toolCalls !== shownToolCalls) {
            shownToolCalls = toolCalls;
            agentState.revealed.clear();
            renderTranscript();
        }
        const diffLook = JSON.stringify([sideBySide, hideWhitespace, codeScale]);
        if (diffLook === shownDiffLook) return;
        shownDiffLook = diffLook;
        renderDiff();
        drawFile(diffsShown());
    });
    window.addEventListener('vixen:providers-changed', (event) => {
        if (event instanceof CustomEvent) takeModelChoices(event.detail as ProvidersChanged);
    });
    document.addEventListener('click', (event) => {
        if (agentState.openMenu && event.target instanceof Node && event.target.isConnected && !closest(event, '.model-picker, .context-picker')) {
            agentState.openMenu = null;
            renderPickers();
        }
    });
    document.addEventListener('keydown', (event) => {
        if (event.key === 'Escape' && agentState.openMenu) {
            agentState.openMenu = null;
            renderPickers();
            $<HTMLTextAreaElement>('#new-agent-input, #agent-input')?.focus();
        } else if (event.key === 'Escape') escapeSide(event);
        // ⌘1–⌘9 pick from the open model menu's list.
        const digit = Shortcuts.digitWithCommand(event);
        if (agentState.openMenu === 'model' && digit !== null) {
            const value = modelAtKey(digit - 1);
            if (!value) return;
            event.preventDefault();
            pickModel(value).catch(() => {});
        }
    });
    document.addEventListener('input', (event) => {
        if (!(event.target instanceof HTMLInputElement) || event.target.id !== 'model-search') return;
        agentState.modelQuery = event.target.value;
        refreshModelMenu();
    });
    document.addEventListener('keydown', (event) => {
        // Enter in the model search picks the first model it lists.
        if (!(event.target instanceof HTMLInputElement) || event.target.id !== 'model-search' || event.key !== 'Enter') return;
        event.preventDefault();
        const value = modelAtKey(0);
        if (value) pickModel(value).catch(() => {});
    });

    window.addEventListener('focus', markSeenIfLooking);
    document.addEventListener('visibilitychange', () => {
        showStepTime();
        keepStepTimer();
    });

    // Keep the relative times in the task list fresh, and the day a snoozed task returns.
    setInterval(() => {
        renderTaskList();
        renderStatusLine();
    }, 60_000);
}

async function listenToAgents(): Promise<void> {
    // Whether a spending limit holds the task that shows may have changed.
    await listen<Spending>('spending-changed', ({ payload }) => {
        state.spending = payload;
        renderStatusLine();
    });
    await listen<AgentView>('agent-changed', ({ payload }) => {
        if (!isBusy(payload)) doneStopping(payload.id);
        if (sideChanged(payload)) {
            renderTaskList();
            // What it spends counts towards its task.
            if (payload.side_of === agentState.selectedAgentId) {
                renderSidePanel();
                renderStatusLine();
            }
            return;
        }
        const previous = agentState.agents.find((agent) => agent.id === payload.id);
        agentState.agents = Agents.upsertById(agentState.agents, payload);
        if (previous?.status !== payload.status) {
            noteActivity(payload.id, null, false);
            if (keptUnread === payload.id) keptUnread = null;
        } else if (previous.summarizing !== payload.summarizing) {
            noteActivity(payload.id, null, false);
            if (payload.id === agentState.selectedAgentId) renderStatusLine();
        }
        // Restored: it's back in the task list.
        if (agentState.archived.some((task) => task.id === payload.id)) {
            agentState.archived = Archive.without(agentState.archived, payload.id);
            if (payload.id === agentState.selectedAgentId) renderAgentMain();
        }
        renderTaskList();

        // What any agent changed can make or end an overlap with the one shown.
        const standingMoved =
            String(previous?.changed_files) !== String(payload.changed_files) ||
            previous?.behind !== payload.behind ||
            PullRequest.changed(previous, payload) ||
            Agents.mergeWhenReadyLabel(previous ?? payload) !== Agents.mergeWhenReadyLabel(payload);
        // Also for another task than the one shown: a worker is on hold with its lead, and says so.
        if (previous?.on_hold?.at !== payload.on_hold?.at || previous?.on_hold?.until !== payload.on_hold?.until) renderStatusLine();
        if (payload.id !== agentState.selectedAgentId) {
            if (standingMoved) renderSidePanel();
            return;
        }
        // The branch may be another one by now, also while the agent works: what was read before doesn't count.
        if (isBusy(payload) || previous?.status !== payload.status || previous.base_commit !== payload.base_commit) forgetBranch(payload.id);
        const branchMoved = !branchOf(payload.id) || standingMoved || previous?.pull_request !== payload.pull_request;
        if (branchMoved && Agents.canFinish(payload) && payload.role !== 'reviewer') void lookAtBranch(payload.id);
        if (standingMoved) renderSidePanel();
        // Vixen names the task once it has read the first message.
        if (previous && previous.title !== payload.title) {
            const title = $('.crumb-title');
            if (title) {
                title.textContent = payload.title;
                title.title = payload.title;
            }
        }
        const finished = previous && isBusy(previous) && !isBusy(payload);
        const contextSlot = $('#context-slot');
        const contextHtml = contextMeterHtml(payload);
        if (contextSlot && contextHtml !== contextMeterHtml(previous ?? null)) contextSlot.innerHTML = contextHtml;
        // The first reply settles which models can continue the conversation.
        // Approving a plan moves the agent on to another permission mode.
        if (
            previous?.runtime !== payload.runtime ||
            previous.permission_mode !== payload.permission_mode ||
            previous.effort !== payload.effort ||
            JSON.stringify(previous.choice) !== JSON.stringify(payload.choice)
        )
            renderPickers();
        // What it says also depends on limits, holds and spending; it draws only when it reads differently.
        renderStatusLine();
        renderInstructionOffer();
        if (previous?.budget_usd !== payload.budget_usd) renderSidePanel();
        if (
            !previous ||
            previous.status !== payload.status ||
            previous.running !== payload.running ||
            previous.base_commit !== payload.base_commit ||
            previous.dev_server !== payload.dev_server ||
            previous.app_url !== payload.app_url ||
            previous.app_needs_restart !== payload.app_needs_restart ||
            previous.pull_request !== payload.pull_request ||
            previous.pull_request_watch?.state !== payload.pull_request_watch?.state
        ) {
            renderSidePanel();
            // It may have made the files it names by now.
            if (finished || previous?.base_commit !== payload.base_commit) forgetMissingFiles(payload.id);
            renderTranscript();
            const input = $<HTMLTextAreaElement>('#agent-input');
            if (input) input.placeholder = isBusy(payload) ? 'Add to this task…' : 'Ask a follow-up…';
        } else if (JSON.stringify(previous.ratings) !== JSON.stringify(payload.ratings)) renderTranscript();
        // Set up, or updated from its base branch: the changes count from another commit.
        if (finished || (payload.base_commit && previous?.base_commit !== payload.base_commit)) void loadDiff();
        if (!previous?.base_commit && payload.base_commit) renderTerminalPanel(payload);
        markSeenIfLooking();
    });

    await listen<AgentEntry>('agent-entry', ({ payload }) => {
        for (const reported of reportedWhileLoading.get(payload.agent_id) ?? []) reported.push({ index: payload.index, entry: payload.entry });
        const entries = agentState.transcripts[payload.agent_id];
        if (!entries) {
            // The task list still says what an agent whose conversation isn't loaded is doing.
            noteActivity(payload.agent_id, payload.entry);
            return;
        }
        agentState.transcripts[payload.agent_id] = Agents.applyEntry(entries, payload.index, payload.entry);
        noteActivity(payload.agent_id, payload.entry);
        sideEntryCame(payload.agent_id);
        if (payload.agent_id === agentState.selectedAgentId) {
            renderTranscript();
            renderStatusLine();
            noteCompared(payload.entry);
            // Changes keeps up while the agent works, not only when its turn ends.
            if (Agents.mayChangeFiles(payload.entry) && selectedAgent()?.base_commit) {
                clearTimeout(diffRefresh);
                diffRefresh = setTimeout(() => void loadDiff(), 800);
            }
        }
    });

    await listen<DevServerLog>('dev-server-log', ({ payload }) => appendLog({ id: `agent:${payload.agent_id}`, line: payload.line }));

    await listen<ArchivedTask>('agent-archived', ({ payload }) => {
        agentState.agents = agentState.agents.filter((agent) => agent.id !== payload.id);
        agentState.archived = Archive.withArchived(agentState.archived, payload);
        // Opening it from the archive loads it again.
        if (agentState.selectedAgentId !== payload.id) forgetConversation(payload.id);
        // One archived with its lead isn't listed in the archive: the pane goes back to a new task, and
        // it isn't picked again by itself once its lead is restored.
        const shown = agentState.selectedAgentId === payload.id;
        if (shown && payload.with_its_task) {
            agentState.selectedAgentId = null;
            agentState.newTaskProjectId = payload.project_id;
            forgetConversation(payload.id);
        }
        // An archived task only has its conversation to show.
        if (shown) agentState.view = 'chat';
        if (shown) renderAgentMain();
        renderTaskList();
        void worktreeGone(payload.id);
    });

    await listen<AgentRemoved>('agent-removed', ({ payload }) => {
        sideRemoved(payload.id);
        const removed = agentState.agents.find((agent) => agent.id === payload.id) ?? agentState.archived.find((task) => task.id === payload.id);
        agentState.agents = agentState.agents.filter((agent) => agent.id !== payload.id);
        agentState.archived = Archive.without(agentState.archived, payload.id);
        forgetConversation(payload.id);
        agentState.viewed.delete(payload.id);
        if (agentState.selectedAgentId === payload.id) {
            agentState.selectedAgentId = null;
            agentState.newTaskProjectId = removed?.project_id ?? agentState.newTaskProjectId;
            renderAgentMain();
        }
        renderTaskList();
        void worktreeGone(payload.id);
    });
}

async function initAgents(): Promise<void> {
    bindAgentEvents();
    window.addEventListener('vixen:claude-accounts-changed', renderAccounts);
    await listenToAgents();
    const [projects, agents, templates, archived, spending] = await Promise.all([
        invoke<Project[]>('list_projects'),
        invoke<AgentView[]>('list_agents'),
        invoke<Template[]>('list_templates'),
        invoke<ArchivedTask[]>('list_archived'),
        invoke<Spending>('spending').catch(() => null),
    ]);
    state.spending ??= spending;
    agentState.projects = projects;
    agentState.archived = archived;
    agentState.templates = templates;
    agentState.agents = takeSides(agents);
    renderAgentsAll();

    // Open straight on whatever is waiting for you.
    const waiting = Agents.firstNeedingAttention(agentState.agents);
    if (waiting) await selectAgent(waiting.id);
}

// ---- Right-click menus ----------------------------------------------------------------------

const openInItems = (open: (target: string) => unknown, disabled = false): MenuEntry[] => [
    { label: Agents.openInLabel(chosenApps().editor, 'Editor'), icon: agentIcons.editor, disabled, run: () => open('editor') },
    { label: Agents.openInLabel(chosenApps().terminal, 'Terminal'), icon: agentIcons.terminal, disabled, run: () => open('terminal') },
    { label: 'Show in Finder', icon: agentIcons.folder, disabled, run: () => open('finder') },
];

/**
 * Select the agent first: committing, merging, discarding and the like act on the selected one.
 * If the user opened another task while this one loaded, nothing is done, rather than doing it there.
 */
async function withAgent(id: string, action: () => unknown): Promise<unknown> {
    if (agentState.selectedAgentId !== id) await selectAgent(id);
    if (agentState.selectedAgentId !== id) {
        const title = agentState.agents.find((agent) => agent.id === id)?.title ?? 'that task';
        toast(`Nothing was done to “${title}”, as you opened another task. Try again from its menu.`);
        return undefined;
    }
    return action();
}

/** How a task is listed: the same items on its card in the sidebar and on its title. Snooze opens its times `at` the same place. */
function listingItems(agent: AgentView, at: { x: number; y: number }): MenuEntry[] {
    const held = !!Hold.heldBy(agent, agentState.agents);
    const holdKeys = agent.id === agentState.selectedAgentId ? currentShortcuts()['hold-task'] : undefined;
    return [
        {
            label: agent.pinned ? 'Unpin' : 'Pin',
            icon: agentIcons.pin,
            shortcut: agent.id === agentState.selectedAgentId ? currentShortcuts()['pin-task'] : undefined,
            hidden: !!agent.parent_id,
            run: () => togglePin(agent),
        },
        { label: 'Bring Back', icon: agentIcons.undo, shortcut: holdKeys, hidden: !held, run: () => bringBack(agent) },
        { label: 'Put on Hold', icon: agentIcons.pause, shortcut: holdKeys, hidden: held || !!agent.parent_id, disabled: !canHoldNow(agent), run: () => holdAgent(agent, null) },
        { label: 'Snooze…', icon: agentIcons.clock, hidden: held || !!agent.parent_id, disabled: !canHoldNow(agent), run: () => ContextMenu.open(at.x, at.y, snoozeItems(agent)) },
        { label: 'Mark Unread', icon: agentIcons.mail, hidden: agent.unseen, disabled: agent.status !== 'idle' && agent.status !== 'failed', run: () => markUnread(agent) },
        { label: 'Rename…', icon: agentIcons.compose, run: () => renameAgent(agent) },
        { label: 'Regenerate Title', icon: agentIcons.refresh, disabled: once.has(retitleKey(agent.id)), run: () => regenerateTitle(agent) },
    ];
}

/** Under the open task's title, where its menu opens. */
function titleMenuPlace(): { x: number; y: number } {
    const box = need('.crumb-menu').getBoundingClientRect();
    return { x: box.left, y: box.bottom + 4 };
}

/** What the title of the open task offers, on a click and a right-click alike. */
function titleMenuEntries(): MenuEntry[] {
    const agent = selectedAgent();
    const archived = selectedArchived();
    const task = agent ?? archived;
    if (!task) return [];
    const project = projectOf(task);
    const scratch = Agents.isScratch(project);
    const entries = agentState.transcripts[task.id];
    const start: MenuEntry[] = [{ label: 'Find in Conversation…', icon: agentIcons.search, shortcut: currentShortcuts()['find-in-task'], run: findInConversation }];
    const copy: MenuEntry[] = [
        { label: 'Copy Branch Name', icon: agentIcons.copy, run: () => copyText(task.branch) },
        { label: 'Copy Worktree Path', icon: agentIcons.copy, hidden: !agent, disabled: !agent?.base_commit, run: () => copyText(task.worktree) },
        { label: 'Copy Conversation as Markdown', icon: agentIcons.copy, disabled: !entries?.length, run: () => copyText(Title.conversationMarkdown(task.title, entries ?? [])) },
    ];
    if (!agent) return ContextMenu.join([start, copy, archived && archivedItems(archived)]);
    return ContextMenu.join([
        [...start, { label: `New Agent on ${agent.base_branch}`, icon: agentIcons.plus, hidden: scratch || !!agent.parent_id, run: () => newTaskOnBase(agent) }],
        listingItems(agent, titleMenuPlace()),
        copy,
        [{ label: 'Project Settings…', icon: agentIcons.gear, hidden: scratch || !project, run: () => editProjectSettings(agent.project_id) }],
        [
            { label: 'Archive…', icon: agentIcons.archive, hidden: !!agent.parent_id, disabled: once.has(finishKey(agent.id)), run: () => withAgent(agent.id, archiveAgent) },
            { label: 'Discard…', icon: agentIcons.trash, danger: true, disabled: agentState.removing.has(agent.id), run: () => withAgent(agent.id, discardAgent) },
        ],
    ]);
}

function openTitleMenu(button: HTMLElement | null): void {
    if (!button) return;
    const { x, y } = titleMenuPlace();
    ContextMenu.open(x, y, titleMenuEntries());
}

ContextMenu.register('.crumb-menu', titleMenuEntries);

ContextMenu.register('.task-card[data-agent]', (card, event) => {
    const agent = agentState.agents.find((candidate) => candidate.id === card.dataset.agent);
    if (!agent) return [];
    const busy = agent.status === 'working' || agent.status === 'needs_you';
    const finish = canFinishNow(agent);
    const scratch = Agents.isScratch(projectOf(agent));
    return [
        { label: 'Open', icon: agentIcons.corner, hidden: agent.id === agentState.selectedAgentId, run: () => selectAgent(agent.id) },
        ContextMenu.SEPARATOR,
        ...listingItems(agent, { x: event.clientX, y: event.clientY }),
        ContextMenu.SEPARATOR,
        ...openInItems((target) => call('open_agent_in', { id: agent.id, target }), !agent.base_commit),
        { label: 'Open Pull Request', icon: agentIcons.pullRequest, hidden: !agent.pull_request, run: () => call('open_url', { url: agent.pull_request }) },
        ContextMenu.SEPARATOR,
        {
            label: 'Preview Beside Chat',
            icon: agentIcons.panel,
            hidden: !agent.env?.port,
            disabled: !agent.base_commit,
            run: () =>
                withAgent(agent.id, () => {
                    const opened = selectedAgent();
                    if (opened) showBrowser(opened, true);
                }),
        },
        {
            label: 'Preview in Your Browser',
            icon: agentIcons.globe,
            hidden: !agent.env?.port,
            disabled: !agent.base_commit,
            run: () => withAgent(agent.id, () => previewAgent(agent)),
        },
        ContextMenu.SEPARATOR,
        { label: 'Copy Branch Name', icon: agentIcons.copy, run: () => copyText(agent.branch) },
        { label: 'Copy Worktree Path', icon: agentIcons.copy, disabled: !agent.base_commit, run: () => copyText(agent.worktree) },
        ContextMenu.SEPARATOR,
        { label: 'Fork', icon: agentIcons.fork, hidden: agent.role === 'reviewer', disabled: !Agents.canFork(agent), run: () => forkAgent(agent, null).catch(() => {}) },
        { label: 'Stop', icon: agentIcons.stopSquare, hidden: !busy, disabled: isStopping(agent.id), run: () => stopAgent(agent.id, renderStatusLine) },
        {
            label: 'Review Changes',
            icon: agentIcons.review,
            hidden: agent.role === 'reviewer',
            disabled: !Agents.canReview(agent, agentState.agents),
            run: () => reviewAgent(agent).catch(() => {}),
        },
        {
            label: 'Send Review to Agent',
            icon: agentIcons.send,
            hidden: agent.role !== 'reviewer',
            disabled: !finish,
            run: () => call('send_review', { id: agent.id }).catch(() => {}),
        },
        { label: 'Commit', icon: agentIcons.check, hidden: agent.role === 'reviewer', disabled: !finish, run: () => withAgent(agent.id, () => commitAgent(false).catch(() => {})) },
        {
            label: 'Commit & Push',
            icon: agentIcons.send,
            hidden: agent.role === 'reviewer' || agent.role === 'worker' || scratch,
            disabled: !finish,
            run: () => withAgent(agent.id, () => commitAgent(true).catch(() => {})),
        },
        {
            label: `${mergeWordingOf(agent)?.menu ?? ''}…`,
            icon: agentIcons.merge,
            hidden: !mergeWordingOf(agent),
            disabled: !finish,
            run: () => withAgent(agent.id, mergeAgent),
        },
        {
            label: agent.pull_request ? 'Commit & Push to Pull Request…' : 'Commit, Push & Open Pull Request…',
            icon: agentIcons.pullRequest,
            hidden: agent.role === 'reviewer' || agent.role === 'worker' || scratch || (!agent.pull_request && branchOf(agent.id)?.pull_requests === false),
            disabled: !finish,
            run: () => withAgent(agent.id, openPullRequest),
        },
        ContextMenu.SEPARATOR,
        { label: 'Archive…', icon: agentIcons.archive, hidden: !!agent.parent_id, disabled: once.has(finishKey(agent.id)), run: () => withAgent(agent.id, archiveAgent) },
        { label: 'Discard…', icon: agentIcons.trash, danger: true, run: () => withAgent(agent.id, discardAgent) },
    ];
});

ContextMenu.register('.archived-card[data-archived]', (card) => {
    const task = agentState.archived.find((candidate) => candidate.id === card.dataset.archived);
    if (!task) return [];
    return [
        { label: 'Open', icon: agentIcons.corner, hidden: task.id === agentState.selectedAgentId, run: () => selectAgent(task.id) },
        { label: 'Copy Branch Name', icon: agentIcons.copy, run: () => copyText(task.branch) },
        ContextMenu.SEPARATOR,
        ...archivedItems(task),
    ];
});

/** What brings an archived task back, or takes it away for good. */
function archivedItems(task: ArchivedTask): MenuEntry[] {
    return [
        { label: 'Restore', icon: agentIcons.undo, disabled: !Archive.canRestore(task), run: () => restoreArchived(task) },
        { label: 'Delete…', icon: agentIcons.trash, danger: true, run: () => deleteArchived(task) },
    ];
}

/** What right-clicking a project offers, in the project menu and the sidebar alike. */
function projectMenuEntries(id: string | undefined): MenuEntry[] {
    const project = agentState.projects.find((candidate) => candidate.id === id);
    if (!project) return [];
    const hasAgents = agentState.agents.some((agent) => agent.project_id === project.id);
    const composing = agentState.selectedAgentId === null && newTaskProject()?.id === project.id;
    if (Agents.isScratch(project)) return [{ label: 'New Chat Without a Project', hidden: composing, run: () => showNewTask(project.id) }];
    return [
        { label: `New Agent in ${project.name}`, hidden: composing, run: () => showNewTask(project.id) },
        ContextMenu.SEPARATOR,
        ...openInItems((target) => call('open_project_in', { projectId: project.id, target })),
        { label: 'Copy Path', run: () => copyText(project.path) },
        { label: 'Rename…', icon: agentIcons.compose, run: () => renameProject(project.id).catch(() => {}) },
        { label: 'Project Settings…', icon: agentIcons.gear, run: () => editProjectSettings(project.id) },
        { label: 'Edit .env…', run: () => editProjectEnv(project.id).catch(() => {}) },
        { label: 'Code Map', run: () => void openCodeGraph(project.id, Agents.projectTitle(project.name)) },
        ContextMenu.SEPARATOR,
        { label: hasAgents ? 'Remove from Vixen (has agents)' : 'Remove from Vixen…', danger: true, disabled: hasAgents, run: () => removeProject(project.id) },
    ];
}

ContextMenu.register('[data-choose-project]', (chip) => projectMenuEntries(chip.dataset.chooseProject));
ContextMenu.register('[data-sidebar-project]', (row) => projectMenuEntries(row.dataset.sidebarProject));

/** The transcript entry a chat message shows. */
function entryOf(block: HTMLElement): Entry | null {
    return shownEntry(Number(block.dataset.entry));
}

/** An entry of the conversation on screen, an archived task's too. */
function shownEntry(index: number): Entry | null {
    const id = agentState.selectedAgentId;
    return (id ? agentState.transcripts[id]?.[index] : null) ?? null;
}

ContextMenu.register('.message-assistant pre', (pre) => [{ label: 'Copy Code', run: () => copyText(pre.innerText.replace(/\n$/, '')) }]);

ContextMenu.register('.message-assistant[data-entry]', (block) => {
    const entry = entryOf(block);
    if (entry?.kind !== 'assistant') return [];
    const agent = selectedAgent();
    const index = Number(block.dataset.entry);
    const entries = agent ? (agentState.transcripts[agent.id] ?? []) : [];
    const rateable = !!agent && Agents.endsTurn(entries, index, agent.status);
    const rating = agent ? Agents.ratingOf(agent, index) : null;
    return [
        { label: 'Copy Reply as Markdown', run: () => copyText(entry.text) },
        { label: rating === true ? 'Remove Good Rating' : 'Good Reply', hidden: !rateable, run: () => agent && rateReply(agent, index, true).catch(() => {}) },
        { label: rating === false ? 'Remove Bad Rating' : 'Bad Reply', hidden: !rateable, run: () => agent && rateReply(agent, index, false).catch(() => {}) },
        { label: 'Redo Reply', hidden: !Agents.redoOf(agent, entries, index), run: () => agent && redoReply(agent, index).catch(() => {}) },
    ];
});

ContextMenu.register('.message-user[data-entry]', (block) => {
    const entry = entryOf(block);
    const agent = selectedAgent();
    const index = Number(block.dataset.entry);
    if (entry?.kind !== 'user') return [];
    return [
        { label: 'Copy Message', run: () => copyText(entry.text) },
        { label: 'Fork From Here', hidden: !Agents.canForkFrom(agent, index), run: () => agent && forkAgent(agent, index).catch(() => {}) },
        {
            label: 'Edit as New Message',
            hidden: !$<HTMLTextAreaElement>('#agent-input'),
            run: () => agent && editAsNew(agent, entry.text),
        },
        {
            label: 'Save as Project Instruction…',
            hidden: !Corrections.canKeep(agent, entry, agent && projectOf(agent)),
            run: () => agent && keepFromMessage(agent, index).catch(() => {}),
        },
    ];
});

ContextMenu.register('.diff-file summary[data-path]', (summary) => {
    const agent = selectedAgent();
    const path = summary.dataset.path ?? '';
    const file = summary.parentElement;
    if (!(file instanceof HTMLDetailsElement)) return [];
    const edit = summary.querySelector<HTMLElement>('[data-edit-file]');
    const viewed = file.dataset.viewed === 'true';
    // Taken as the menu opens: the changes may be drawn again behind it.
    const fingerprint = file.querySelector<HTMLInputElement>('[data-viewed-path]')?.dataset.fingerprint ?? '';
    return [
        { label: 'Edit File', hidden: !edit, run: () => edit?.click() },
        { label: 'Copy Path', run: () => copyText(path) },
        { label: 'Copy Full Path', hidden: !agent, run: () => copyText(`${agent?.worktree ?? ''}/${path}`) },
        ContextMenu.SEPARATOR,
        {
            label: viewed ? 'Mark as Not Viewed' : 'Mark as Viewed',
            hidden: !agent,
            shortcut: currentShortcuts()['view-file'],
            run: () => agent && setViewed(agent, path, viewed ? null : fingerprint),
        },
        { label: file.open ? 'Collapse' : 'Expand', run: () => (file.open = !file.open) },
        {
            label: 'Collapse All Files',
            run: () => document.querySelectorAll<HTMLDetailsElement>('.diff-file').forEach((details) => (details.open = false)),
        },
    ];
});

ContextMenu.register('.side-panel .panel-row:has(.panel-branch)', () => {
    const agent = selectedAgent();
    return agent
        ? [
              { label: 'Copy Branch Name', icon: agentIcons.copy, run: () => copyText(agent.branch) },
              { label: `Copy Base Branch (${agent.base_branch})`, icon: agentIcons.copy, run: () => copyText(agent.base_branch) },
          ]
        : [];
});

export {
    addProjectAt,
    agentIcons,
    answerOnce,
    autosize,
    elementFrom,
    loadTranscript,
    markdownOf,
    continueAll,
    createProjectAt,
    editProjectApp,
    newProject,
    agentState,
    holdFromPalette,
    holdPaletteItems,
    projectBadgeHtml,
    toolInputHtml,
    initAgents,
    interruptedCount,
    renderSidePanel,
    selectAgent,
    selectedAgent as openAgent,
    openComposer,
    showEntry,
    showNewTask,
    takeProject,
    takeSavedProject,
};
