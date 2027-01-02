// What the rows of projects' own apps show, worked out without the DOM.
import type { ProjectApp } from './rust/ProjectApp.ts';

/** How an app stands, in a word and a colour. An app that runs without answering is in trouble. */
function appStatus(app: Pick<ProjectApp, 'state' | 'error'>): { label: string; tone: 'ok' | 'warning' | 'error' | 'off' } {
    if (app.state === 'running') return { label: 'Running', tone: 'ok' };
    if (app.state === 'starting') return app.error ? { label: 'Not answering', tone: 'error' } : { label: 'Starting…', tone: 'warning' };
    return app.error ? { label: 'Error', tone: 'error' } : { label: 'Stopped', tone: 'off' };
}

/** An address as people say it: `shop.test`. */
function shownAddress(url: string): string {
    return url.replace(/^https?:\/\//, '').replace(/\/$/, '');
}

/** What the log drawer calls an app's output: what its lines come in under. */
function logKey(projectId: string): string {
    return `agent:project:${projectId}`;
}

/** The project whose app something was recorded for, or null for a task's. */
function projectOf(owner: string): string | null {
    return owner.startsWith('project:') ? owner.slice('project:'.length) : null;
}

export { appStatus, logKey, projectOf, shownAddress };
