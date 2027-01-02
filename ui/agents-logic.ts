// Pure helpers for the Agents view: no DOM, no Tauri, so they can be tested without a browser.
import { byReturn } from './hold-logic.ts';
import { mention } from './files-logic.ts';
import type { MenuEntry } from './context-menu.ts';
import { limitedUntil } from './claude-accounts-logic.ts';
import type { ClaudeAccount } from './rust/ClaudeAccount.ts';
import type { AgentView } from './rust/AgentView.ts';
import type { CodeMapSaved } from './rust/CodeMapSaved.ts';
import type { Context } from './rust/Context.ts';
import type { Entry } from './rust/Entry.ts';
import type { FileDiff } from './rust/FileDiff.ts';
import type { Line } from './rust/Line.ts';
import type { Project } from './rust/Project.ts';
import type { Template } from './rust/Template.ts';
import type { Tokens } from './rust/Tokens.ts';
import type { JsonValue } from './rust/serde_json/JsonValue.ts';
import type { ChoiceGroup, ChoiceOption } from './settings-logic.ts';

/** A comment on a line of an agent's diff, until it's sent. */
export type DiffComment = { path: string; line: number; side: 'old' | 'new'; code: string; text: string };

/** Where a diff line is, for comments. */
export type LineSpot = { number: number | null; side: 'old' | 'new' };

/** A run of the conversation: one entry, or tool calls in a row. */
export type Block = { kind: 'entry'; index: number } | { kind: 'tools'; indices: number[] };

/** An agent with the agents it started. */
export type Family = { agent: AgentView; children: AgentView[] };

/** The sidebar's sections of families. */
export type Sections = Record<'attention' | 'working' | 'queued' | 'ready' | 'settled' | 'held', Family[]>;

/** How an agent's status shows. */
export type StatusInfo = { label: string; tone: 'busy' | 'attention' | 'error' | 'ready' | 'idle' };

const htmlEscapes: Record<string, string> = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' };
const escapeHtml = (value: string | number | boolean | null | undefined): string => String(value ?? '').replace(/[&<>"']/g, (c) => htmlEscapes[c] ?? c);

// ---- Markdown -------------------------------------------------------------

/** Inline markdown on already-escaped text: code, bold, links. */
function inline(escaped: string): string {
    const codes: string[] = [];
    let text = escaped.replace(/`([^`]+)`/g, (_, code: string) => {
        codes.push(code);
        return `\u0000${codes.length - 1}\u0000`;
    });
    text = text
        .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
        .replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g, (_, label: string, url: string) => `<a href="#" data-href="${url}">${label}</a>`)
        // A link to a file of the project: files.ts opens it once it's known to exist.
        .replace(/\[([^\]]+)\]\(([^\s)]+)\)/g, (whole, label: string, target: string) => (mention(target) ? `<span data-file="${target}">${label}</span>` : whole));
    // oxlint-disable-next-line no-control-regex -- NUL marks the code spans set aside above
    return text.replace(/\u0000(\d+)\u0000/g, (_, index: string) => `<code>${codes[Number(index)]}</code>`);
}

function isTableDivider(line: string): boolean {
    return /^\s*\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)*\|?\s*$/.test(line);
}

function tableCells(line: string): string[] {
    return line
        .trim()
        .replace(/^\|/, '')
        .replace(/\|$/, '')
        .split('|')
        .map((cell) => cell.trim());
}

function renderBlocks(text: string): string {
    const lines = text.split('\n');
    const html: string[] = [];
    let paragraph: string[] = [];
    let list: { tag: 'ul' | 'ol'; start: number; items: string[] } | null = null;

    const flushParagraph = () => {
        if (paragraph.length) html.push(`<p>${paragraph.map((line) => inline(escapeHtml(line))).join('<br>')}</p>`);
        paragraph = [];
    };
    const flushList = () => {
        if (list)
            html.push(`<${list.tag}${list.start === 1 ? '' : ` start="${list.start}"`}>${list.items.map((item) => `<li>${inline(escapeHtml(item))}</li>`).join('')}</${list.tag}>`);
        list = null;
    };

    for (let i = 0; i < lines.length; i++) {
        const line = lines[i];
        const heading = /^(#{1,4})\s+(.*)$/.exec(line);
        const item = listItem(line);

        if (line.includes('|') && i + 1 < lines.length && isTableDivider(lines[i + 1])) {
            flushParagraph();
            flushList();
            const header = tableCells(line);
            const rows: string[][] = [];
            i += 2;
            while (i < lines.length && lines[i].includes('|') && lines[i].trim()) {
                rows.push(tableCells(lines[i]));
                i++;
            }
            i--;
            html.push(
                `<table><thead><tr>${header.map((cell) => `<th>${inline(escapeHtml(cell))}</th>`).join('')}</tr></thead>` +
                    `<tbody>${rows.map((row) => `<tr>${row.map((cell) => `<td>${inline(escapeHtml(cell))}</td>`).join('')}</tr>`).join('')}</tbody></table>`,
            );
        } else if (heading) {
            flushParagraph();
            flushList();
            const level = Math.min(heading[1].length + 2, 6);
            html.push(`<h${level}>${inline(escapeHtml(heading[2]))}</h${level}>`);
        } else if (item) {
            flushParagraph();
            if (list && list.tag !== item.tag) flushList();
            // One that something came between, such as a block of code, goes on counting.
            list ??= { tag: item.tag, start: item.number, items: [] };
            list.items.push(item.text);
        } else if (!line.trim()) {
            flushParagraph();
            // A list may have blank lines between its items.
            const next = lines.slice(i + 1).find((later) => later.trim());
            if (!list || listItem(next ?? '')?.tag !== list.tag) flushList();
        } else if (list && /^\s{2,}\S/.test(line)) {
            list.items[list.items.length - 1] += ` ${line.trim()}`;
        } else {
            flushList();
            paragraph.push(line);
        }
    }
    flushParagraph();
    flushList();
    return html.join('');
}

/** A line of a list: its kind, its number (1 for a bullet) and what it says. */
function listItem(line: string): { tag: 'ul' | 'ol'; number: number; text: string } | null {
    const bullet = /^\s*[-*]\s+(.*)$/.exec(line);
    if (bullet) return { tag: 'ul', number: 1, text: bullet[1] };
    const numbered = /^\s*(\d{1,9})[.)]\s+(.*)$/.exec(line);
    return numbered && { tag: 'ol', number: Number(numbered[1]), text: numbered[2] };
}

/** A block of code, which may be indented, as under an item of a list: its indent, language and lines. */
const CODE_BLOCK = /^([ \t]*)```([^`\n]*)\n([\s\S]*?)^(?:\1)?```[ \t]*$/m;

/** `code` without the indent its block has: a line that has less loses what it has. */
function outdented(code: string, indent: string): string {
    if (!indent) return code;
    return code
        .split('\n')
        .map((line) => line.slice(Math.min(indent.length, line.length - line.trimStart().length)))
        .join('\n');
}

const COPY_ICON = '<svg viewBox="0 0 24 24"><rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h9"/></svg>';

/** A safe subset of markdown: everything is escaped before any tag is added. */
function renderMarkdown(text: string | null | undefined): string {
    const parts = String(text ?? '').split(CODE_BLOCK);
    let html = '';
    for (let i = 0; i < parts.length; i += 4) {
        html += renderBlocks(parts[i]);
        if (i + 3 < parts.length) {
            const language = parts[i + 2].trim();
            const code = outdented(parts[i + 3], parts[i + 1]).replace(/\n$/, '');
            html += `<div class="md-block"><pre class="md-code"${language ? ` data-language="${escapeHtml(language)}"` : ''}><code>${escapeHtml(code)}</code></pre><button type="button" class="md-copy" data-copy-code aria-label="Copy code" title="Copy code">${COPY_ICON}</button></div>`;
        }
    }
    return html;
}

/** What the menu item that opens something in `app` says, with the app named as people do. */
function openInLabel(app: string | undefined, otherwise: string): string {
    return `Open in ${app === 'Visual Studio Code' ? 'VS Code' : app || otherwise}`;
}

// ---- Formatting -----------------------------------------------------------

function formatDuration(ms: number | null | undefined): string {
    const seconds = Math.round((ms ?? 0) / 1000);
    if (seconds < 60) return `${seconds}s`;
    const minutes = Math.floor(seconds / 60);
    if (minutes < 60) return `${minutes}m ${String(seconds % 60).padStart(2, '0')}s`;
    return `${Math.floor(minutes / 60)}h ${String(minutes % 60).padStart(2, '0')}m`;
}

function formatCost(usd: number | null | undefined): string {
    const value = usd ?? 0;
    if (value === 0) return '$0';
    if (value < 0.01) return '<$0.01';
    return `$${value.toFixed(2)}`;
}

/** Every token a turn or agent used, cached input included. */
function tokenTotal(tokens: Tokens | null | undefined): number {
    if (!tokens) return 0;
    return (tokens.input ?? 0) + (tokens.cache_read ?? 0) + (tokens.cache_write ?? 0) + (tokens.output ?? 0);
}

/** 950, 12k, 1.2M. */
function formatTokens(count: number | null | undefined): string {
    const value = count ?? 0;
    if (value < 1000) return String(value);
    if (value < 1_000_000) return `${Math.round(value / 1000)}k`;
    return `${(value / 1_000_000).toFixed(value < 10_000_000 ? 1 : 0)}M`;
}

/** How full a chat is, as its composer shows it. */
export type ContextMeter = {
    /** "42%", or "63k" while nothing says how much fits. */
    label: string;
    /** "63k of 150k tokens". */
    used: string;
    /** 0 to 100; null while nothing says how much fits. */
    percent: number | null;
    /** Nearly full: it will be summarized soon. */
    high: boolean;
};

/** From this full on, the meter stands out. */
const CONTEXT_HIGH = 80;

/** The context meter of a chat; null before its first reply. */
function contextMeter(context: Context | null | undefined): ContextMeter | null {
    if (!context || context.used <= 0) return null;
    const used = formatTokens(context.used);
    if (!context.limit) return { label: used, used: `${used} tokens in this chat`, percent: null, high: false };
    // Rounded down, so it says 100% only once it's full.
    const percent = Math.min(100, Math.floor((context.used / context.limit) * 100));
    // The tokens too, or 399,900 of 400,000 would read as full beside 99%.
    const held = percent < 100 && context.used >= 1000 ? formatTokens(Math.floor(context.used / 1000) * 1000) : used;
    return { label: `${percent}%`, used: `${held} of ${formatTokens(context.limit)} tokens`, percent, high: percent >= CONTEXT_HIGH };
}

/** What summarizing the chat now waits for; empty when it can be done, null when it can't be asked for at all. */
function summarizeWaits(agent: AgentView): string | null {
    // Gemini only summarizes by itself.
    if (agent.runtime === 'gemini') return null;
    if (agent.limit_wait?.spending) return 'Possible once the spending limit lets it go on.';
    if (agent.limit_wait) return 'Possible once the Claude limit resets.';
    return ['idle', 'failed'].includes(agent.status) ? '' : 'Possible once the agent’s turn ends.';
}

/** What the code map saved a chat, as "12k tokens · $0.05", or "Nothing yet". */
function savedLabel(saved: CodeMapSaved | null | undefined): string {
    if (!saved || saved.tokens <= 0) return 'Nothing yet';
    const cost = saved.cost_usd >= 0.01 ? ` · ${formatCost(saved.cost_usd)}` : '';
    return `${formatTokens(saved.tokens)} tokens${cost}`;
}

/** The breakdown shown when hovering a token count. */
function tokenBreakdown(tokens: Tokens | null | undefined): string {
    if (!tokens) return '';
    const parts = [`${formatTokens(tokens.input)} new input`];
    if (tokens.cache_read) parts.push(`${formatTokens(tokens.cache_read)} cached`);
    if (tokens.cache_write) parts.push(`${formatTokens(tokens.cache_write)} written to cache`);
    parts.push(`${formatTokens(tokens.output)} output`);
    return parts.join(' · ');
}

/** Label and colour for an agent's status dot and pill. */
function statusInfo(agent: AgentView): StatusInfo {
    switch (agent.status) {
        case 'preparing':
            return { label: 'Setting up', tone: 'busy' };
        case 'working':
            return { label: 'Working', tone: 'busy' };
        case 'needs_you':
            return { label: 'Needs you', tone: 'attention' };
        case 'failed':
            return { label: 'Failed', tone: 'error' };
        default:
            if (agent.limit_wait?.spending) return { label: 'Waiting for the spending limit', tone: 'idle' };
            if (agent.limit_wait) return { label: 'Waiting for the Claude limit', tone: 'idle' };
            if (agent.waits_to_continue) return { label: 'Waiting to continue', tone: 'idle' };
            return agent.unseen ? { label: 'Ready for review', tone: 'ready' } : { label: 'Idle', tone: 'idle' };
    }
}

/** What a task the Claude limit stopped says: when it goes on. */
export function limitWaitLabel(wait: { until: number }, now = new Date()): string {
    const at = new Date(wait.until * 1000);
    if (at <= now) return 'Stopped at the Claude limit. Goes on in a moment.';
    const time = at.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    const day = at.toDateString() === now.toDateString() ? '' : `${at.toLocaleDateString([], { weekday: 'long' })} `;
    return `Stopped at the Claude limit. Goes on ${day}at ${time}.`;
}

/**
 * When a waiting task can start, in Unix seconds, if the Claude limit is what holds it: it would
 * run on Claude Code's sign-in, and the limit of its account stopped another task. Null otherwise.
 */
export function heldByLimitUntil(
    agent: Pick<AgentView, 'choice' | 'claude_account'>,
    agents: Pick<AgentView, 'limit_wait' | 'archived' | 'claude_account'>[],
    defaultProvider: string,
    nowSeconds = Date.now() / 1000,
    accounts: ClaudeAccount[] = [],
): number | null {
    const provider = agent.choice ? agent.choice.provider : defaultProvider;
    if (provider !== '' && provider !== 'claude_code') return null;
    return limitedUntil(agent.claude_account, agents, accounts, nowSeconds);
}

function needsAttention(agent: AgentView): boolean {
    return agent.status === 'needs_you' || (agent.unseen && agent.status !== 'working' && agent.status !== 'preparing');
}

/** The agent to open on launch: one asking for permission first, then the most recently finished. */
function firstNeedingAttention(agents: AgentView[]): AgentView | null {
    const waiting = agents.filter(needsAttention);
    const byRecent = (a: AgentView, b: AgentView) => b.updated_at.localeCompare(a.updated_at);
    return waiting.filter((agent) => agent.status === 'needs_you').sort(byRecent)[0] ?? waiting.sort(byRecent)[0] ?? null;
}

/** Projects in the order they were added, each with its agents oldest first. */
function groupAgents(projects: Project[], agents: AgentView[]): { project: Project; agents: AgentView[] }[] {
    return projects.map((project) => ({
        project,
        agents: agents.filter((agent) => agent.project_id === project.id).sort((a, b) => a.created_at.localeCompare(b.created_at)),
    }));
}

function diffTotals(files: FileDiff[]): { files: number; additions: number; deletions: number } {
    return files.reduce((totals, file) => ({ files: totals.files + 1, additions: totals.additions + file.additions, deletions: totals.deletions + file.deletions }), {
        files: 0,
        additions: 0,
        deletions: 0,
    });
}

/**
 * Where an agent's worktree stands: set up, still being set up, or not there yet because
 * the agent only reads the project until it changes something.
 */
/** The setup step that runs now, with how far it is, or null between steps. */
function runningSetup(entries: Entry[]): string | null {
    const last = entries.findLast((entry) => entry.kind === 'tool');
    return last?.kind === 'tool' && last.name === 'Setup' && last.output === null ? last.summary : null;
}

/** Whether a finished tool call may have changed the worktree, so its diff is worth loading again. */
function mayChangeFiles(entry: Entry): boolean {
    if (entry.kind !== 'tool' || entry.output === null) return false;
    const name = entry.name.replace(/^mcp__vixen__/, '');
    return ['Edit', 'Write', 'MultiEdit', 'NotebookEdit', 'Bash'].includes(name);
}

/** What the task list says under a task: its branch, or that it has none while it only reads. */
function branchLine(agent: Pick<AgentView, 'base_commit' | 'looking' | 'branch'>): string {
    return worktreeState(agent) === 'looking' ? 'No branch yet' : agent.branch;
}

/** The model an agent on the default runs on, said once: "Claude Code default", not "… default (default)". */
function defaultModelLabel(label: string | null): string {
    if (!label) return 'Claude Code default';
    return /\bdefault$/i.test(label) ? label : `${label} (default)`;
}

function worktreeState(agent: Pick<AgentView, 'base_commit' | 'looking'>): 'ready' | 'preparing' | 'looking' {
    if (agent.base_commit) return 'ready';
    return agent.looking ? 'looking' : 'preparing';
}

/**
 * What the Changes view shows: why there's no worktree to look at yet, a failed or
 * unfinished load, no changes, or the changed files.
 */
function changesView(
    agent: Pick<AgentView, 'base_commit' | 'looking'>,
    files: FileDiff[] | null,
    error: string | null,
): 'looking' | 'preparing' | 'error' | 'loading' | 'empty' | 'files' {
    const worktree = worktreeState(agent);
    if (worktree !== 'ready') return worktree;
    if (error) return 'error';
    if (!files) return 'loading';
    return files.length ? 'files' : 'empty';
}

/** Agents can merge once they've stopped working and have a worktree. */
function canFinish(agent: AgentView): boolean {
    return ['idle', 'failed'].includes(agent.status) && !!agent.base_commit;
}

/** A reviewer in one of these isn't done yet. */
const REVIEWING: AgentView['status'][] = ['preparing', 'working', 'queued', 'needs_you'];

/**
 * Whether a reviewer of the agent is still running. An agent has at most one running reviewer,
 * as the backend's `review` keeps it: a finished, failed, discarded or archived one doesn't count.
 */
function isBeingReviewed(agent: Pick<AgentView, 'id'>, agents: Pick<AgentView, 'role' | 'parent_id' | 'archived' | 'status' | 'limit_wait'>[]): boolean {
    return agents.some((other) => other.role === 'reviewer' && other.parent_id === agent.id && !other.archived && (!!other.limit_wait || REVIEWING.includes(other.status)));
}

/** Review Changes is offered once the agent is done and no review of it is still running. */
function canReview(agent: AgentView, agents: Pick<AgentView, 'role' | 'parent_id' | 'archived' | 'status' | 'limit_wait'>[]): boolean {
    return agent.role !== 'reviewer' && canFinish(agent) && !isBeingReviewed(agent, agents);
}

/** Insert or replace an entry at its transcript index, as the backend reports it. */
function applyEntry(entries: Entry[], index: number, entry: Entry): Entry[] {
    const next = entries.slice();
    next[index] = entry;
    return next;
}

/**
 * A runner of actions that does nothing while the action of the same `key` is still under way,
 * so a second click or Enter doesn't send or start something twice.
 */
function oneAtATime(): ((key: string, action: () => Promise<void>) => Promise<void>) & { has: (key: string) => boolean } {
    const underWay = new Set<string>();
    const run = async (key: string, action: () => Promise<void>): Promise<void> => {
        if (underWay.has(key)) return;
        underWay.add(key);
        try {
            await action();
        } finally {
            underWay.delete(key);
        }
    };
    // Whether the action of `key` is under way, so its buttons can say so.
    return Object.assign(run, { has: (key: string) => underWay.has(key) });
}

/** The composer's text after a message couldn't be sent: the message back, above anything typed since. */
function restoredDraft(sent: string, typedSince: string): string {
    return typedSince.trim() ? `${sent}\n${typedSince}` : sent;
}

/** What stays in the new-task box once a task started from `sent`: only what was typed after sending it. */
function draftAfterStart(sent: string, draft: string): string {
    return draft.startsWith(sent) ? draft.slice(sent.length).trimStart() : draft;
}

/** An entry the backend reported, at its index in the transcript. */
export type ReportedEntry = { index: number; entry: Entry };

/** A transcript as it was loaded, with the entries reported while it loaded put in their places. */
function replayEntries(entries: Entry[], reported: ReportedEntry[]): Entry[] {
    return reported.reduce((next, { index, entry }) => applyEntry(next, index, entry), entries);
}

function upsertById<T extends { id: string }>(list: T[], item: T): T[] {
    const index = list.findIndex((existing) => existing.id === item.id);
    if (index === -1) return [...list, item];
    const next = list.slice();
    next[index] = item;
    return next;
}

/**
 * Collapse runs of consecutive tool calls into one block, so the chat reads as
 * messages with "used 4 tools" in between rather than a wall of commands. Thoughts
 * between and around those calls go in the same block; a thought among messages
 * stands on its own.
 */
function groupEntries(entries: Entry[]): Block[] {
    const blocks: Block[] = [];
    let run: number[] = [];
    const flush = () => {
        if (run.some((index) => entries[index]?.kind === 'tool')) blocks.push({ kind: 'tools', indices: run });
        else blocks.push(...run.map((index): Block => ({ kind: 'entry', index })));
        run = [];
    };
    entries.forEach((entry, index) => {
        if (entry.kind === 'tool' || entry.kind === 'thinking') {
            run.push(index);
        } else {
            flush();
            blocks.push({ kind: 'entry', index });
        }
    });
    flush();
    return blocks;
}

/**
 * Where entry `index` shows in the conversation: the position of its block, and the first entry
 * of its group of tool calls when it's in one. Null when there's no such entry.
 */
function blockOf(entries: Entry[], index: number): { position: number; group: number | null } | null {
    const blocks = groupEntries(entries);
    const position = blocks.findIndex((block) => (block.kind === 'entry' ? block.index === index : block.indices.includes(index)));
    const block = blocks[position];
    if (!block) return null;
    return { position, group: block.kind === 'tools' ? (block.indices[0] ?? null) : null };
}

// ---- What an agent is doing -------------------------------------------------

/**
 * What a working agent is doing right now, for the status line and the task list. `key`
 * names the step, so its time can be counted from when it began: a thought keeps its key
 * from before its first word to its end.
 */
export type Activity = { key: string; kind: 'thinking' | 'writing' | 'tool' | 'waiting' | 'summarizing'; verb: string; detail: string };

/** How long the part of a tool call an activity line quotes may be. */
const ACTIVITY_DETAIL = 60;

/** What a tool call in progress is doing, in words: "Running", "Reading". */
const TOOL_VERBS: Record<string, string> = {
    Bash: 'Running',
    Setup: 'Running',
    Check: 'Checking with',
    Read: 'Reading',
    Write: 'Writing',
    Edit: 'Editing',
    MultiEdit: 'Editing',
    NotebookEdit: 'Editing',
    Grep: 'Searching for',
    Glob: 'Searching for',
    WebFetch: 'Fetching',
    WebSearch: 'Searching the web for',
    github_read: 'Reading on GitHub:',
    github_search: 'Searching GitHub for',
    Task: 'Delegating',
    Agent: 'Delegating',
    TodoWrite: 'Updating the task list',
    ask_user: 'Asking you',
    skills_search: 'Looking up skills',
    skills_read: 'Reading the skill',
    browser_open: 'Browsing',
    browser_size: 'Resizing the page to',
    browser_snapshot: 'Reading the page',
    browser_click: 'Clicking',
    browser_hover: 'Hovering over',
    browser_type: 'Typing',
    browser_select: 'Choosing',
    browser_upload: 'Uploading',
    browser_press: 'Pressing',
    browser_screenshot: 'Taking a screenshot',
    browser_accessibility: 'Checking accessibility',
    browser_console: 'Reading the console',
    browser_close: 'Closing the tab',
};

/** Shorten to `limit` characters, ending in an ellipsis when cut. */
function truncate(text: string, limit: number): string {
    return text.length > limit ? `${text.slice(0, limit - 1).trimEnd()}…` : text;
}

/** What a running agent is doing, judged from its conversation; null when it isn't running. */
function activity(entries: Entry[], status: AgentView['status'], summarizing = false): Activity | null {
    if (status === 'needs_you') {
        const asks = entries.findLast((entry) => entry?.kind === 'permission' && entry.decision == null);
        return { key: 'waiting', kind: 'waiting', verb: isQuestion(asks) ? 'Waiting for your answer above' : 'Waiting for your approval above', detail: '' };
    }
    if (status !== 'working') return null;
    if (summarizing) return { key: 'summarizing', kind: 'summarizing', verb: 'Summarizing the chat to make room', detail: '' };
    // The newest call without an answer, among the calls since the last message.
    for (let index = entries.length - 1; index >= 0; index--) {
        // A transcript may have a gap where an entry hasn't come yet.
        const entry = entries[index];
        if (entry?.kind === 'thinking') continue;
        if (entry?.kind !== 'tool') break;
        if (entry.output != null) continue;
        const name = entry.name.replace(/^mcp__vixen__/, '');
        const verb = TOOL_VERBS[name];
        const detail = name === 'TodoWrite' || entry.summary === entry.name ? '' : truncate(entry.summary.split('\n')[0].trim(), ACTIVITY_DETAIL);
        return { key: `tool:${index}`, kind: 'tool', verb: verb ?? `Using ${toolLabel(name)}`, detail };
    }
    const lastIndex = entries.length - 1;
    const last = entries[lastIndex];
    if (last?.kind === 'thinking') return { key: `thinking:${lastIndex}`, kind: 'thinking', verb: 'Thinking', detail: '' };
    if (last?.kind === 'assistant' && last.text.trim()) return { key: `writing:${lastIndex}`, kind: 'writing', verb: 'Writing', detail: '' };
    // Before its first word, the model is thinking about what comes next, where the next entry will go.
    return { key: `thinking:${entries.length}`, kind: 'thinking', verb: 'Thinking', detail: '' };
}

/** An activity as one line of plain text: "Running npm test…". */
function activityText(activity: Activity): string {
    if (activity.kind === 'waiting') return activity.verb;
    if (!activity.detail) return `${activity.verb}…`;
    return activity.detail.endsWith('…') ? `${activity.verb} ${activity.detail}` : `${activity.verb} ${activity.detail}…`;
}

/**
 * How long a new step must go on before the status line and the task list show it. Most tool
 * calls answer in a few milliseconds: shown at once, each would flash by between two
 * "Thinking…" lines.
 */
const STEADY_MS = 500;

/** The step shown for a working agent and since when, with a step that began but hasn't lasted long enough yet. */
export type ShownActivity = { activity: Activity; since: number; next: { activity: Activity; since: number } | null };

/**
 * What to show now that the agent does `current`, after showing `previous`. A step that reads
 * the same goes on counting from the first one's time, and waiting for the user shows at once.
 */
function steadyActivity(previous: ShownActivity | undefined, current: Activity, now: number): ShownActivity {
    if (!previous || current.kind === 'waiting' || previous.activity.kind === 'waiting') {
        return { activity: current, since: previous?.activity.key === current.key ? previous.since : now, next: null };
    }
    if (current.key === previous.activity.key || activityText(current) === activityText(previous.activity)) {
        return { activity: current, since: previous.since, next: null };
    }
    const began = previous.next?.activity.key === current.key ? previous.next.since : now;
    if (now - began >= STEADY_MS) return { activity: current, since: began, next: null };
    return { activity: previous.activity, since: previous.since, next: { activity: current, since: began } };
}

/** What the row of a thought that ended says: how long it took. */
function thoughtLabel(entry: Extract<Entry, { kind: 'thinking' }>): string {
    return entry.duration_ms > 0 ? `Thought for ${formatDuration(Math.max(entry.duration_ms, 1000))}` : 'Thought';
}

/** Whether a comment on the diff sits on this line of this file. */
function commentOn(comment: Pick<DiffComment, 'path' | 'line' | 'side'>, path: string, line: LineSpot): boolean {
    return comment.path === path && comment.line === line.number && comment.side === line.side;
}

/** Whether the line a comment is on is still in the changes: the agent may have undone or moved it since. */
function lineInDiff(files: FileDiff[], comment: Pick<DiffComment, 'path' | 'line' | 'side'>): boolean {
    return files.some((file) => file.hunks.some((hunk) => hunk.lines.some((line) => commentOn(comment, file.path, lineSpot(line)))));
}

/** What a comment's line is called: "line 12", or "removed line 3" for one of the old file. */
function lineName(comment: Pick<DiffComment, 'line' | 'side'>): string {
    return `${comment.side === 'old' ? 'removed line' : 'line'} ${comment.line}`;
}

/** Whether the box to write a comment is open on this line of agent `agentId`'s diff: a box opened on another agent's diff stays there. */
function writingCommentOn(
    draft: { agentId: string; path: string; line: number; side: LineSpot['side'] } | null,
    agentId: string | undefined,
    path: string,
    line: LineSpot,
): boolean {
    return !!draft && draft.agentId === agentId && draft.path === path && draft.line === line.number && draft.side === line.side;
}

/** Where a diff line is, for comments: its number in the new file, or the old one for a removed line. */
function lineSpot(line: Line): LineSpot {
    return line.new_number != null ? { number: line.new_number, side: 'new' } : { number: line.old_number, side: 'old' };
}

/** The follow-up that sends comments on the diff to the agent, each with its file, line and code. */
function commentsMessage(comments: DiffComment[]): string {
    const items = comments.map((comment) => {
        const where = `\`${comment.path}\` ${lineName(comment)}`;
        const code = comment.code.trim() ? ` (\`${comment.code.trim().slice(0, 120)}\`)` : '';
        return `- ${where}${code}: ${comment.text.trim()}`;
    });
    return `Comments on your changes:\n\n${items.join('\n')}\n\nWork on each of them, then say what you changed.`;
}

/** What the status line says of a task whose pull request GitHub merged or closed, which it offers to archive. Null while it's open. */
function pullRequestEnding(agent: Pick<AgentView, 'pull_request' | 'archived'> & { pull_request_watch?: Pick<AgentView['pull_request_watch'], 'state'> }): string | null {
    if (!agent.pull_request || agent.archived) return null;
    const endings: Record<string, string> = { MERGED: 'Its pull request was merged.', CLOSED: 'Its pull request was closed without being merged.' };
    return endings[agent.pull_request_watch?.state ?? ''] ?? null;
}

/** What the new-task composer starts with to run an agent's task again: its project, first message and picks. */
function rerunDraft(agent: AgentView, entries: Entry[] | null | undefined) {
    const first = (entries ?? []).find((entry) => entry.kind === 'user');
    return {
        projectId: agent.project_id,
        text: first?.text ?? agent.title,
        choice: agent.choice ?? null,
        effort: agent.effort ?? null,
        permission: agent.permission_mode ?? null,
        base: agent.base_branch,
        lead: agent.role === 'lead',
    };
}

/** Whether putting `text` in the composer loses something typed or attached there. */
function losesDraft(typed: string | undefined, attached: readonly unknown[] | undefined, text: string): boolean {
    return !!attached?.length || (!!typed?.trim() && typed.trim() !== text.trim());
}

/** What the Lead button does, said under the new-task composer while it's on. */
const LEAD_NOTE =
    "This agent leads a team. It splits the task into parts and starts a worker agent for each, in its own worktree, then merges their work into its branch. You review and merge the lead's branch. Best for big tasks whose parts can be done side by side.";

/**
 * The composer's Templates menu: the saved prompts to start from, and saving what's typed.
 * Without templates it says what they are, since the menu is the only place they show.
 */
function templateMenu(templates: Template[], typed: string, use: (template: Template) => void, save: () => void): MenuEntry[] {
    const saveItem: MenuEntry = { label: 'Save this prompt as a template…', disabled: !typed.trim(), run: save };
    if (!templates.length) {
        return [
            {
                label: typed.trim() ? 'Save what you typed to reuse it later.' : 'Type a prompt, then save it here to reuse it.',
                note: true,
            },
            '-',
            saveItem,
        ];
    }
    return [...templates.map((template) => ({ label: template.name, run: () => use(template) })), '-', saveItem];
}

/** Put a template's prompt in the composer: in place of nothing, or after what's there. */
function insertTemplate(current: string, text: string): string {
    return current.trim() ? `${current.trimEnd()}\n\n${text}` : text;
}

/** An agent's spending against its limit: null without one. `reached` stops it until it's allowed more. */
function budgetState(agent: Pick<AgentView, 'budget_usd' | 'cost_usd'> | null | undefined): { spent: number; budget: number; reached: boolean; label: string } | null {
    const budget = agent?.budget_usd ?? 0;
    if (!agent || !(budget > 0)) return null;
    const spent = agent.cost_usd ?? 0;
    return { spent, budget, reached: spent >= budget, label: `${formatCost(spent)} of ${formatCost(budget)}` };
}

/** Whether the files can go back to before the user message at `index`: Vixen took a snapshot then, and the agent is between turns. */
function canRestore(agent: AgentView | null | undefined, index: number): boolean {
    return !!agent && !agent.archived && ['idle', 'failed'].includes(agent.status) && (agent.checkpoints ?? []).some((checkpoint) => checkpoint.entry === index);
}

/**
 * Whether the reply at `index` is what the agent ended a turn with, rather than words between
 * its tool calls: that one can be rated and redone.
 */
function endsTurn(entries: Entry[], index: number, status: AgentView['status']): boolean {
    const reply = entries[index];
    if (reply?.kind !== 'assistant' || !reply.text.trim()) return false;
    for (const entry of entries.slice(index + 1)) {
        if (entry.kind === 'user' || entry.kind === 'turn_ended') return true;
        if (entry.kind === 'assistant' && entry.text.trim()) return false;
    }
    return status === 'idle' || status === 'failed';
}

/** The user's thumbs up (true) or down (false) on the reply at `index`; null without one. */
function ratingOf(agent: Pick<AgentView, 'ratings'>, index: number): boolean | null {
    return agent.ratings.find((rated) => rated.entry === index)?.good ?? null;
}

/** How messages start that Vixen wrote rather than the user. */
const FROM_VIXEN = ['[Vixen] ', '[Check] ', '[GitHub] ', '[Task] '];

/**
 * What redoing the reply at `index` does: null when it can't be redone. Only the last reply
 * can, between turns, and only when the user asked for it. `restores` says whether files go
 * back first: an agent that is only looking has none.
 */
function redoOf(agent: AgentView | null | undefined, entries: Entry[], index: number): { restores: boolean } | null {
    if (!agent || agent.archived || agent.role === 'reviewer' || !['idle', 'failed'].includes(agent.status)) return null;
    if (!endsTurn(entries, index, agent.status)) return null;
    if (entries.slice(index + 1).some((entry) => entry.kind === 'user' || (entry.kind === 'assistant' && entry.text.trim()))) return null;
    const saved = new Set(agent.checkpoints.map((checkpoint) => checkpoint.entry));
    let asked = false;
    for (let at = index - 1; at >= 0; at--) {
        const entry = entries[at];
        if (entry?.kind === 'turn_ended' && asked) break;
        if (entry?.kind !== 'user') continue;
        if (FROM_VIXEN.some((prefix) => entry.text.startsWith(prefix))) return null;
        asked = true;
        if (saved.has(at)) return { restores: !agent.looking };
    }
    return asked && agent.looking ? { restores: false } : null;
}

/** Whether a new task can start from this one: a review has nothing of its own, and a task still to start or being set up has nothing yet. */
function canFork(agent: AgentView | null | undefined): boolean {
    return !!agent && !agent.archived && agent.role !== 'reviewer' && !['queued', 'preparing'].includes(agent.status);
}

/** Whether a new task can start from before the user message at `index`: Vixen took a snapshot then. It works while the agent does. */
function canForkFrom(agent: AgentView | null | undefined, index: number): boolean {
    return canFork(agent) && (agent?.checkpoints ?? []).some((checkpoint) => checkpoint.entry === index);
}

/** What a fork from before the user message at `index` starts with in its composer: that message, to change and send. */
function forkDraft(entries: Entry[] | undefined, index: number): string {
    const entry = entries?.[index];
    return entry?.kind === 'user' ? entry.text : '';
}

/** The task a fork came from, for its header: its id while it's still there, and its title. */
function forkSource(agent: AgentView | null | undefined, agents: AgentView[]): { id: string | null; title: string } | null {
    const from = agent?.forked_from;
    if (!from) return null;
    const source = agents.find((candidate) => candidate.id === from.agent_id);
    return { id: source?.id ?? null, title: source?.title ?? from.title };
}

/** Forks listed right after the task they came from, when both are in the same list; the rest keep their order. */
function besideSources(families: Family[]): Family[] {
    const ids = new Set(families.map((family) => family.agent.id));
    const sourceOf = (family: Family): string | null => {
        const id = family.agent.forked_from?.agent_id;
        return id && id !== family.agent.id && ids.has(id) ? id : null;
    };
    const placed: Family[] = [];
    const seen = new Set<string>();
    const place = (family: Family): void => {
        if (seen.has(family.agent.id)) return;
        seen.add(family.agent.id);
        placed.push(family);
        families.filter((fork) => sourceOf(fork) === family.agent.id).forEach(place);
    };
    families.filter((family) => !sourceOf(family)).forEach(place);
    // Forks of each other in a loop can't happen, but would still be listed.
    families.forEach(place);
    return placed;
}

/** What the skill and browser tools are called in the conversation. */
const TOOL_LABELS: Record<string, string> = {
    skills_search: 'Find skills',
    skills_read: 'Read skill',
    browser_open: 'Open page',
    browser_size: 'Page size',
    browser_snapshot: 'Read page',
    browser_click: 'Click',
    browser_hover: 'Hover',
    browser_type: 'Type',
    browser_select: 'Choose',
    browser_upload: 'Upload',
    browser_press: 'Press',
    browser_screenshot: 'Screenshot',
    browser_accessibility: 'Accessibility',
    browser_console: 'Console',
    browser_close: 'Close tab',
    github_read: 'Read GitHub',
    github_search: 'Search GitHub',
};

/** A tool's name as the conversation shows it. */
function toolLabel(name: string): string {
    return TOOL_LABELS[name] ?? name;
}

/** "Read, Edit, Bash": each tool once, in the order first used. */
function toolNames(entries: Entry[], indices: number[]): string {
    return [...new Set(indices.flatMap((index) => (entries[index]?.kind === 'tool' ? [toolLabel(entries[index].name)] : [])))].join(', ');
}

/** Every picture in a conversation: the images sent with messages, and the screenshots tools took. */
function imagePaths(entries: Entry[]): string[] {
    return entries.flatMap((entry) => {
        if (entry?.kind === 'user') return entry.images ?? [];
        if (entry?.kind === 'tool' && entry.image) return [entry.image];
        return [];
    });
}

/** Which tool calls a conversation shows, as Settings offers it. */
export type ToolCalls = 'all' | 'hide_successful' | 'hide_all';

/**
 * The entries of a group of tool calls that show: all of them, only the calls that failed, or
 * none. One still running hasn't failed; the status line says what it does.
 */
function shownCalls(entries: Entry[], indices: number[], show: ToolCalls): number[] {
    if (show === 'all') return indices;
    return indices.filter((index) => {
        const entry = entries[index];
        return show === 'hide_successful' && entry?.kind === 'tool' && entry.is_error;
    });
}

/** The screenshots tools took in a group, in order: those of calls that show, and always the ones kept to compare. */
function toolImages(entries: Entry[], indices: number[], show: ToolCalls = 'all'): string[] {
    const shown = new Set(shownCalls(entries, indices, show));
    return indices.flatMap((index) => {
        const entry = entries[index];
        return entry?.kind === 'tool' && entry.image && (shown.has(index) || entry.compared) ? [entry.image] : [];
    });
}

/** Sidebar sections, each newest first. */
function sectionAgents(agents: AgentView[]): Record<'attention' | 'working' | 'ready' | 'settled', AgentView[]> {
    const sections: Record<'attention' | 'working' | 'ready' | 'settled', AgentView[]> = { attention: [], working: [], ready: [], settled: [] };
    for (const agent of agents) {
        if (agent.status === 'needs_you' || (agent.status === 'failed' && agent.unseen)) sections.attention.push(agent);
        else if (agent.status === 'working' || agent.status === 'preparing') sections.working.push(agent);
        else if (agent.unseen) sections.ready.push(agent);
        else sections.settled.push(agent);
    }
    const byRecent = (a: AgentView, b: AgentView) => b.updated_at.localeCompare(a.updated_at);
    Object.values(sections).forEach((list) => list.sort(byRecent));
    return sections;
}

/**
 * Agents with the agents they started (a lead's workers, an author's reviewers, and the
 * workers' own reviewers) under them, in the list's sections. A family goes where its most urgent member belongs.
 * An agent whose parent isn't shown stands on its own.
 */
function sectionFamilies(agents: AgentView[]): Sections {
    const shown = new Set(agents.map((agent) => agent.id));
    const byCreated = (a: AgentView, b: AgentView) => a.created_at.localeCompare(b.created_at);
    const families = agents
        .filter((agent) => !agent.parent_id || !shown.has(agent.parent_id))
        .map((agent) => {
            // A worker's reviewer is the lead's grandchild: every descendant goes in the family.
            const descendants = new Set(goingWith(agents, agent.id).slice(1));
            return { agent, children: agents.filter((child) => descendants.has(child.id)).sort(byCreated) };
        });
    const sections: Sections = { attention: [], working: [], queued: [], ready: [], settled: [], held: [] };
    for (const family of families) {
        const members = [family.agent, ...family.children];
        // Put aside, whatever its status: the hold of a team is on the task at its top.
        if (family.agent.on_hold) sections.held.push(family);
        else if (family.agent.status === 'queued') sections.queued.push(family);
        else if (members.some((agent) => agent.status === 'needs_you' || (agent.status === 'failed' && agent.unseen))) sections.attention.push(family);
        else if (members.some((agent) => agent.status === 'working' || agent.status === 'preparing')) sections.working.push(family);
        // Stopped at the Claude limit, or interrupted and without room yet: it waits to go on, as a queued one does to start.
        else if (members.some((agent) => agent.limit_wait || agent.waits_to_continue)) sections.queued.push(family);
        else if (members.some((agent) => agent.unseen)) sections.ready.push(family);
        else sections.settled.push(family);
    }
    const latest = (family: Family): string =>
        [family.agent, ...family.children]
            .map((agent) => agent.updated_at)
            .sort((a, b) => a.localeCompare(b))
            .at(-1) ?? '';
    Object.values(sections).forEach((list) => list.sort((a, b) => latest(b).localeCompare(latest(a))));
    // Queued tasks start oldest first: list them in that order.
    sections.queued.sort((a, b) => a.agent.created_at.localeCompare(b.agent.created_at));
    sections.held.sort((a, b) => byReturn(a.agent, b.agent));
    for (const key of ['attention', 'working', 'ready', 'settled'] as const) sections[key] = besideSources(sections[key]);
    return sections;
}

/**
 * Where the sidebar puts each family: the ones to look at on top (needing you, done
 * and not yet seen, waiting to start), and the working and settled ones in groups
 * pinned below. A search lists every match on top. The selected agent's family stays
 * in sight: in a closed group it shows on top instead, so a task doesn't vanish into
 * Settled the moment it's looked at. Pinned tasks come before everything, the newest
 * first, and keep their place whatever happens in them, unless they're put on hold: those
 * have a group of their own.
 */
function sidebarLayout(
    sections: Sections,
    searching: boolean,
    selectedId: string | null = null,
    open = { working: true, settled: false },
): { top: Family[]; working: Family[]; settled: Family[]; held: Family[] } {
    const { held, ...others } = sections;
    if (searching)
        return { top: [...sections.attention, ...sections.working, ...sections.queued, ...sections.ready, ...sections.settled, ...held], working: [], settled: [], held: [] };
    const isSelected = (family: Family) => family.agent.id === selectedId || family.children.some((child) => child.id === selectedId);
    const pinned = Object.values(others)
        .flat()
        .filter((family) => family.agent.pinned)
        .sort((a, b) => b.agent.created_at.localeCompare(a.agent.created_at));
    const loose = (families: Family[]) => families.filter((family) => !family.agent.pinned);
    const [working, settled] = [loose(sections.working), loose(sections.settled)];
    const hidden = [...(open.working ? [] : working), ...(open.settled ? [] : settled)].filter(isSelected);
    return {
        top: [...pinned, ...loose([...sections.attention, ...sections.ready, ...sections.queued]), ...hidden],
        working: working.filter((family) => !hidden.includes(family)),
        settled: settled.filter((family) => !hidden.includes(family)),
        held,
    };
}

/**
 * Other agents of the project whose work conflicts with this one's, as of their last turns,
 * with the files that do. Vixen merges both in memory to find out; until it has, or when git
 * couldn't tell, every file both changed counts. A reviewer shares its author's worktree,
 * so it never counts.
 */
function overlaps(agent: AgentView | null | undefined, agents: AgentView[]): { agent: AgentView; files: string[] }[] {
    if (!agent?.changed_files?.length || agent.role === 'reviewer') return [];
    const mine = new Set(agent.changed_files);
    const worktree = agent.worktree;
    const id = agent.id;
    const projectId = agent.project_id;
    return agents
        .filter((other) => other.id !== id && other.project_id === projectId && other.role !== 'reviewer' && other.worktree !== worktree)
        .map((other) => {
            const both = (other.changed_files ?? []).filter((file) => mine.has(file));
            const merged = agent.conflicts?.[other.id];
            return { agent: other, files: both.length && merged ? merged : both };
        })
        .filter((overlap) => overlap.files.length > 0);
}

/** The branch the agent takes in to be up to date: the remote's, such as origin/main, once the local one lags behind it. */
function newestBase(agent: Pick<AgentView, 'newest_base' | 'base_branch'>): string {
    return agent.newest_base || agent.base_branch;
}

/**
 * Files that conflict between the agent and what its base branch gained since it branched off.
 * Until Vixen merged the two in memory, or when git couldn't tell, every file both changed.
 */
function baseClashes(agent: AgentView | null | undefined): string[] {
    if (agent?.base_conflicts) return agent.base_conflicts;
    const theirs = new Set(agent?.base_files ?? []);
    return (agent?.changed_files ?? []).filter((file) => theirs.has(file));
}

/** "a.rs, b.rs and 3 more". */
function fileList(files: string[], shown = 3): string {
    const names = files.slice(0, shown).map((file) => file.split('/').pop());
    const rest = files.length - names.length;
    return rest > 0 ? `${names.join(', ')} and ${rest} more` : names.join(', ');
}

/** Open tasks of a project a new task can follow: it starts once the chosen one is merged. */
function followable(agents: AgentView[], projectId: string): AgentView[] {
    return agents.filter((agent) => agent.project_id === projectId && !agent.parent_id && agent.role !== 'reviewer');
}

/** The task picked to build on, while the composer still shows it as a choice; else none. */
function stackChoiceShown(agents: AgentView[], projectId: string, choice: string | null): string | null {
    return stackable(agents, projectId).some((agent) => agent.id === choice) ? choice : null;
}

/** What discarding a task deletes, as HTML: a branch that was there before the task stays. */
export function discardNote(agent: Pick<AgentView, 'branch' | 'existing_branch'>): string {
    const branch = `<code>${escapeHtml(agent.branch)}</code>`;
    return agent.existing_branch
        ? `Its worktree and changes that aren't committed are deleted. This can't be undone. The branch ${branch} stays, with its commits.`
        : `Its worktree, the branch ${branch} and every change on it are deleted. This can't be undone.`;
}

/** What deleting an archived task deletes, as HTML. */
export function deleteNote(task: Pick<AgentView, 'branch' | 'existing_branch'>): string {
    const branch = `<code>${escapeHtml(task.branch)}</code>`;
    return task.existing_branch
        ? `Its conversation and changes that weren't committed are deleted. This can't be undone. The branch ${branch} stays, with its commits.`
        : `Its branch ${branch}, every change on it and its conversation are deleted. This can't be undone.`;
}

/** A pull request on GitHub that a message links to. */
export interface PullRequestLink {
    url: string;
    number: number;
}

/** The first pull request `text` links to in one of `repositories`, the project's own on GitHub. */
export function pullRequestIn(text: string, repositories: string[]): PullRequestLink | null {
    for (const [, repository, number] of text.matchAll(/https:\/\/github\.com\/([\w.-]+\/[\w.-]+)\/pull\/(\d+)/gi)) {
        const known = repository.toLowerCase();
        if (repositories.includes(known)) return { url: `https://github.com/${known}/pull/${number}`, number: Number(number) };
    }
    return null;
}

/** What the next task's work goes on, for `create_agent`: a pull request's branch, one picked, or neither for a new branch. */
export function workOn(
    link: PullRequestLink | null,
    dismissed: string | null,
    base: string | null,
    onBase: boolean,
    stacked: boolean,
): { pullRequest: string | null; onBranch: string | null } {
    // Building on another task gives it a branch of its own.
    if (stacked) return { pullRequest: null, onBranch: null };
    if (link && link.url !== dismissed) return { pullRequest: link.url, onBranch: null };
    return { pullRequest: null, onBranch: onBase ? base : null };
}

/** The task picked to wait for, while the composer still shows it as a choice; else none. */
function afterChoiceShown(agents: AgentView[], projectId: string, choice: string | null): string | null {
    return followable(agents, projectId).some((agent) => agent.id === choice) ? choice : null;
}

/** Tasks of a project a new task can build on: started by the user, with changes, between turns. */
function stackable(agents: AgentView[], projectId: string): AgentView[] {
    return agents.filter(
        (agent) =>
            agent.project_id === projectId &&
            (agent.role === 'solo' || agent.role === 'lead') &&
            !!agent.base_commit &&
            !agent.looking &&
            (agent.status === 'idle' || agent.status === 'failed'),
    );
}

/** The short label a card shows for what an agent is, if anything. */
function roleLabel(agent: Pick<AgentView, 'role'> | null | undefined): string {
    const labels: Record<string, string> = { lead: 'Lead', worker: 'Worker', reviewer: 'Review' };
    return labels[agent?.role ?? ''] ?? '';
}

/** Agents whose title, branch or project name contains every word of the query. */
function filterAgents(agents: AgentView[], projects: Project[], query: string | null | undefined): AgentView[] {
    const words = String(query ?? '')
        .toLowerCase()
        .split(/\s+/)
        .filter(Boolean);
    if (words.length === 0) return agents;
    return agents.filter((agent) => {
        const project = projects.find((candidate) => candidate.id === agent.project_id)?.name ?? '';
        const haystack = `${agent.title} ${agent.branch} ${project}`.toLowerCase();
        return words.every((word) => haystack.includes(word));
    });
}

/**
 * The projects the project menu lists: those with the latest tasks first, then the rest by
 * name. With a query, only those whose name or folder contains every word of it.
 */
function projectMenu(projects: Project[], agents: Pick<AgentView, 'project_id' | 'updated_at'>[], query: string | null | undefined): Project[] {
    const latest = new Map<string, string>();
    for (const agent of agents) {
        if ((latest.get(agent.project_id) ?? '') < agent.updated_at) latest.set(agent.project_id, agent.updated_at);
    }
    // No project is matched by its name only: its folder is Vixen's own.
    return projects
        .filter((project) => matchesWords(project.scratch ? project.name : `${project.name} ${project.path}`, query))
        .sort((a, b) => Number(!!b.scratch) - Number(!!a.scratch) || (latest.get(b.id) ?? '').localeCompare(latest.get(a.id) ?? '') || a.name.localeCompare(b.name));
}

/** A row of the sidebar's Projects group: the project, and how many tasks it has going. */
export type ProjectRow = { project: Project; tasks: number };

/**
 * The sidebar's Projects group: the user's projects by name, so rows stay put while agents
 * work, each with its tasks (workers and reviewers go with theirs). With a search, only the
 * projects whose name has every word of it.
 */
export function sidebarProjects(projects: Project[], agents: Pick<AgentView, 'project_id' | 'parent_id'>[], query: string | null | undefined): ProjectRow[] {
    return ownProjects(projects)
        .filter((project) => matchesWords(project.name, query))
        .sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base' }))
        .map((project) => ({ project, tasks: agents.filter((agent) => agent.project_id === project.id && !agent.parent_id).length }));
}

/** Whether this is No project, the scratch project chats about no project in particular run in. */
function isScratch(project: Pick<Project, 'scratch'> | null | undefined): boolean {
    return !!project?.scratch;
}

/** The user's own projects, without No project. */
function ownProjects(projects: Project[]): Project[] {
    return projects.filter((project) => !project.scratch);
}

/** The project a new task is for: the one chosen, else the first of the user's, else No project. */
function newTaskProject(projects: Project[], chosen: string | null): Project | null {
    return projects.find((project) => project.id === chosen) ?? ownProjects(projects)[0] ?? projects.find(isScratch) ?? null;
}

/** Whether `text` contains every word of `query`, ignoring case. An empty query matches. */
function matchesWords(text: string, query: string | null | undefined): boolean {
    const haystack = text.toLowerCase();
    return String(query ?? '')
        .toLowerCase()
        .split(/\s+/)
        .filter(Boolean)
        .every((word) => haystack.includes(word));
}

/**
 * Where a composer menu opens from its button, in a window `viewport` pixels tall: upward, as
 * the composer sits low, unless it won't fit there and there's more room below. Never taller than
 * the room it has, so its top or bottom is never cut off by the window.
 */
function menuPlacement(button: { top: number; bottom: number }, viewport: number, natural: number): { up: boolean; maxHeight: number } {
    const gap = 6 + 8; // between the button and the menu, and between the menu and the window's edge
    const above = button.top - gap;
    const below = viewport - button.bottom - gap;
    const up = natural <= above || above >= below;
    return { up, maxHeight: Math.max(0, Math.floor(Math.min(natural, up ? above : below))) };
}

const badgeColors = ['#e2387f', '#7c6cff', '#0ea5e9', '#16a34a', '#d97706', '#9333ea', '#0d9488', '#dc2626'];

/** A small coloured square with two letters, stable per project name. */
function projectBadge(name: string | null | undefined): { letters: string; color: string } {
    const words = String(name ?? '')
        .split(/[\s._-]+/)
        .filter(Boolean);
    const letters = words.length > 1 ? words[0][0] + words[1][0] : (words[0] ?? '?').slice(0, 2);
    let hash = 0;
    for (const char of String(name ?? '')) hash = (hash * 31 + char.charCodeAt(0)) >>> 0;
    return { letters: letters.toUpperCase(), color: badgeColors[hash % badgeColors.length] };
}

/** A line of a change a tool makes to a file. */
export type ChangedLine = { kind: 'added' | 'removed' | 'context'; text: string };

/** What a tool was called with, in parts to read rather than as JSON. */
export type ToolInput = {
    /** What the agent says the call is for. */
    note: string;
    command: string;
    changes: ChangedLine[];
    /** Everything else, each with its name. */
    fields: { name: string; value: string }[];
};

const linesOf = (text: string): string[] => (text === '' ? [] : text.replace(/\n$/, '').split('\n'));

/** The lines that differ between two texts, with the ones they start and end with alike as context. */
function changedLines(before: string, after: string): ChangedLine[] {
    const [old, fresh] = [linesOf(before), linesOf(after)];
    const most = Math.min(old.length, fresh.length);
    let start = 0;
    while (start < most && old[start] === fresh[start]) start++;
    let end = 0;
    while (end < most - start && old.at(-1 - end) === fresh.at(-1 - end)) end++;
    const as = (kind: ChangedLine['kind'], lines: string[]) => lines.map((text) => ({ kind, text }));
    return [
        ...as('context', old.slice(0, start)),
        ...as('removed', old.slice(start, old.length - end)),
        ...as('added', fresh.slice(start, fresh.length - end)),
        ...as('context', old.slice(old.length - end)),
    ];
}

/** The lines of a diff as Codex hands it over. */
function diffLines(diff: string): ChangedLine[] {
    return linesOf(diff).map((line) =>
        line.startsWith('+')
            ? { kind: 'added', text: line.slice(1) }
            : line.startsWith('-')
              ? { kind: 'removed', text: line.slice(1) }
              : { kind: 'context', text: line.replace(/^ /, '') },
    );
}

/** `file_path` as "File path". */
const fieldName = (key: string): string => {
    const words = key.replaceAll('_', ' ').replace(/([a-z])([A-Z])/g, (_, before: string, after: string) => `${before} ${after.toLowerCase()}`);
    return words.charAt(0).toUpperCase() + words.slice(1);
};

/**
 * What a permission card or an opened tool call shows of a tool's input. Nothing in it is left out,
 * so what's allowed is what was read; `summary`, the line already above it, isn't said twice.
 */
function toolInput(input: JsonValue | undefined, summary = ''): ToolInput {
    const shown: ToolInput = { note: '', command: '', changes: [], fields: [] };
    if (input == null) return shown;
    const field = (name: string, value: JsonValue | undefined) => shown.fields.push({ name, value: typeof value === 'string' ? value : JSON.stringify(value, null, 2) });
    if (typeof input !== 'object' || Array.isArray(input)) {
        field('Input', input);
        return shown;
    }
    const rest = new Map(Object.entries(input));
    const take = (key: string): string | null => {
        const value = rest.get(key);
        if (typeof value !== 'string') return null;
        rest.delete(key);
        return value;
    };
    if (typeof rest.get('command') === 'string') {
        const command = take('command') ?? '';
        if (command !== summary) shown.command = command;
        shown.note = take('description') ?? '';
    }
    if (typeof rest.get('old_string') === 'string' && typeof rest.get('new_string') === 'string') {
        shown.changes = changedLines(take('old_string') ?? '', take('new_string') ?? '');
    } else if (typeof rest.get('file_path') === 'string') {
        const [content, diff] = [take('content'), take('diff')];
        shown.changes = [...linesOf(content ?? '').map((text): ChangedLine => ({ kind: 'added', text })), ...diffLines(diff ?? '')];
    }
    const path = rest.get('file_path');
    if (typeof path === 'string' && summary && (path === summary || path.endsWith(`/${summary}`))) rest.delete('file_path');
    for (const [key, value] of rest) if (value !== summary || !summary) field(fieldName(key), value);
    return shown;
}

/** A model the model menu lists, with the provider it's from. */
export type MenuModel = { group: ChoiceGroup; option: ChoiceOption };

/**
 * The models the model menu lists: the chosen provider's, or, while something is typed, every
 * provider's whose name or model matches each word.
 */
function modelMenuModels(groups: ChoiceGroup[], provider: string | null, query: string): MenuModel[] {
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    if (words.length) {
        return groups.flatMap((group) =>
            group.options
                .filter((option) => {
                    const text = `${option.label} ${option.model} ${group.label}`.toLowerCase();
                    return words.every((word) => text.includes(word));
                })
                .map((option) => ({ group, option })),
        );
    }
    const group = groups.find((candidate) => candidate.provider === provider) ?? groups[0];
    return group ? group.options.map((option) => ({ group, option })) : [];
}

/** The provider the model menu opens on: the picked model's, else the first. */
function modelMenuProvider(groups: ChoiceGroup[], value: string): string | null {
    return (groups.find((group) => group.options.some((option) => option.value === value)) ?? groups[0])?.provider ?? null;
}

// ---- Plans ---------------------------------------------------------------------------------

/** The permission mode in which an agent plans first, and the tool it hands its plan over with. */
const PLAN_MODE = 'plan';
const PLAN_TOOL = 'ExitPlanMode' as const;
/** The mode a plan is carried out in when the Settings page's own is Plan; Rust picks the same. */
const AFTER_PLAN = 'auto';

/** A permission card, which for `ExitPlanMode` is a plan. */
export type PermissionEntry = Extract<Entry, { kind: 'permission' }>;

/** A mode the user can pick, as the Settings page lists them. */
export type ModeOption = { value: string; label: string };

/** Whether a conversation entry is a plan an agent handed over. */
function isPlan(entry: Entry | undefined): entry is PermissionEntry & { tool_name: typeof PLAN_TOOL } {
    return entry?.kind === 'permission' && entry.tool_name === PLAN_TOOL;
}

/** A plan's text: as the agent wrote it, or, once approved, as the user left it. */
function planText(input: JsonValue | undefined): string {
    if (input == null || typeof input !== 'object' || Array.isArray(input)) return '';
    return typeof input.plan === 'string' ? input.plan : '';
}

/**
 * The modes an approved plan can be carried out in: every mode but Plan. The one offered first
 * is the Settings page's, the mode the agent would have run in without planning.
 */
function modesAfterPlan(modes: ModeOption[], settingsMode: string): { modes: ModeOption[]; picked: string } {
    const offered = modes.filter((mode) => mode.value !== PLAN_MODE);
    const wanted = settingsMode === PLAN_MODE ? AFTER_PLAN : settingsMode;
    return { modes: offered, picked: offered.some((mode) => mode.value === wanted) ? wanted : (offered[0]?.value ?? AFTER_PLAN) };
}

/** How a plan was answered, for its card; null while it waits for the user. */
function planOutcome(entry: PermissionEntry, modes: ModeOption[]): { label: string; tone: 'approved' | 'revised' | 'closed'; feedback?: string } | null {
    const review = entry.review;
    if (review?.answer === 'approved') {
        const mode = modes.find((option) => option.value === review.mode)?.label ?? review.mode;
        return { label: `Approved${review.edited ? ' as you edited it' : ''} · ${mode}`, tone: 'approved' };
    }
    if (review?.answer === 'revised') return { label: 'Sent back', tone: 'revised', feedback: review.feedback };
    if (entry.decision != null) return { label: 'Not answered: the agent stopped', tone: 'closed' };
    return null;
}

// ---- Questions -----------------------------------------------------------------------------

/** The tool an agent asks the user something with. */
const QUESTION_TOOL = 'ask_user' as const;

/** What an agent asks: the question, what can be picked, and whether more than one can. */
export type Question = { question: string; options: { label: string; description: string }[]; multiple: boolean };

/** An answer while it's given: the labels picked and what's written. */
export type QuestionDraft = { picked: string[]; text: string };

/** Whether a conversation entry is a question an agent asked with `ask_user`. */
function isQuestion(entry: Entry | undefined): entry is PermissionEntry & { tool_name: typeof QUESTION_TOOL } {
    return entry?.kind === 'permission' && entry.tool_name === QUESTION_TOOL;
}

/** The question on a card, from the call's input. */
function questionOf(input: JsonValue | undefined): Question {
    const fields = input != null && typeof input === 'object' && !Array.isArray(input) ? input : {};
    const options = (Array.isArray(fields.options) ? fields.options : []).flatMap((option) => {
        if (option == null || typeof option !== 'object' || Array.isArray(option) || typeof option.label !== 'string') return [];
        return [{ label: option.label, description: typeof option.description === 'string' ? option.description : '' }];
    });
    return { question: typeof fields.question === 'string' ? fields.question : '', options, multiple: fields.multiple === true };
}

/** The labels picked after a click on `label`: it replaces the one before, unless several can be picked. A second click takes it back. */
function togglePicked(question: Question, picked: string[], label: string): string[] {
    if (picked.includes(label)) return picked.filter((other) => other !== label);
    return question.multiple ? [...picked, label] : [label];
}

/** Whether there's an answer to send. */
function hasAnswer(draft: QuestionDraft): boolean {
    return draft.picked.length > 0 || draft.text.trim() !== '';
}

/** How a question ended, for its card; null while it waits for the user. */
function questionOutcome(entry: PermissionEntry): { label: string; tone: 'approved' | 'closed' } | null {
    if (entry.decision == null) return null;
    return entry.answer ? { label: 'Answered', tone: 'approved' } : { label: 'Not answered', tone: 'closed' };
}

/** The plan mode toggled: Plan, or back to the mode it would otherwise run in. */
function togglePlan(current: string, settingsMode: string): string {
    if (current !== PLAN_MODE) return PLAN_MODE;
    return settingsMode === PLAN_MODE ? AFTER_PLAN : settingsMode;
}

export {
    isQuestion,
    questionOf,
    togglePicked,
    hasAnswer,
    questionOutcome,
    PLAN_MODE,
    PLAN_TOOL,
    isPlan,
    planText,
    modesAfterPlan,
    planOutcome,
    togglePlan,
    modelMenuModels,
    modelMenuProvider,
    commentOn,
    lineInDiff,
    lineName,
    writingCommentOn,
    commentsMessage,
    lineSpot,
    pullRequestEnding,
    budgetState,
    insertTemplate,
    LEAD_NOTE,
    templateMenu,
    rerunDraft,
    losesDraft,
    canRestore,
    endsTurn,
    ratingOf,
    redoOf,
    canFork,
    canForkFrom,
    forkDraft,
    forkSource,
    besideSources,
    escapeHtml,
    openInLabel,
    renderMarkdown,
    formatDuration,
    formatCost,
    formatTokens,
    tokenTotal,
    tokenBreakdown,
    contextMeter,
    summarizeWaits,
    savedLabel,
    statusInfo,
    needsAttention,
    firstNeedingAttention,
    groupAgents,
    diffTotals,
    canFinish,
    isBeingReviewed,
    canReview,
    worktreeState,
    branchLine,
    mayChangeFiles,
    runningSetup,
    defaultModelLabel,
    changesView,
    applyEntry,
    replayEntries,
    restoredDraft,
    draftAfterStart,
    oneAtATime,
    upsertById,
    toolInput,
    groupEntries,
    blockOf,
    activity,
    activityText,
    steadyActivity,
    STEADY_MS,
    thoughtLabel,
    toolNames,
    toolLabel,
    toolImages,
    shownCalls,
    imagePaths,
    sectionAgents,
    sectionFamilies,
    sidebarLayout,
    roleLabel,
    followable,
    stackable,
    stackChoiceShown,
    afterChoiceShown,
    overlaps,
    newestBase,
    baseClashes,
    fileList,
    filterAgents,
    projectBadge,
    projectMenu,
    isScratch,
    ownProjects,
    newTaskProject,
    menuPlacement,
    matchesWords,
};

/** A project's name as it reads in a sentence: folders are often lower case, names aren't. */
export function projectTitle(name: string): string {
    return name.charAt(0).toLocaleUpperCase() + name.slice(1);
}

// ---- Copying and removing -------------------------------------------------

/** What a message's Copy button puts on the clipboard: the user's words, or the agent's reply as Markdown. Null for anything else. */
export function copyableText(entry: Entry | undefined): string | null {
    if (entry?.kind !== 'user' && entry?.kind !== 'assistant') return null;
    return entry.text.trim() ? entry.text : null;
}

/** Whether the task merges on its own once ready, the given way: after a review or without one. */
export function mergesWhenReady(agent: Pick<AgentView, 'merge_when_ready'>, review: boolean): boolean {
    const wish = agent.merge_when_ready;
    return !!wish?.on && wish.review === review;
}

/** What the bar says while the task merges on its own: what it waits for. Null when it doesn't. */
export function mergeWhenReadyLabel(agent: Pick<AgentView, 'merge_when_ready' | 'pull_request'>): string | null {
    const wish = agent.merge_when_ready;
    if (!wish?.on) return null;
    if (wish.reviewer) return 'Being reviewed';
    if (agent.pull_request) return 'Merges when green';
    return wish.review ? 'Merges after review' : 'Merges when ready';
}

/** A message the project's check sent the agent starts with this. */
export const CHECK_PREFIX = '[Check] ';

/** A follow-up from the agent that started a task starts with this. */
export const TASK_PREFIX = '[Task] ';

/** How often a project's check may fail in a row, as the project settings offer it. */
export const CHECK_TRIES = [1, 2, 3, 5, 10];

/** A project's choice to start each task's app by itself, as the project settings offer it. */
export const AUTO_START_CHOICES = [
    { value: '', label: 'As in Settings' },
    { value: 'on', label: 'Always' },
    { value: 'off', label: 'Never' },
];

/** The menu value for a project's auto-start setting: none follows the Settings page. */
export function autoStartChoice(setting: boolean | null | undefined): string {
    if (setting === true) return 'on';
    if (setting === false) return 'off';
    return '';
}

/** The project's auto-start setting for a menu value. */
export function autoStartSetting(choice: string): boolean | null {
    if (choice === 'on') return true;
    if (choice === 'off') return false;
    return null;
}

/** The check Vixen guessed from the project's test runner, offered while the field holds something else. */
export function checkOffer(current: string, suggested: string | null | undefined): string | null {
    if (!suggested?.trim() || current.trim() === suggested.trim()) return null;
    return suggested.trim();
}

/** Whether an agent's reply is still being written: the last entry while it works. It gets its Copy button once it ends. */
export function isLiveReply(entries: Entry[], index: number, status: AgentView['status']): boolean {
    return entries[index]?.kind === 'assistant' && index === entries.length - 1 && status === 'working';
}

// ---- Following the conversation -------------------------------------------

/** How close to the bottom, in pixels, counts as reading the newest text. */
export const AT_BOTTOM_PX = 24;

/**
 * Whether the conversation keeps scrolling to new text after the reader scrolled from `previousTop`
 * to `top`: scrolling up stops it, and coming back down to the bottom starts it again.
 */
export function followsAfterScroll(following: boolean, previousTop: number, top: number, fromBottom: number): boolean {
    if (fromBottom <= AT_BOTTOM_PX) return true;
    if (top < previousTop) return false;
    return following;
}

/** Whether the reader is far enough up to offer a way back to the newest text: more than a screenful, of `height` pixels. */
export function isFarUp(fromBottom: number, height: number): boolean {
    return height > 0 && fromBottom > height;
}

/** The tasks that go when `id` is discarded or deleted: it, and the agents it started, theirs too. */
export function goingWith(agents: Pick<AgentView, 'id' | 'parent_id'>[], id: string): string[] {
    const going = [id];
    for (let at = 0; at < going.length; at++) {
        for (const agent of agents) if (agent.parent_id === going[at] && !going.includes(agent.id)) going.push(agent.id);
    }
    return going;
}

/** How a task being removed shows while Vixen clears it away: what is said, by whether it's archived. */
export function removingLabel(archived: boolean): string {
    return archived ? 'Deleting' : 'Discarding';
}

/** Where “merge” puts a task's work: its lead's branch, or the branch of the task it builds on. */
export interface MergeWording {
    /** The finish menus' item. */
    menu: string;
    title: string;
    button: string;
    /** Into what, as a sentence's end, such as “the task it builds on, “Add login””. */
    into: string;
    /** What it's merged into is pushed too. */
    pushes: boolean;
}

/**
 * Null for a task of its own, unless it's merged `here`, as no pull request can be made for it:
 * then into its base branch, which is pushed too if it `pushes`.
 */
export function mergeWording(
    agent: Pick<AgentView, 'role' | 'stacked_on' | 'base_branch'>,
    agents: Pick<AgentView, 'id' | 'title' | 'branch'>[],
    here = false,
    pushes = false,
): MergeWording | null {
    if (agent.role === 'worker') {
        return { menu: 'Commit & Merge into Lead', title: 'Commit & merge into lead', button: 'Commit & merge', into: "its lead's branch", pushes: false };
    }
    const below = agent.stacked_on ? agents.find((candidate) => candidate.id === agent.stacked_on && candidate.branch === agent.base_branch) : undefined;
    const button = 'Commit & merge';
    if (below)
        return { menu: 'Commit & Merge into the Task Below', title: 'Commit & merge into the task below', button, into: `“${below.title}”, which it builds on`, pushes: false };
    if (!here || agent.role === 'reviewer') return null;
    return { menu: `Commit & Merge into ${agent.base_branch}`, title: `Commit & merge into ${agent.base_branch}`, button, into: 'its base branch', pushes };
}

/** Where a task's app is, as its row says it: in short, and whole in the tooltip. Null without an app of its own. */
export function appAddress(agent: Pick<AgentView, 'app_url' | 'app_needs_restart'>): { short: string; title: string } | null {
    if (!agent.app_url) return null;
    const host = agent.app_url.replace(/^https?:\/\//, '');
    // The plain address is the same for every task but for its port.
    const short = agent.app_url.startsWith('https:') ? host.replace(/:\d+$/, '') : host.replace(/^[^:]*/, '');
    return agent.app_needs_restart ? { short: 'Needs a restart', title: `Restart the app to use ${agent.app_url}` } : { short, title: agent.app_url };
}
