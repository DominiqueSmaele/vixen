// Project actions, the user's own commands per project: how a run reads, which one some keys
// start, and what the menus offer. No DOM here.

import type { ActionPrinted } from './rust/ActionPrinted.ts';
import type { ActionRun } from './rust/ActionRun.ts';
import type { ProjectAction } from './rust/ProjectAction.ts';
import type { Project } from './rust/Project.ts';
import { problemWith } from './shortcuts-logic.ts';

/** Whether a run is still going, or on its way to stop. */
export function isRunning(run: ActionRun | undefined): boolean {
    return run?.state === 'running' || run?.state === 'stopping';
}

/** The runs with `run` as the latest of its action. */
export function withRun(runs: ActionRun[], run: ActionRun): ActionRun[] {
    return [...runs.filter((other) => other.action_id !== run.action_id), run];
}

/** The actions a task lists: its project's, and ones removed from it that still run, so they can be stopped. */
export function listedActions(actions: ProjectAction[], runs: ActionRun[]): ProjectAction[] {
    const removed = runs.filter((run) => isRunning(run) && !actions.some((action) => action.id === run.action_id));
    return [...actions, ...removed.map((run) => ({ id: run.action_id, name: run.name, command: run.command, shortcut: '' }))];
}

/** How a run stands, in a word or two. */
export function runLabel(run: ActionRun): string {
    switch (run.state) {
        case 'running':
            return 'Running…';
        case 'stopping':
            return 'Stopping…';
        case 'succeeded':
            return 'Done';
        case 'failed':
            return 'Failed';
        case 'stopped':
            return 'Stopped';
    }
}

/** What to say of a run that ended while its output wasn't on screen; null when the user stopped it. */
export function endedNotice(run: ActionRun): string | null {
    if (run.state === 'succeeded') return `“${run.name}” is done.`;
    if (run.state !== 'failed') return null;
    return run.exit_code === null ? `“${run.name}” failed.` : `“${run.name}” failed with exit code ${run.exit_code}.`;
}

/** The keys an action has, or none when they can't work, as in a file edited by hand. */
export function keysOfAction(action: ProjectAction): string {
    return action.shortcut && !problemWith(action.shortcut, null) ? action.shortcut : '';
}

/** The action `keys` start; in the terminal only ones with ⌘, as every other key is the shell's. */
export function actionForKeys(actions: ProjectAction[], keys: string, inTerminal: boolean): ProjectAction | null {
    if (!keys || (inTerminal && !keys.includes('⌘'))) return null;
    return actions.find((action) => keysOfAction(action) === keys) ?? null;
}

/** The actions of any project that have `keys`, which an app shortcut can't also have. */
export function holdersOf(projects: Project[], keys: string): { project: Project; action: ProjectAction }[] {
    return projects.flatMap((project) => (project.settings.actions ?? []).filter((action) => keys !== '' && action.shortcut === keys).map((action) => ({ project, action })));
}

/**
 * The lines not shown yet, when `next` lines were shown so far: an event sent while the
 * output was being fetched may hold lines that came with it.
 */
export function unseenLines(next: number, printed: Pick<ActionPrinted, 'from' | 'lines'>): string[] {
    return printed.lines.slice(Math.max(0, next - printed.from));
}

/** The actions as typed in the settings, trimmed, without rows left empty. */
export function typedActions(rows: ProjectAction[]): ProjectAction[] {
    return rows.map((row) => ({ ...row, name: row.name.trim(), command: row.command.trim() })).filter((row) => row.name || row.command);
}
