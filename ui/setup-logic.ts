// What the setup page says, from what Vixen found on this Mac: no DOM here.

import type { ClaudeCodeStatus } from './rust/ClaudeCodeStatus.ts';
import type { FoundKey } from './rust/FoundKey.ts';
import type { Kind } from './rust/Kind.ts';
import type { Provider } from './rust/Provider.ts';
import type { SetupView } from './rust/SetupView.ts';

export type Tone = 'ready' | 'missing' | 'optional';

/** One row of the page: a mark, a name, a line under it, and maybe a button. */
export type Row = {
    id: string;
    name: string;
    tone: Tone;
    /** The line under the name: "Ready", "Not signed in". */
    status: string;
    /** After the status, quieter: "Claude Team plan", "2.39.5". */
    detail: string;
    /** What the button does, and what it says; none when there's nothing to do. */
    action: { id: string; label: string; primary: boolean } | null;
};

/** Claude Code: ready, or what to do to make it so. */
function claudeRow(claude: ClaudeCodeStatus): Row {
    const base = { id: 'claude_code', name: 'Claude Code' };
    if (!claude.installed) {
        return { ...base, tone: 'missing', status: 'Not installed', detail: '', action: { id: 'sign-in', label: 'Install', primary: true } };
    }
    if (!claude.signed_in) {
        return { ...base, tone: 'missing', status: 'Not signed in', detail: claude.version, action: { id: 'sign-in', label: 'Sign in', primary: true } };
    }
    return { ...base, tone: 'ready', status: 'Ready', detail: [claude.plan, claude.version].filter(Boolean).join(' · '), action: null };
}

/** A provider that has what it needs to run agents: switched on, with a key if it takes one. */
function providerReady(provider: Provider, kinds: Kind[]): boolean {
    const kind = kinds.find((candidate) => candidate.id === provider.kind);
    if (!kind || kind.builtin || !provider.enabled) return false;
    return provider.key_hint !== '' || kind.auth === 'none' || kind.auth === 'optional_bearer';
}

/**
 * The agents rows: Claude Code, then each provider that's set up, then each key in the login
 * shell for a kind that has no provider yet, to set one up with.
 */
function agentRows(view: SetupView, providers: Provider[], kinds: Kind[]): Row[] {
    const rows = [claudeRow(view.claude)];
    for (const provider of providers) {
        if (!providerReady(provider, kinds)) continue;
        rows.push({ id: provider.id, name: provider.name, tone: 'ready', status: 'Ready', detail: provider.key_hint ? `API key …${provider.key_hint}` : '', action: null });
    }
    for (const key of keysToSetUp(view.keys, providers)) {
        const name = kinds.find((kind) => kind.id === key.kind)?.name ?? key.kind;
        rows.push({ id: key.kind, name, tone: 'optional', status: `Key found in ${key.variable}`, detail: '', action: { id: 'use-key', label: 'Set up', primary: false } });
    }
    return rows;
}

/** Keys in the login shell for a kind that has no provider yet. */
function keysToSetUp(keys: FoundKey[], providers: Provider[]): FoundKey[] {
    return keys.filter((key) => !providers.some((provider) => provider.kind === key.kind));
}

/** How many agents can run: Claude Code when signed in, and each provider that's ready. */
function readyCount(view: SetupView, providers: Provider[], kinds: Kind[]): number {
    return (view.claude.installed && view.claude.signed_in ? 1 : 0) + providers.filter((provider) => providerReady(provider, kinds)).length;
}

/** The page's heading, in two parts: the first is said louder. */
function headline(ready: number): [string, string] {
    if (ready === 0) return ['Almost there.', 'Sign in to Claude Code, or set up a provider.'];
    return ['You’re set.', ready === 1 ? '1 agent ready.' : `${ready} agents ready.`];
}

/** The tools rows: git, Homebrew, the GitHub CLI, the browser and the mail catcher. */
function toolRows(view: SetupView): Row[] {
    const tool = (id: string) => view.tools.find((candidate) => candidate.id === id);
    const git = tool('git');
    const brew = tool('brew');
    const gh = tool('gh');
    const ghSignedOut = gh?.detail.includes('not signed in') ?? false;
    const browser = view.browser;
    const rows: Row[] = [
        git?.found
            ? { id: 'git', name: 'git', tone: 'ready', status: 'Ready', detail: git.detail, action: null }
            : {
                  id: 'git',
                  name: 'git',
                  tone: 'missing',
                  status: 'Agents work in git worktrees. Install the Command Line Tools.',
                  detail: '',
                  action: { id: 'install-git', label: 'Install', primary: true },
              },
        brew?.found
            ? { id: 'brew', name: 'Homebrew', tone: 'ready', status: 'Ready', detail: brew.detail, action: null }
            : {
                  id: 'brew',
                  name: 'Homebrew',
                  tone: 'optional',
                  status: 'Services such as MySQL and Redis install with it.',
                  detail: '',
                  action: { id: 'get-brew', label: 'Get Homebrew', primary: false },
              },
        gh?.found && !ghSignedOut
            ? { id: 'gh', name: 'GitHub CLI', tone: 'ready', status: 'Ready', detail: gh.detail, action: null }
            : {
                  id: 'gh',
                  name: 'GitHub CLI',
                  tone: 'optional',
                  status: gh?.found ? 'Run gh auth login in a terminal to open pull requests from Vixen.' : 'Opens pull requests and reads their checks.',
                  detail: '',
                  action: gh?.found ? null : { id: 'get-gh', label: 'Get gh', primary: false },
              },
    ];
    if (browser.downloading !== null) {
        rows.push({ id: 'browser', name: 'Browser', tone: 'optional', status: `Downloading… ${browser.downloading}%`, detail: '', action: null });
    } else if (browser.version) {
        rows.push({ id: 'browser', name: 'Browser', tone: 'ready', status: 'Ready', detail: `Chrome ${browser.version}`, action: null });
    } else {
        rows.push({
            id: 'browser',
            name: 'Browser',
            tone: 'optional',
            status: browser.error ?? 'Agents try your app in headless Chrome, about 100 MB.',
            detail: '',
            action: { id: 'get-browser', label: 'Download', primary: false },
        });
    }
    rows.push(
        view.mail.running
            ? { id: 'mail', name: 'Mail catcher', tone: 'ready', status: 'Ready', detail: `Port ${view.mail.port}`, action: null }
            : {
                  id: 'mail',
                  name: 'Mail catcher',
                  tone: 'missing',
                  status: view.mail.error ?? 'Starting…',
                  detail: '',
                  action: view.mail.error ? { id: 'mail-settings', label: 'Change port', primary: false } : null,
              },
    );
    return rows;
}

/** One line under the heading: "3 agents · 2 projects · all tools ready". */
function summary(ready: number, projects: number, tools: Row[]): string {
    const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;
    const readyTools = tools.filter((tool) => tool.tone === 'ready').length;
    const toolsText = readyTools === tools.length ? 'all tools ready' : `${readyTools} of ${tools.length} tools ready`;
    return [count(ready, 'agent', 'agents'), count(projects, 'project', 'projects'), toolsText].join(' · ');
}

/** `/Users/someone/code/shop` as `~/code/shop`. */
function shortPath(path: string): string {
    return path.replace(/^\/Users\/[^/]+(?=\/|$)/, '~');
}

/** Where a found project is: its remote when it has one, else its folder. */
function projectWhere(project: { path: string; remote: string }): string {
    return project.remote || shortPath(project.path);
}

export const Setup = { agentRows, claudeRow, headline, keysToSetUp, projectWhere, providerReady, readyCount, shortPath, summary, toolRows };
