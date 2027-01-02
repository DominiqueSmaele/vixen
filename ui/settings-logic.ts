// Pure helpers for the sidebar's footer and the Settings page: no DOM, no Tauri, so they can be tested without a browser.
import type { BrowserStatus } from './rust/BrowserStatus.ts';
import type { CleanUpPreview } from './rust/CleanUpPreview.ts';
import type { ClientStatus } from './rust/ClientStatus.ts';
import type { CliView } from './rust/CliView.ts';
import type { CodingToolView } from './rust/CodingToolView.ts';
import type { Events } from './rust/Events.ts';
import type { Kind } from './rust/Kind.ts';
import type { MailServerStatus } from './rust/MailServerStatus.ts';
import type { Model } from './rust/Model.ts';
import type { ModelChoice } from './rust/ModelChoice.ts';
import type { PhoneService } from './rust/PhoneService.ts';
import type { PhoneView } from './rust/PhoneView.ts';
import type { Preferences } from './rust/Preferences.ts';
import type { Provider } from './rust/Provider.ts';
import type { Relay } from './rust/Relay.ts';
import type { Runtime } from './rust/Runtime.ts';
import type { SearchService } from './rust/SearchService.ts';
import type { TaskSize } from './rust/TaskSize.ts';
import type { Project } from './rust/Project.ts';
import type { Usage } from './rust/Usage.ts';
import type { Spending } from './rust/Spending.ts';
import { formatCost } from './agents-logic.ts';
import { CUSTOM, parseAmount } from './spending-limit-logic.ts';
import type { Window } from './rust/Window.ts';

/** How worrying something is, for its colour. */
export type Tone = 'ok' | 'warning' | 'error';

/** One of the footer's usage meters. */
export type Meter = { id: string; label: string; percent: number; tone: Tone; resetText: string };

/** Versions of one model, for the provider's model list. */
export type ModelGroup = { base: string; label: string; versions: Model[] };

/** What Vixen knows of a provider's kind; an unknown kind has no API to run agents with. */
export type KindInfo = Partial<Omit<Kind, 'api'>> & Pick<Kind, 'id' | 'name' | 'auth'> & { api: Kind['api'] | null };

/** A model an agent can run on, in a choice menu. */
export type ChoiceOption = { value: string; label: string; model: string };

/**
 * A provider's models in a model menu: `kind` says which mark it gets, `builtin` that it's a
 * coding CLI signed in on its own, such as Claude Code.
 */
export type ChoiceGroup = { provider: string; kind: string; label: string; builtin: boolean; options: ChoiceOption[] };

const appearances = [
    { value: 'system', label: 'System' },
    { value: 'light', label: 'Light' },
    { value: 'dark', label: 'Dark' },
];

/** Where the built-in terminal opens in a task. */
const terminalPositions = [
    { value: 'side', label: 'Side' },
    { value: 'bottom', label: 'Bottom' },
];

/** How commit messages and pull requests are written. */
const writingStyles = [
    { value: 'repository', label: 'Repository’s style' },
    { value: 'conventional', label: 'Conventional Commits' },
    { value: 'own', label: 'Your instructions' },
];

/** The longest writing instructions Rust keeps, in characters. */
const MAX_WRITING_INSTRUCTIONS = 2000;

/** What the picked writing style does. */
function writingStyleHelp(style: string): string {
    if (style === 'conventional') return 'Titles such as “fix(cart): round totals”.';
    if (style === 'own') return 'As you describe below.';
    return 'Like the latest commits on the base branch.';
}

/** How pull requests merge on GitHub: what GitHub allows, or always the same way. */
const mergeMethods = [
    { value: 'automatic', label: 'Automatic' },
    { value: 'merge', label: 'Merge commit' },
    { value: 'squash', label: 'Squash' },
    { value: 'rebase', label: 'Rebase' },
];

/** The same for one project, which follows Settings unless it picks its own. */
const projectMergeMethods = [{ value: '', label: 'As in Settings' }, ...mergeMethods];

/** What the picked way to merge does. */
function mergeMethodHelp(method: string): string {
    if (method === 'automatic') return 'A merge commit, or else what GitHub allows.';
    return 'If GitHub refuses, Vixen stops and tells you.';
}

/** What a new task's branch is called with this prefix. */
function exampleBranch(prefix: string): string {
    return `${prefix}fix-login`;
}

/** The built-in provider: agents run with however Claude Code is signed in. */
const CLAUDE_CODE = 'claude_code';

const permissionModes = [
    { value: 'plan', label: 'Plan', help: 'Nothing changes until you approve a plan.' },
    { value: 'auto', label: 'Auto', help: 'Only risky actions ask first.' },
    { value: 'acceptEdits', label: 'Accept edits', help: 'Edits go through; commands ask first.' },
    { value: 'default', label: 'Ask first', help: 'Every edit and command asks first.' },
    { value: 'allowAll', label: 'Allow all', help: 'Nothing asks first. Never allow rules still apply.' },
];

const claudeCodeTools = [
    { value: 'own', label: 'Its own', help: 'Claude Code uses its own tools and rules.' },
    {
        value: 'vixen',
        label: 'Vixen’s',
        help: 'Claude Code uses Vixen’s tools.',
    },
];

/** The help line under the Claude Code tools choice. */
function claudeCodeToolsHelp(value: string | null | undefined): string {
    return claudeCodeTools.find((option) => option.value === value)?.help ?? claudeCodeTools[1].help;
}

const efforts = [
    { value: '', label: 'Default', help: 'The model decides how much to think.' },
    { value: 'low', label: 'Low', help: 'Least thinking. Fastest and cheapest.' },
    { value: 'medium', label: 'Medium', help: 'Balanced, for everyday tasks.' },
    { value: 'high', label: 'High', help: 'Thinks things through.' },
    { value: 'xhigh', label: 'Extra high', help: 'Thinks harder. Uses more of your limits.' },
    { value: 'max', label: 'Max', help: 'As much thinking as possible. Slowest.' },
];

const maxAgents = [{ value: '', label: 'No limit' }, ...['1', '2', '3', '4', '5', '6', '8', '10'].map((value) => ({ value, label: value }))];

/** A template's prompt in one short line. */
function templatePreview(text: string): string {
    const line = text.replace(/\s+/g, ' ').trim();
    return line.length > 90 ? `${line.slice(0, 89).trimEnd()}…` : line;
}

/** The amounts offered beside one of the user's own. */
const BUDGETS = ['1', '5', '20', '50'];

/** The most one agent may be given, in US dollars: `MAX_BUDGET` in src-tauri/src/config.rs. */
const MAX_BUDGET = 1000;

/** The spending limits a project can pick: only the fixed ones. */
const projectBudgets = [{ value: '', label: 'No limit' }, ...BUDGETS.map((value) => ({ value, label: `$${value}` }))];

/** The spending limits to pick from: the fixed ones, the user's own if they have one, and Custom…. */
function agentBudgets(current: string) {
    const amounts = current && !BUDGETS.includes(current) ? [...BUDGETS, current].toSorted((a, b) => Number(a) - Number(b)) : BUDGETS;
    return [{ value: '', label: 'No limit' }, ...amounts.map((value) => ({ value, label: `$${value}` })), { value: CUSTOM, label: 'Custom…' }];
}

/** The amount typed, as Vixen saves it, such as “7.50” for “$7,5”; null for one it can't take. */
function parseBudget(typed: string): string | null {
    const amount = parseAmount(typed);
    return amount !== null && Number(amount) <= MAX_BUDGET ? amount : null;
}

/** Why an amount wasn't taken. */
const BUDGET_PROBLEM = `Enter an amount from $0.01 to $${MAX_BUDGET}, such as 7.50.`;

/** How many review rounds may ask for changes, as `REVIEW_ROUNDS` in src-tauri/src/config.rs. */
const reviewRounds = ['1', '2', '3', '5', '10'].map((value) => ({ value, label: value }));

/** How many checks run at once, as `CHECKS_AT_ONCE` in src-tauri/src/config.rs. */
const checksAtOnce = ['1', '2', '3', '4', '6', '8'].map((value) => ({ value, label: value }));

/** How long a setup script or check may run, in minutes, as `SCRIPT_TIMEOUTS` in src-tauri/src/config.rs. */
const scriptTimeouts = [
    { value: '5', label: '5 minutes' },
    { value: '15', label: '15 minutes' },
    { value: '30', label: '30 minutes' },
    { value: '60', label: '1 hour' },
    { value: '120', label: '2 hours' },
];

/** What Vixen catches and keeps. */
export type Caught = 'mails' | 'webhooks';

/** How many caught mails or webhooks to keep, as `KEPT` in src-tauri/src/config.rs. */
const keptChoices = ['100', '250', '500', '1000', '2500'].map((value) => ({ value, label: Number(value).toLocaleString('en-US') }));

/** The question before keeping fewer deletes `count` caught mails or webhooks. */
function keepFewerQuestion(what: Caught, count: number, keep: string): { title: string; text: string; button: string } {
    const noun = count === 1 ? what.slice(0, -1) : what;
    const number = count.toLocaleString('en-US');
    return {
        title: `Delete ${number} ${noun}?`,
        text: `Vixen keeps the newest ${Number(keep).toLocaleString('en-US')} and deletes ${count === 1 ? 'the oldest one' : `the ${number} oldest`} now. This can’t be undone.`,
        button: `Delete ${number} ${noun[0].toUpperCase()}${noun.slice(1)}`,
    };
}

function agentBudgetHelp(value: string): string {
    return value ? `Stops at $${value} and asks to go on.` : 'No limit.';
}

const compactAt = ['100', '150', '200', '300', '400', '600', '800'].map((thousands) => ({ value: `${thousands}000`, label: `${thousands}k tokens` }));

const subagentModels = [
    { value: '', label: 'Agent decides' },
    { value: 'same', label: 'Same as the agent' },
];

function subagentModelHelp(value: string): string {
    return value === 'same' ? 'Subagents and workers use the agent’s model.' : 'The agent picks a model per subagent or worker.';
}

function maxAgentsHelp(value: string): string {
    return value ? 'The rest wait in a queue.' : 'Every task starts right away.';
}

/** Names as a sentence lists them: “A”, “A and B”, “A, B and C”. */
function listOf(names: string[]): string {
    return names.length < 2 ? (names[0] ?? '') : `${names.slice(0, -1).join(', ')} and ${names.at(-1)}`;
}

/**
 * What the “Use Vixen in your coding agents” row says: what the switch does while it's off,
 * where Vixen was added while it's on, and why Vixen left a file alone when it had to.
 */
function codingAgentsHelp(on: boolean, clients: ClientStatus[]): string {
    const refused = clients.find((client) => client.state === 'refused' && client.problem);
    if (refused?.problem) return refused.problem;
    if (!on) return 'Claude Code, Codex and Cursor get Vixen’s mail, services and browser.';
    const added = clients.filter((client) => client.state === 'added').map((client) => client.client);
    if (added.length) return `Added to ${listOf(added)}.`;
    return 'None of Claude Code, Codex or Cursor is installed.';
}

/** The web search menu: what the agent has of its own, then each service. Not “Off”: Claude searches without a service too. */
function webSearchOptions(services: SearchService[]) {
    return [{ value: '', label: 'Agent’s own' }, ...services.map((service) => ({ value: service.id, label: service.name }))];
}

/** What the web search row says, for the chosen service and whether it has a key. */
function webSearchHelp(chosen: string, services: SearchService[]): string {
    const service = services.find((candidate) => candidate.id === chosen);
    if (!service) return 'Claude Code searches by itself. Other models may need a service.';
    if (!service.key_hint) return `Paste your ${service.name} key. Until then, agents use their own search.`;
    return `Agents on Vixen’s tools search with ${service.name}.`;
}

/** Where notifications can also go: the phone apps Vixen sends through. */
const phoneServices = [
    { value: '', label: 'Off' },
    { value: 'ntfy', label: 'ntfy' },
    { value: 'pushover', label: 'Pushover' },
];

/** When the phone hears of agents. */
const phoneWhen = [
    { value: '', label: 'When you’re away' },
    { value: 'always', label: 'Always' },
];

/** How long the Mac goes unused before the user counts as away, in minutes. */
const phoneAwayAfter = ['1', '2', '5', '10', '15', '30'].map((minutes) => ({ value: minutes, label: minutes === '1' ? '1 minute' : `${minutes} minutes` }));

/** What being away means, with the time picked for it. */
function phoneAwayHelp(minutes: string): string {
    const picked = phoneAwayAfter.find((option) => option.value === minutes);
    return `Away means this Mac went unused for ${picked?.label ?? `${minutes} minutes`}.`;
}

/** What tasks notify about, each picked for the Mac and the phone apart. */
const notifyEvents: { event: keyof Events; label: string; help: string; words: string }[] = [
    { event: 'finished', label: 'Finished', help: 'Its turn ended, or it was merged.', words: 'done ready review notify' },
    { event: 'needs_permission', label: 'Needs permission', help: 'An agent asks before it goes on.', words: 'allow approve ask notify' },
    { event: 'plan_ready', label: 'Plan ready', help: 'A plan waits for your approval.', words: 'approve notify' },
    { event: 'stopped', label: 'Failed or stopped', help: 'Also at a limit, or when a check or merge fails.', words: 'error stuck notify' },
];

/** The preferences that hold a device's events. */
type EventsKey = 'mac_events' | 'phone_events';

/** The devices to pick events for: the phone only once a service is chosen for it. */
function notifyDevices(service: string): { key: EventsKey; label: string }[] {
    const mac = { key: 'mac_events' as const, label: 'Mac' };
    return service ? [mac, { key: 'phone_events', label: 'Phone' }] : [mac];
}

/** The preferences with one event switched on or off for one device; the same ones for an event or device there isn't. */
function withEvent<T extends Pick<Preferences, EventsKey>>(preferences: T, device: string | undefined, event: string | undefined, on: boolean): T {
    const key = notifyDevices('any').find((candidate) => candidate.key === device)?.key;
    const known = notifyEvents.find((candidate) => candidate.event === event)?.event;
    return key && known ? { ...preferences, [key]: { ...preferences[key], [known]: on } } : preferences;
}

/** The times quiet hours can start and end at: every half hour of the day. */
const quietTimes = Array.from({ length: 48 }, (_, at) => {
    const time = `${String(Math.floor(at / 2)).padStart(2, '0')}:${at % 2 ? '30' : '00'}`;
    return { value: time, label: time };
});

/** What the two times don't say by themselves. Written alike, they compare as text. */
function quietTimesHelp(from: string, to: string): string {
    if (from === to) return 'All day long.';
    return to < from ? 'Ends the next day.' : '';
}

/** Where the chosen service sends and why its last one failed; nothing for no service. */
function phoneServiceOf(view: PhoneView, service: string): PhoneService {
    if (service === 'ntfy') return view.ntfy;
    if (service === 'pushover') return view.pushover;
    return { hint: '', error: '' };
}

/** What the phone row says: how to set it up, where it sends, or why the last one didn't arrive. */
function phoneHelp(service: string, phone: PhoneService): string {
    if (!service) return 'Also notify about tasks on your phone with ntfy or Pushover.';
    if (phone.error) return `The last one didn’t arrive: ${phone.error}`;
    if (!phone.hint) return service === 'ntfy' ? 'Subscribe to a hard-to-guess topic in ntfy, then save it below.' : 'Save your user key and an app token from pushover.net below.';
    return `Sends to ${phone.hint}.`;
}

/** What the browser row says: downloading, failed, installed, or not there yet. */
function browserHelp(status: BrowserStatus): string {
    if (status.downloading !== null) return `Downloading… ${status.downloading}%`;
    if (status.error) return status.error;
    if (status.version) return `Headless Chrome ${status.version}.`;
    return 'Downloads headless Chrome (about 100 MB) on first use.';
}

/** The browser row's button: none while it downloads. */
function browserAction(status: BrowserStatus): { action: 'install' | 'remove'; label: string } | null {
    if (status.downloading !== null) return null;
    return status.version ? { action: 'remove', label: 'Remove' } : { action: 'install', label: 'Download' };
}

/** How hard an effort thinks, 0 (the model decides) to 5 (Max): how many of its bars fill. */
function effortLevel(value: string): number {
    return Math.max(
        efforts.findIndex((effort) => effort.value === value),
        0,
    );
}

function effortHelp(value: string): string {
    const help = efforts.find((effort) => effort.value === value)?.help ?? '';
    return help;
}

// ---- Claude plan usage -------------------------------------------------------

/** "2 h 14 min", "3 d 4 h", "12 min": how long until a window resets. */
function formatResetIn(seconds: number): string {
    const minutes = Math.max(1, Math.round(seconds / 60));
    if (minutes < 60) return `${minutes} min`;
    const hours = Math.floor(minutes / 60);
    if (hours < 24) return minutes % 60 ? `${hours} h ${minutes % 60} min` : `${hours} h`;
    const days = Math.floor(hours / 24);
    return hours % 24 ? `${days} d ${hours % 24} h` : `${days} d`;
}

/**
 * The session and weekly meters for the sidebar's footer. A window whose reset time has passed
 * starts again from zero. Returns [] until Claude Code has reported usage.
 */
function usageMeters(usage: Usage | null | undefined, nowSeconds: number): Meter[] {
    const windows: [id: string, label: string, window: Window | null | undefined][] = [
        ['session', 'Session', usage?.session],
        ['weekly', 'Week', usage?.weekly],
    ];
    return windows.flatMap(([id, label, window]) => {
        if (!window) return [];
        const reset = window.resets_at <= nowSeconds;
        const percent = reset ? 0 : Math.round(window.utilization * 100);
        const tone: Tone = reset ? 'ok' : window.status === 'rejected' || percent >= 90 ? 'error' : window.status === 'allowed_warning' || percent >= 75 ? 'warning' : 'ok';
        // Lowercase: it follows the meter's name, as in “This session · resets in 2 h”.
        const resetText = reset ? 'just reset' : `resets in ${formatResetIn(window.resets_at - nowSeconds)}`;
        return [{ id, label, percent, tone, resetText }];
    });
}

/**
 * What the footer's usage ring shows: how full the session is (or the only window
 * reported), in the most worrying tone of either window. Null without a report.
 */
function usageRing(meters: Pick<Meter, 'id' | 'percent' | 'tone'>[]): { percent: number; tone: Tone } | null {
    if (!meters.length) return null;
    const rank: Record<Tone, number> = { ok: 0, warning: 1, error: 2 };
    const tone = meters.map((item) => item.tone).reduce<Tone>((worst, tone) => (rank[tone] > rank[worst] ? tone : worst), 'ok');
    const shown = meters.find((item) => item.id === 'session') ?? meters[0];
    return { percent: shown.percent, tone };
}

/** The text for a count badge: nothing for zero, and 99+ when it gets silly. */
function badgeText(count: number | null | undefined): string {
    if (!count || count < 0) return '';
    return count > 99 ? '99+' : String(count);
}

/** How the mail catcher is doing, for the sidebar and the Settings page. */
function smtpStatus(smtp: MailServerStatus | null | undefined): { tone: 'ok' | 'error' | 'pending'; label: string; detail: string } {
    if (smtp?.running) return { tone: 'ok', label: `Catching mail on 127.0.0.1:${smtp.port}`, detail: '' };
    if (smtp?.error) return { tone: 'error', label: `Port ${smtp.port} isn't available`, detail: smtp.error };
    return { tone: 'pending', label: 'Starting the mail catcher…', detail: '' };
}

function soundLabel(sound: string): string {
    return sound ? sound : 'None';
}

function permissionHelp(mode: string): string {
    return permissionModes.find((option) => option.value === mode)?.help ?? '';
}

/** The languages to dictate in: the Mac's own first, and the saved one even while macOS hasn't named any. */
function dictationLanguages(languages: { id: string; name: string }[], saved: string): { value: string; label: string }[] {
    const known = languages.map(({ id, name }) => ({ value: id, label: name }));
    const missing = saved && !languages.some(({ id }) => id === saved) ? [{ value: saved, label: saved }] : [];
    return [{ value: '', label: 'The Mac’s language' }, ...missing, ...known];
}

/** A copy of the preferences with one value changed. */
function withPreference<T extends object>(preferences: T, key: string, value: unknown): T {
    if (!(key in preferences)) throw new Error(`Unknown preference: ${key}`);
    return { ...preferences, [key]: value };
}

/**
 * `now` once a save that would have turned `before` into `tried` failed: only what that save
 * changed goes back, and not where it was changed again since.
 */
function withoutChange<T extends object>(now: T, before: T, tried: T): T {
    const current = new Map<string, unknown>(Object.entries(now));
    const old = new Map<string, unknown>(Object.entries(before));
    const back = Object.entries(tried).filter(([key, value]) => value !== old.get(key) && current.get(key) === value);
    return { ...now, ...Object.fromEntries(back.map(([key]) => [key, old.get(key)])) };
}

/** A valid SMTP port, or null. Ports below 1024 need root on macOS. */
/** What a port field that holds no usable port says. */
const PORT_PROBLEM = 'Use a port between 1024 and 65535.';

function parsePort(value: string | null | undefined): number | null {
    const text = String(value ?? '').trim();
    if (!/^\d+$/.test(text)) return null;
    const port = Number(text);
    return port >= 1024 && port <= 65535 ? port : null;
}

// ---- Settings sub-navigation ------------------------------------------------

const sections = [
    { id: 'general', label: 'General' },
    { id: 'look', label: 'Appearance' },
    { id: 'agents', label: 'Agents' },
    { id: 'apps', label: 'Project apps' },
    { id: 'git', label: 'Git' },
    { id: 'schedules', label: 'Automations' },
    { id: 'providers', label: 'AI providers' },
    { id: 'tools', label: 'Tools' },
    { id: 'notifications', label: 'Notifications' },
    { id: 'mail', label: 'Mail' },
    { id: 'webhooks', label: 'Webhooks' },
    { id: 'storage', label: 'Storage' },
];

/** A known section, or the first one. */
function sectionOrDefault(id: string | null | undefined): string {
    return id && sections.some((section) => section.id === id) ? id : sections[0].id;
}

// ---- Models and versions ----------------------------------------------------

// Trailing parts that mark a dated snapshot or a tag rather than a different model.
const versionSuffixes = [
    /^([^:]+):[^:/]+$/, // Ollama and OpenRouter tags: llama3.2:1b, deepseek-r1:free (not ft:gpt-4o:org:id)
    /-latest$/,
    /-(?:preview|exp|experimental)$/,
    /-\d{4}-\d{2}-\d{2}$/, // gpt-4o-2024-08-06
    /-\d{8}$/, // claude-opus-4-5-20251101
    /-\d{2}-\d{2}$/, // gemini-2.5-pro-preview-05-06
    /-\d{3,4}$/, // gemini-1.5-pro-002, gpt-4-0613, mistral-large-2411
];

/** The model a version belongs to: claude-opus-4-5-20251101 → claude-opus-4-5. */
function baseModelId(id: string): string {
    let base = String(id);
    for (let changed = true; changed;) {
        changed = false;
        for (const suffix of versionSuffixes) {
            const next = base.replace(suffix, (_match, kept: unknown) => (typeof kept === 'string' ? kept : ''));
            if (next !== base && next.length > 1) {
                base = next;
                changed = true;
            }
        }
    }
    return base;
}

/**
 * Models grouped by the model they're a version of, in order. Each group has its
 * `base` id, a `label`, and `versions`, the plain alias first, then newest first.
 */
function modelGroups(models: Model[]): ModelGroup[] {
    const groups = new Map<string, Model[]>();
    for (const model of models) {
        const base = baseModelId(model.id);
        const versions = groups.get(base) ?? [];
        versions.push(model);
        groups.set(base, versions);
    }
    return [...groups.entries()]
        .map(([base, versions]) => {
            versions.sort((a, b) => (a.id === base ? -1 : b.id === base ? 1 : b.id.localeCompare(a.id)));
            const head = versions.find((model) => model.id === base) ?? versions[0];
            return { base, label: head.name || base, versions };
        })
        .sort((a, b) => a.base.localeCompare(b.base));
}

/** Models whose id or name contains every word of the query. */
function filterModels(models: Model[], query: string | null | undefined): Model[] {
    const words = String(query ?? '')
        .toLowerCase()
        .split(/\s+/)
        .filter(Boolean);
    if (!words.length) return models;
    return models.filter((model) => {
        const text = `${model.id} ${model.name ?? ''}`.toLowerCase();
        return words.every((word) => text.includes(word));
    });
}

/** On, off or mixed: how a checkbox for a group of versions should look. */
function groupState(group: ModelGroup, enabled: string[]): 'on' | 'off' | 'mixed' {
    const on = group.versions.filter((model) => enabled.includes(model.id)).length;
    return on === 0 ? 'off' : on === group.versions.length ? 'on' : 'mixed';
}

/** The enabled list with a group's versions all switched on or all off, keeping the order. */
function withGroup(enabled: string[], group: ModelGroup, on: boolean): string[] {
    const ids = group.versions.map((model) => model.id);
    const rest = enabled.filter((id) => !ids.includes(id));
    return on ? [...rest, ...ids] : rest;
}

function withModel(enabled: string[], id: string, on: boolean): string[] {
    const rest = enabled.filter((other) => other !== id);
    return on ? [...rest, id] : rest;
}

// ---- Providers --------------------------------------------------------------

function kindOf(provider: Provider, kinds: Kind[]): KindInfo {
    return kinds.find((kind) => kind.id === provider.kind) ?? { id: provider.kind, name: provider.kind, auth: 'bearer', api: null };
}

/** The provider can't be used without a key. */
function needsKey(kind: Pick<KindInfo, 'auth'>): boolean {
    return kind.auth !== 'none' && kind.auth !== 'optional_bearer';
}

/** The provider can be given a key (Ollama's is optional: only its cloud needs one). */
function takesKey(kind: Pick<KindInfo, 'auth'>): boolean {
    return kind.auth !== 'none';
}

/** Every known provider runs agents: Claude Code itself, Vixen's engine for the rest. */
function agentsCanUse(kind: Pick<KindInfo, 'api'>): boolean {
    return Boolean(kind.api);
}

/** Every provider can be removed but Claude Code, which agents fall back to. */
function isRemovable(provider: Pick<Provider, 'id'>): boolean {
    return provider.id !== CLAUDE_CODE;
}

/** The kinds Add provider offers: a built-in coding CLI only once it was removed. */
function addableKinds(kinds: Kind[], providers: Provider[]): Kind[] {
    return kinds.filter((kind) => !kind.builtin || !providers.some((provider) => provider.id === kind.id));
}

/** What the provider card's status says. */
function providerStatus(provider: Provider, kind: KindInfo): { tone: 'off' | 'warning' | 'ok'; label: string } {
    if (!provider.enabled) return { tone: 'off', label: 'Off' };
    if (needsKey(kind) && !provider.key_hint) return { tone: 'warning', label: 'Needs an API key' };
    const count = provider.models.length;
    return { tone: 'ok', label: count === 1 ? '1 model on' : `${count} models on` };
}

const choiceSeparator = '|';

/** Older settings and agents saved Claude Code's sign-in as an empty provider. */
function choiceValue(choice: ModelChoice | null | undefined): string {
    return `${choice?.provider || CLAUDE_CODE}${choiceSeparator}${choice?.model ?? ''}`;
}

function parseChoice(value: string | null | undefined): ModelChoice {
    const text = String(value ?? '');
    const at = text.indexOf(choiceSeparator);
    return at < 0 ? { provider: '', model: text } : { provider: text.slice(0, at), model: text.slice(at + 1) };
}

/**
 * Everything an agent can run on, grouped by provider in the order of the Settings page
 * (the coding CLIs first): every switched-on provider that has its key. Claude Code is always
 * there; another coding CLI, such as Codex, only once the login shell finds it (`clis`).
 * Each coding CLI also offers "Default": whatever the CLI itself is set to.
 */
function modelChoices(providers: Provider[] | null | undefined, kinds: Kind[], clis: CliView[] = []): ChoiceGroup[] {
    const groups: ChoiceGroup[] = [];
    for (const provider of providers ?? []) {
        const kind = kindOf(provider, kinds);
        const builtin = Boolean(kind.builtin);
        if (!provider.enabled || !agentsCanUse(kind) || (needsKey(kind) && !provider.key_hint) || (!builtin && !provider.models.length)) continue;
        if (builtin && provider.id !== CLAUDE_CODE && !clis.some((cli) => cli.provider === provider.id && cli.path)) continue;
        const names = new Map(provider.available.map((model) => [model.id, model.name]));
        // A coding CLI keeps its Settings order (Opus, Sonnet, Haiku); long lists read better sorted.
        const ids = builtin ? provider.models : [...provider.models].sort((a, b) => a.localeCompare(b));
        const options = ids.map((id) => ({ value: choiceValue({ provider: provider.id, model: id }), label: names.get(id) || id, model: id }));
        if (builtin) options.unshift({ value: choiceValue({ provider: provider.id, model: '' }), label: 'Default', model: '' });
        groups.push({ provider: provider.id, kind: kind.id, label: provider.name, builtin, options });
    }
    return groups;
}

/** The value of the reviewer model that follows the task. */
const SAME_AS_TASK = '';

/** What reviewers can run on: the model of the task they review, or any an agent can. */
function reviewerChoices(groups: ChoiceGroup[]): { label: string; options: ChoiceOption[] }[] {
    return [{ label: 'Task', options: [{ value: SAME_AS_TASK, label: 'Same as the task', model: '' }] }, ...groups];
}

function reviewerValue(reviewer: ModelChoice | null | undefined): string {
    return reviewer ? choiceValue(reviewer) : SAME_AS_TASK;
}

function parseReviewer(value: string): ModelChoice | null {
    return value === SAME_AS_TASK ? null : parseChoice(value);
}

/** The picked reviewer model's label; one that can't run now, such as without its key, says so. */
function reviewerLabel(reviewer: ModelChoice | null | undefined, groups: ChoiceGroup[]): string {
    if (!reviewer) return 'Same as the task';
    return choiceLabel(choiceValue(reviewer), groups) ?? `${reviewer.model || 'Default'} (unavailable)`;
}

/** The built-in provider whose CLI runs a conversation of each runtime but the engine's. */
const runtimeProviders: Partial<Record<Runtime, string>> = { claude_code: CLAUDE_CODE, codex: 'codex', gemini: 'gemini_cli' };

/** Whether a provider is a coding CLI, which runs without Vixen's engine. */
function isCodingCli(provider: string): boolean {
    return Object.values(runtimeProviders).includes(provider);
}

/**
 * The choices that can continue a conversation: a coding CLI's own models for one in that
 * CLI (such as 'claude_code' or 'codex'), every API provider's for one in Vixen's engine
 * ('engine'), and everything before the agent's first reply (null).
 */
function choicesForRuntime(groups: ChoiceGroup[], runtime: Runtime | null | undefined): ChoiceGroup[] {
    if (!runtime) return groups;
    if (runtime === 'engine') return groups.filter((group) => !group.builtin);
    return groups.filter((group) => group.provider === runtimeProviders[runtime]);
}

/** The label for a choice, such as "GPT-5 · OpenRouter", or null if it isn't offered. */
function choiceLabel(value: string, groups: ChoiceGroup[]): string | null {
    for (const group of groups) {
        const option = group.options.find((candidate) => candidate.value === value);
        if (option) return group.builtin && !option.model ? `${group.label} default` : `${option.label} · ${group.label}`;
    }
    return null;
}

/**
 * A model's short name, as a model picker shows it: claude-opus-5-5, anthropic/claude-opus-5.5
 * and Claude Opus 5.5 all become Opus 5.5. Other names stay as they are.
 */
function shortModelName(name: string): string {
    // A provider's prefix, such as anthropic/, and a context size, such as [1m], aren't part of the name.
    const bare = name.replace(/^.*\//, '').replace(/\[[^\]]*\]$/, '');
    const capital = (word: string) => word.charAt(0).toUpperCase() + word.slice(1).toLowerCase();
    const current = /^claude-([a-z]+)-(\d+)(?:[-.](\d{1,2}))?(?:-\d{8})?$/i.exec(bare);
    if (current) return `${capital(current[1])} ${current[2]}${current[3] ? `.${current[3]}` : ''}`;
    const older = /^claude-(\d+)(?:[-.](\d{1,2}))?-([a-z]+)(?:-\d{8})?$/i.exec(bare);
    if (older) return `${capital(older[3])} ${older[1]}${older[2] ? `.${older[2]}` : ''}`;
    return name.replace(/^Claude (?=\S)/, '');
}

/**
 * The model picker's name for a choice: the model it last ran on, as Claude Code reported it, so
 * an alias like opus reads Opus 5.5; else the choice's own short name. Null for an unknown choice.
 */
function choiceName(value: string, groups: ChoiceGroup[], runs: { value: string; model: string | null; at: string }[]): string | null {
    const latest = runs.filter((run) => run.value === value && run.model).sort((a, b) => b.at.localeCompare(a.at))[0];
    for (const group of groups) {
        const option = group.options.find((candidate) => candidate.value === value);
        if (!option) continue;
        if (latest?.model) return shortModelName(latest.model);
        return group.builtin && !option.model ? 'Default' : shortModelName(option.label);
    }
    return null;
}

/**
 * Whether a choice is one of Claude Code's aliases, such as opus: it runs on the newest version,
 * where claude-opus-5-5 stays on that one.
 */
function followsNewest(group: ChoiceGroup, option: ChoiceOption): boolean {
    return group.provider === CLAUDE_CODE && option.model !== '' && !/\d/.test(option.model);
}

/** The provider kind behind a choice, for its mark. */
function choiceKind(value: string, groups: ChoiceGroup[]): string | null {
    return groups.find((group) => group.options.some((option) => option.value === value))?.kind ?? null;
}

/** The usual port for each way of securing mail to a server. */
const RELAY_PORTS: Record<string, number> = { starttls: 587, tls: 465, none: 25 };

/** The port to show once `security` is picked: the usual one, unless the user typed their own. */
/**
 * The outgoing server's port as typed, or null when it isn't one. Left empty, it's the usual
 * port for `security`. Mail servers listen below 1024 too, such as on 25 and 587.
 */
function parseRelayPort(value: string | null | undefined, security: string): number | null {
    const text = String(value ?? '').trim();
    if (!text) return relayPort(security, null);
    if (!/^\d+$/.test(text)) return null;
    const port = Number(text);
    return port >= 1 && port <= 65535 ? port : null;
}

function relayPort(security: string, current: number | null): number {
    const usual = Object.values(RELAY_PORTS);
    return current && !usual.includes(current) ? current : (RELAY_PORTS[security] ?? 587);
}

/** One sentence on where caught mail can be sent on to. */
function relayHelp(relay: Relay, passwordSaved: boolean): string {
    if (!relay.host) return 'Add a mail server to send caught mail on to a real inbox.';
    const how = relay.security === 'none' ? 'without encryption' : `with ${relay.security === 'tls' ? 'TLS' : 'STARTTLS'}`;
    const who = relay.username ? ` as ${relay.username}${passwordSaved ? '' : ', with no password saved'}` : '';
    return `Sends through ${relay.host}:${relay.port} ${how}${who}.`;
}

/** The app's views, one per button in the sidebar's footer. */
const VIEWS = ['agents', 'mail', 'webhooks', 'requests', 'services', 'settings'];

/** Whether `view` is one of the app's views. Anything else would hide them all. */
function isView(view: string | undefined): view is string {
    return VIEWS.includes(view ?? '');
}

/**
 * One row of Settings › Storage: a task, or a folder no task owns, how to show it, and the
 * folder Delete removes when it's one left over.
 */
type StorageRow = { key: string; title: string; detail: string; bytes: number; reveal: { id: string } | { path: string } | null; leftover: string | null };

/** How old an archived task is before Clean Up deletes it, while Vixen never does by itself. */
const CLEAN_UP_DAYS = 30;

/** How long after it was archived Vixen deletes a task by itself. */
const deleteArchivedAfter = [{ value: '', label: 'Never' }, ...['7', '14', '30', '60', '90'].map((value) => ({ value, label: `After ${value} days` }))];

/** How old an archived task is before Clean Up deletes it, with `after` picked in Settings. */
function cleanUpDays(after: string): number {
    return Number(after) || CLEAN_UP_DAYS;
}

/** Whether going from one age to another deletes tasks the first would still keep. */
function deletesSooner(from: string, to: string): boolean {
    return to !== '' && (from === '' || Number(to) < Number(from));
}

/** What the user is asked before Vixen deletes archived tasks by itself after `days` days. */
function deleteArchivedQuestion(preview: CleanUpPreview, days: string): { title: string; text: string } {
    const { deletes } = preview;
    const kept = preview.kept.length;
    const now = deletes
        ? `This deletes ${deletes} archived ${deletes === 1 ? 'task' : 'tasks'} now, with ${deletes === 1 ? 'its branch and conversation' : 'their branches and conversations'}. This can't be undone.`
        : 'This deletes no task now. Later ones go with their branches and conversations.';
    const stays = kept ? ` ${kept} older ${kept === 1 ? 'task is' : 'tasks are'} kept, and Storage says why.` : '';
    return { title: `Delete archived tasks after ${days} days?`, text: now + stays };
}

/** What Vixen says once it deleted old archived tasks. */
function cleanedUpText(removed: number): string {
    return `Deleted ${removed} archived ${removed === 1 ? 'task' : 'tasks'}.`;
}

/** The rows of Settings › Storage, largest first as Vixen measured them, and what they add up to. */
function storageRows(sizes: TaskSize[], projects: Project[]): { rows: StorageRow[]; total: number } {
    const rows = sizes.map((size): StorageRow => {
        const project = projects.find((candidate) => candidate.id === size.project_id)?.name;
        if (!size.id && size.kept_by)
            return { key: size.path, title: size.title, detail: `A task in ${size.kept_by}`, bytes: size.bytes, reveal: { path: size.path }, leftover: null };
        if (!size.id) {
            // Vixen removes leftovers by itself when nothing in them would be lost: these hold changes.
            const detail = 'Left by a deleted task, with uncommitted changes';
            return { key: size.path, title: size.title, detail, bytes: size.bytes, reveal: { path: size.path }, leftover: size.path };
        }
        // An archived task has no worktree: what's left is the screenshots in its conversation.
        if (size.archived)
            return {
                key: size.id,
                title: size.title,
                detail: [project, 'Archived: screenshots only'].filter(Boolean).join(' · '),
                bytes: size.bytes,
                reveal: null,
                leftover: null,
            };
        return { key: size.id, title: size.title, detail: project ?? '', bytes: size.bytes, reveal: { id: size.id }, leftover: null };
    });
    return { rows, total: sizes.reduce((sum, size) => sum + size.bytes, 0) };
}

/** One line of the usage card's spending: which project spent it, and how much. */
type SpendingRow = { id: string; label: string; cost: string };

/** The projects the usage card lists; the rest are in the usage history. */
const CARD_PROJECTS = 3;

/**
 * The usage card's spending: the total and the costliest projects, named as the user knows
 * them, with how many more spent something. A project that's gone keeps its line, by its id.
 * Null when nothing was spent.
 */
function spendingSummary(spending: Spending | null | undefined, projects: Record<string, string>): { total: string; projects: SpendingRow[]; moreProjects: number } | null {
    if (!spending || spending.total_usd <= 0) return null;
    // The week's projects come costliest first.
    const shown = spending.projects.slice(0, CARD_PROJECTS).map((share) => ({
        id: share.id,
        label: projects[share.id] ?? share.id,
        cost: formatCost(share.cost_usd),
    }));
    return { total: formatCost(spending.total_usd), projects: shown, moreProjects: spending.projects.length - shown.length };
}

export type { StorageRow, SpendingRow };

export {
    dictationLanguages,
    codingAgentsHelp,
    spendingSummary,
    CARD_PROJECTS,
    storageRows,
    CLEAN_UP_DAYS,
    deleteArchivedAfter,
    cleanUpDays,
    deletesSooner,
    deleteArchivedQuestion,
    cleanedUpText,
    isView,
    relayPort,
    parseRelayPort,
    relayHelp,
    appearances,
    terminalPositions,
    writingStyles,
    writingStyleHelp,
    MAX_WRITING_INSTRUCTIONS,
    mergeMethods,
    projectMergeMethods,
    mergeMethodHelp,
    exampleBranch,
    efforts,
    webSearchOptions,
    webSearchHelp,
    phoneServices,
    phoneWhen,
    phoneAwayAfter,
    phoneAwayHelp,
    notifyEvents,
    notifyDevices,
    withEvent,
    quietTimes,
    quietTimesHelp,
    phoneHelp,
    phoneServiceOf,
    browserHelp,
    browserAction,
    effortHelp,
    effortLevel,
    formatResetIn,
    usageMeters,
    usageRing,
    CLAUDE_CODE,
    addableKinds,
    isRemovable,
    permissionModes,
    claudeCodeTools,
    claudeCodeToolsHelp,
    maxAgents,
    maxAgentsHelp,
    subagentModels,
    subagentModelHelp,
    agentBudgets,
    projectBudgets,
    parseBudget,
    BUDGET_PROBLEM,
    reviewRounds,
    checksAtOnce,
    scriptTimeouts,
    keptChoices,
    keepFewerQuestion,
    agentBudgetHelp,
    compactAt,
    templatePreview,
    badgeText,
    smtpStatus,
    soundLabel,
    permissionHelp,
    shortModelName,
    choiceName,
    followsNewest,
    choiceKind,
    withPreference,
    withoutChange,
    parsePort,
    PORT_PROBLEM,
    sections,
    sectionOrDefault,
    baseModelId,
    modelGroups,
    filterModels,
    groupState,
    withGroup,
    withModel,
    kindOf,
    needsKey,
    takesKey,
    agentsCanUse,
    providerStatus,
    choiceValue,
    parseChoice,
    modelChoices,
    choicesForRuntime,
    isCodingCli,
    choiceLabel,
    reviewerChoices,
    reviewerValue,
    reviewerLabel,
    parseReviewer,
};

/** A coding CLI's row under Updates: name and version, what Vixen says about its updates, and its button. */
export type CodingToolRow = { program: string; label: string; help: string; failed: boolean; button: { label: string; disabled: boolean } | null };

/**
 * The installed coding CLIs, each with Update Now while updates are switched on and Vixen can
 * update it, or Checking… while it does.
 */
export function codingToolRows(tools: CodingToolView[], enabled: boolean): CodingToolRow[] {
    return tools
        .filter((tool) => tool.standing !== 'missing')
        .map((tool) => {
            const updatable = enabled && tool.standing !== 'manual';
            return {
                program: tool.program,
                label: tool.version ? `${tool.name} ${tool.version}` : tool.name,
                help: tool.status,
                failed: tool.standing === 'failed',
                button: updatable ? { label: tool.standing === 'busy' ? 'Checking…' : 'Update Now', disabled: tool.standing === 'busy' } : null,
            };
        });
}
