// The ⌘K palette's items and how typing narrows them: no DOM here.

import type { AgentView } from './rust/AgentView.ts';
import type { ArchivedTask } from './rust/ArchivedTask.ts';
import type { ConversationHit } from './rust/ConversationHit.ts';
import type { Folder } from './rust/Folder.ts';
import type { FoundProject } from './rust/FoundProject.ts';
import type { ProjectAction } from './rust/ProjectAction.ts';
import type { Project } from './rust/Project.ts';
import { keysOfAction } from './actions-logic.ts';
import { returnTime, snoozeChoices } from './hold-logic.ts';
import type { SettingRow } from './settings-search-logic.ts';
import type { Shortcuts } from './shortcuts-logic.ts';

/** What choosing an item does. */
export type Target =
    | {
          kind: 'action';
          action:
              | 'new-task'
              | 'continue-all'
              | 'add-project'
              | 'new-project'
              | 'mail'
              | 'webhooks'
              | 'requests'
              | 'services'
              | 'settings'
              | 'setup'
              | 'shortcuts'
              | 'usage-history';
      }
    | { kind: 'project'; id: string }
    | { kind: 'task'; id: string }
    | { kind: 'entry'; id: string; entry: number }
    | { kind: 'run-action'; id: string }
    /** Put the task on hold, until a time or without one, or bring it back. */
    | { kind: 'hold'; id: string; until: Date | null | 'back' }
    | { kind: 'code-map'; id: string; name: string }
    | { kind: 'setting'; row: SettingRow }
    | { kind: 'found'; path: string }
    | { kind: 'folder'; path: string; repository: boolean }
    | { kind: 'create'; path: string }
    | { kind: 'choose-folder' };

export type Item = { key: string; group: string; label: string; hint: string; shortcut: string; target: Target };

/** Tasks shown before anything is typed. */
const RECENT_TASKS = 6;
/** Items shown at most, so a long list stays quick to draw. */
const MOST = 50;

/** The actions, each with its shortcut as it is now. */
const actionsWith = (shortcuts: Shortcuts): Item[] => [
    { key: 'new-task', group: 'Actions', label: 'New task', hint: '', shortcut: shortcuts['new-task'], target: { kind: 'action', action: 'new-task' } },
    {
        key: 'add-project',
        group: 'Actions',
        label: 'Add project…',
        hint: 'From Claude Code’s history or a folder',
        shortcut: '',
        target: { kind: 'action', action: 'add-project' },
    },
    {
        key: 'new-project',
        group: 'Actions',
        label: 'New project…',
        hint: 'A new folder with git',
        shortcut: '',
        target: { kind: 'action', action: 'new-project' },
    },
    { key: 'mail', group: 'Actions', label: 'Open Mail', hint: '', shortcut: shortcuts.mail, target: { kind: 'action', action: 'mail' } },
    {
        key: 'webhooks',
        group: 'Actions',
        label: 'Open Webhooks',
        hint: 'Mollie, Stripe and other webhooks to your apps',
        shortcut: shortcuts.webhooks,
        target: { kind: 'action', action: 'webhooks' },
    },
    {
        key: 'requests',
        group: 'Actions',
        label: 'Open Requests',
        hint: 'Queries, logs and dumps of your tasks’ apps',
        shortcut: shortcuts.requests,
        target: { kind: 'action', action: 'requests' },
    },
    { key: 'services', group: 'Actions', label: 'Open Services', hint: '', shortcut: shortcuts.services, target: { kind: 'action', action: 'services' } },
    { key: 'settings', group: 'Actions', label: 'Open Settings', hint: '', shortcut: shortcuts.settings, target: { kind: 'action', action: 'settings' } },
    { key: 'setup', group: 'Actions', label: 'Open Setup', hint: 'Agents, projects and tools on this Mac', shortcut: '', target: { kind: 'action', action: 'setup' } },
    {
        key: 'usage-history',
        group: 'Actions',
        label: 'Usage history',
        hint: 'Spending by day, project, model and task',
        shortcut: '',
        target: { kind: 'action', action: 'usage-history' },
    },
    { key: 'shortcuts', group: 'Actions', label: 'Keyboard shortcuts', hint: '', shortcut: shortcuts.shortcuts, target: { kind: 'action', action: 'shortcuts' } },
];

/**
 * How well `text` matches `query`: every word of the query must be in the text. Higher is
 * better; 0 is no match. A match at the start of the text, then at the start of a word, wins.
 */
function score(text: string, query: string): number {
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    if (!words.length) return 1;
    const haystack = text.toLowerCase();
    let total = 0;
    for (const word of words) {
        const at = haystack.indexOf(word);
        if (at < 0) return 0;
        total += at === 0 ? 3 : /[\s/·._-]/.test(haystack[at - 1] ?? '') ? 2 : 1;
    }
    return total;
}

/** The items whose label and hint match `query`, best first, keeping their order otherwise. */
function narrow(items: Item[], query: string): Item[] {
    return items
        .map((item, index) => ({ item, index, score: Math.max(score(item.label, query) * 2, score(`${item.label} ${item.hint}`, query)) }))
        .filter((entry) => entry.score > 0)
        .sort((a, b) => b.score - a.score || a.index - b.index)
        .map((entry) => entry.item)
        .slice(0, MOST);
}

/** Who said what a search found, or what the agent used: "You", "Agent", or a tool's name. */
function speaker(who: string): string {
    if (who === 'user') return 'You';
    if (who === 'assistant') return 'Agent';
    return who;
}

/** A message's snippet without the marks its writer styled it with, which only get in the way on one line. */
function plainSnippet(snippet: string): string {
    return snippet.replaceAll(/\*\*|`/g, '');
}

/** What the keys at the foot of the palette do now; nothing to pick leaves only closing it. */
function keyHints(mode: 'main' | 'add', item: Item | undefined, query: string): { key: string; does: string }[] {
    const hints: { key: string; does: string }[] = [];
    if (item) {
        const kind = item.target.kind;
        const does =
            kind === 'run-action'
                ? 'Run'
                : kind === 'hold'
                  ? 'Do it'
                  : kind === 'create'
                    ? 'Create'
                    : kind === 'found' || (kind === 'folder' && item.target.repository)
                      ? 'Add'
                      : 'Open';
        hints.push({ key: '↑↓', does: 'Move' }, { key: '↵', does });
        if (kind === 'folder') hints.push({ key: '⇥', does: 'Complete' });
    }
    if (mode === 'add' && !query) hints.push({ key: '⌫', does: 'Back' });
    return [...hints, { key: 'esc', does: 'Close' }];
}

/** Putting the open task on hold, snoozing it, or bringing it back; nothing while it's busy. */
function holdItems(id: string, held: boolean, canHold: boolean, shortcut: string, now = new Date()): Item[] {
    const item = (key: string, label: string, hint: string, keys: string, until: Date | null | 'back'): Item => ({
        key: `hold:${key}`,
        group: 'This task',
        label,
        hint,
        shortcut: keys,
        target: { kind: 'hold', id, until },
    });
    if (held) return [item('back', 'Bring back', '', shortcut, 'back')];
    if (!canHold) return [];
    const snoozes = snoozeChoices(now).map(({ label, until }) => item(label, `Snooze: ${label.toLowerCase().replace('monday', 'Monday')}`, returnTime(until, now), '', until));
    return [item('on', 'Put on hold', 'Until you bring it back', shortcut, null), ...snoozes];
}

/**
 * What ⌘K offers: the project's actions for the open task, what `taskItems` do with it, Vixen's own, a new task in each
 * project, and the tasks themselves. Archived tasks, and the places in conversations that
 * mention the query, only show for a search. So do `settings`, the few that match it: they come
 * last, and always fit. `continueItems` continue what was interrupted when Vixen closed.
 */
function mainItems(
    shortcuts: Shortcuts,
    projects: Project[],
    agents: AgentView[],
    query: string,
    archived: ArchivedTask[] = [],
    hits: ConversationHit[] = [],
    ownActions: ProjectAction[] = [],
    settings: Item[] = [],
    taskItems: Item[] = [],
    continueItems: Item[] = [],
): Item[] {
    const actions = actionsWith(shortcuts);
    // After New task, which stays what Enter does.
    actions.splice(1, 0, ...continueItems);
    const ownItems = ownActions.map((action): Item => ({
        key: `run:${action.id}`,
        group: 'Run in this task',
        label: action.name,
        hint: action.command,
        shortcut: keysOfAction(action),
        target: { kind: 'run-action', id: action.id },
    }));
    const projectName = (id: string) => projects.find((project) => project.id === id)?.name ?? '';
    const projectItems: Item[] = projects.map((project) => ({
        key: `project:${project.id}`,
        group: 'Projects',
        label: project.scratch ? 'New chat without a project' : `New task in ${project.name}`,
        hint: project.scratch ? 'Ask anything' : project.base_branch,
        shortcut: '',
        target: { kind: 'project', id: project.id },
    }));
    const newest = [...agents].sort((a, b) => b.created_at.localeCompare(a.created_at));
    const tasks: Item[] = newest.map((agent) => ({
        key: `task:${agent.id}`,
        group: 'Tasks',
        label: agent.title || 'Untitled task',
        hint: projectName(agent.project_id),
        shortcut: '',
        target: { kind: 'task', id: agent.id },
    }));
    if (!query.trim()) return [...ownItems, ...actions, ...taskItems, ...projectItems, ...tasks.slice(0, RECENT_TASKS)];
    const codeMapItems: Item[] = projects.map((project) => ({
        key: `code-map:${project.id}`,
        group: 'Projects',
        label: `Code map of ${project.name}`,
        hint: 'Its files and imports as a graph',
        shortcut: '',
        target: { kind: 'code-map', id: project.id, name: project.name },
    }));
    const archivedItems: Item[] = archived.map((task) => ({
        key: `task:${task.id}`,
        group: 'Archived',
        label: task.title || 'Untitled task',
        hint: `${projectName(task.project_id)} · ${task.branch}`,
        shortcut: '',
        target: { kind: 'task', id: task.id },
    }));
    const titleOf = (id: string) => [...agents, ...archived].find((task) => task.id === id)?.title;
    const hitItems: Item[] = hits.flatMap((hit) => {
        const title = titleOf(hit.id);
        if (title === undefined) return [];
        return [
            {
                key: `entry:${hit.id}:${hit.entry}`,
                group: 'In conversations',
                label: title || 'Untitled task',
                hint: `${speaker(hit.who)}: ${plainSnippet(hit.snippet)}`,
                shortcut: '',
                target: { kind: 'entry', id: hit.id, entry: hit.entry },
            },
        ];
    });
    // Grouped as they are, each group narrowed and ordered by how well it matches. The places in
    // conversations were found by every word already, so they keep their order: newest task first.
    return [
        ...narrow(ownItems, query),
        ...narrow(taskItems, query),
        ...narrow(actions, query),
        ...narrow([...projectItems, ...codeMapItems], query),
        ...narrow(tasks, query),
        ...narrow(archivedItems, query),
        ...hitItems,
    ]
        .slice(0, MOST - settings.length)
        .concat(settings);
}

/** A typed path rather than a name: it starts at the top or at home. */
function isPath(query: string): boolean {
    return query.startsWith('/') || query.startsWith('~');
}

/** `~/code/sh` is the folder `~/code/` and the start of a name, `sh`. */
function splitPath(query: string): { dir: string; prefix: string } {
    if (query === '~') return { dir: '~/', prefix: '' };
    const slash = query.lastIndexOf('/');
    return { dir: query.slice(0, slash + 1), prefix: query.slice(slash + 1) };
}

/**
 * What Add project offers: while a path is typed, the folders in it, or a new project of the
 * typed name when none match; otherwise the projects Claude Code worked in that match, and
 * the macOS folder picker.
 */
function addItems(found: FoundProject[], query: string, folders: Folder[]): Item[] {
    const choose: Item = { key: 'choose', group: '', label: 'Choose a folder…', hint: 'In Finder', shortcut: '', target: { kind: 'choose-folder' } };
    if (isPath(query)) {
        const folderItems = folders.map((folder): Item => ({
            key: `folder:${folder.path}`,
            group: 'Folders',
            label: folder.name,
            hint: folder.repository ? 'git' : '',
            shortcut: '',
            target: { kind: 'folder', path: folder.path, repository: folder.repository },
        }));
        // Only when no folder starts with the typed name, so it doesn't crowd the folders.
        const { prefix } = splitPath(query);
        const create: Item[] =
            prefix && folders.length === 0
                ? [
                      {
                          key: `create:${query}`,
                          group: 'New project',
                          label: `Create “${prefix}”`,
                          hint: 'A new folder with git',
                          shortcut: '',
                          target: { kind: 'create', path: query },
                      },
                  ]
                : [];
        return [...folderItems.slice(0, MOST), ...create, choose];
    }
    const foundItems = found.map((project): Item => ({
        key: `found:${project.path}`,
        group: 'Worked in with Claude Code',
        label: project.name,
        hint: project.remote || project.path.replace(/^\/Users\/[^/]+(?=\/|$)/, '~'),
        shortcut: '',
        target: { kind: 'found', path: project.path },
    }));
    return [...(query.trim() ? narrow(foundItems, query) : foundItems.slice(0, MOST)), choose];
}

/** The next item to highlight, moving `step` from `index`, wrapping around. */
function move(index: number, step: number, count: number): number {
    if (!count) return 0;
    return (((index + step) % count) + count) % count;
}

export const Palette = { addItems, holdItems, isPath, keyHints, mainItems, move, narrow, score, speaker, splitPath };
