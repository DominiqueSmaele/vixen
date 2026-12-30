/**
 * Side questions: a small conversation floating over the open task, asked with /btw or the button
 * in its message box. A separate agent answers, so the task goes on undisturbed.
 * Uses $, need, call, closest, escapeHtml, pageCovered, showDialog, state and toast from app.ts.
 */

import * as Agents from './agents-logic.ts';
import { agentIcons, agentState, answerOnce, autosize, elementFrom, loadTranscript, markdownOf, openAgent, selectAgent, toolInputHtml } from './agents.ts';
import { $, call, closest, escapeHtml, need, pageCovered, showDialog, state, toast } from './app.ts';
import { limitLine } from './spending-limit-logic.ts';
import type { AgentView } from './rust/AgentView.ts';
import type { Entry } from './rust/Entry.ts';
import { sendHint, sendsMessage } from './sending.ts';
import * as Side from './side-logic.ts';
import { isStopping, stopAgent } from './stopping.ts';

const sideState = {
    /** The side conversations; the task list doesn't have them. */
    sides: [] as AgentView[],
    /** The task whose side conversation is open; it shows while that task does. */
    openFor: null as string | null,
    /** What is typed in each task's overlay, by the task's id. */
    drafts: {} as Record<string, string>,
    /** Tasks with a question on its way, with that question. */
    asking: new Map<string, string>(),
    /** Conversations being loaded. */
    loading: new Set<string>(),
    /** Side conversations being kept or deleted. */
    leaving: new Set<string>(),
};

/** What the overlay shows now, so a redraw only replaces what changed. */
const shown = { for: null as string | null, head: '', status: '', blocks: [] as string[] };

// ---- What agents.ts tells and asks -------------------------------------------------------

/** Take the side conversations out of a list of agents, and give the tasks. */
export function takeSides(agents: AgentView[]): AgentView[] {
    const { tasks, sides } = Side.splitSides(agents);
    sideState.sides = sides;
    return tasks;
}

/** An agent changed. True when it's a side conversation, which the task list leaves out. */
export function sideChanged(agent: AgentView): boolean {
    if (agent.side_of) {
        sideState.sides = Agents.upsertById(sideState.sides, agent);
        renderSide();
        return true;
    }
    // Kept, or its task went: it's a task from now on.
    const was = sideState.sides.find((side) => side.id === agent.id);
    if (was) letGo(was, true);
    return false;
}

/** An agent was deleted, maybe a side conversation. */
export function sideRemoved(id: string): void {
    const was = sideState.sides.find((side) => side.id === id);
    if (was) letGo(was, false);
}

/** The task a side conversation is beside, or null when `id` isn't one. */
export function taskOfSide(id: string): string | null {
    return sideState.sides.find((side) => side.id === id)?.side_of ?? null;
}

/** A task with what its side conversation spent added, as its spending limit counts it. */
export function withSideSpending(task: AgentView): AgentView {
    return Side.withSides(task, sideState.sides);
}

/** The button in a task's message box that opens its side conversation. */
export function sideButtonHtml(task: AgentView): string {
    const news = Side.sideNews(Side.sideBeside(sideState.sides, task.id));
    const open = sideState.openFor === task.id;
    const title = news ?? 'Ask a side question (/btw)';
    return `<button type="button" class="icon-button side-button ${open ? 'active' : ''}" data-action="side" aria-expanded="${open}" title="${title}" aria-label="${title}">${agentIcons.chat}${news ? '<span class="side-dot"></span>' : ''}</button>`;
}

/** A mark on a task's card while its side conversation has something for the user. */
export function sideHint(task: AgentView): string {
    const news = Side.sideNews(Side.sideBeside(sideState.sides, task.id));
    return news ? `<span class="side-hint" title="${news}">${agentIcons.chat}</span>` : '';
}

/** Take a side conversation away from its task; what was being typed goes along when it's kept. */
function letGo(side: AgentView, kept: boolean): void {
    sideState.sides = sideState.sides.filter((other) => other.id !== side.id);
    const task = side.side_of ?? '';
    if (kept && sideState.drafts[task]) {
        agentState.drafts[side.id] = sideState.drafts[task];
        delete sideState.drafts[task];
    }
    // One with a question on its way stays open: that question starts a new conversation.
    if (sideState.openFor === task && !sideState.asking.has(task)) sideState.openFor = null;
    renderSide();
}

// ---- Opening and asking --------------------------------------------------------------------

/** Open the side conversation over `task`, asking `question` in it if there is one. */
export function openSide(task: AgentView, question = ''): void {
    sideState.openFor = task.id;
    renderSide();
    focusBox();
    if (question) void ask(task.id, question);
}

/** The button: open the side conversation, or hide it again. */
export function toggleSide(task: AgentView): void {
    if (sideState.openFor === task.id) hideSide();
    else openSide(task);
}

/** Hide the overlay; its agent goes on. */
function hideSide(): void {
    sideState.openFor = null;
    renderSide();
    $<HTMLTextAreaElement>('#agent-input')?.focus();
}

/** Escape hides the overlay, unless the key was meant for something over it or for the terminal. */
export function escapeSide(event: KeyboardEvent): void {
    if (event.defaultPrevented || event.isComposing || state.view !== 'agents' || !shownTask() || pageCovered() || closest(event, '.terminal-panel')) return;
    event.preventDefault();
    hideSide();
}

/** Send a question. One that can't go is put back in the overlay's box. */
async function ask(taskId: string, question: string): Promise<void> {
    if (!question.trim()) return;
    // One at a time, so questions stay in order; this one waits in the box.
    if (sideState.asking.has(taskId)) {
        putBack(taskId, question);
        return;
    }
    sideState.asking.set(taskId, question);
    renderSide();
    try {
        const side = await call<AgentView>('ask_side', { id: taskId, question });
        // Events tell what happened since, so what they brought is newer than this answer.
        const known = [...sideState.sides, ...agentState.agents].some((agent) => agent.id === side.id);
        if (!known) sideChanged(side);
    } catch {
        putBack(taskId, question);
    } finally {
        sideState.asking.delete(taskId);
        renderSide();
    }
}

function putBack(taskId: string, question: string): void {
    sideState.drafts[taskId] = Agents.restoredDraft(question, sideState.drafts[taskId] ?? '');
    showDraft(taskId);
}

/** Show what's typed for a task in the overlay's box, if that is the one open. */
function showDraft(taskId: string): void {
    const box = $<HTMLTextAreaElement>('#side-input');
    if (!box || shown.for !== taskId) return;
    box.value = sideState.drafts[taskId] ?? '';
    autosize(box);
}

function focusBox(): void {
    $<HTMLTextAreaElement>('#side-input')?.focus();
}

/** Do something that takes the side conversation away, once at a time. */
async function leave(side: AgentView, how: () => Promise<void>): Promise<void> {
    if (sideState.leaving.has(side.id)) return;
    sideState.leaving.add(side.id);
    renderSide();
    // On an error, which call() shows, the conversation stays as it was.
    await how().catch(() => {});
    sideState.leaving.delete(side.id);
    renderSide();
}

function keep(side: AgentView): Promise<void> {
    return leave(side, async () => {
        const task = await call<AgentView>('keep_side', { id: side.id });
        // Its event mostly came first; without it the task wouldn't be there to open.
        if (sideState.sides.some((other) => other.id === task.id)) sideChanged(task);
        if (!agentState.agents.some((agent) => agent.id === task.id)) agentState.agents = [...agentState.agents, task];
        await selectAgent(task.id);
    });
}

async function remove(side: AgentView): Promise<void> {
    const result = await showDialog({
        title: 'Delete this side conversation?',
        body: '<p class="dialog-text">Your task goes on. This can’t be undone.</p>',
        actions: [
            { label: 'Cancel', value: null },
            { label: 'Delete', value: 'delete', className: 'button-danger' },
        ],
    });
    // It may have become a task while the dialog was open, and a task isn't deleted from here.
    if (!result || !taskOfSide(side.id)) return;
    await leave(side, async () => {
        const warning = await call<string | null>('discard_agent', { id: side.id });
        if (warning) toast(warning);
    });
}

// ---- Drawing ----------------------------------------------------------------------------------

/** The task whose side conversation is on screen, or null when none is. */
function shownTask(): AgentView | null {
    const task = openAgent();
    return task && task.id === sideState.openFor ? task : null;
}

/** Bring the overlay and the button up to date with the open task. */
export function renderSide(): void {
    const task = openAgent();
    const slot = $('#side-slot');
    const button = task ? sideButtonHtml(task) : '';
    if (slot && slot.innerHTML !== button) slot.innerHTML = button;

    const overlay = need('#side-chat');
    const over = shownTask();
    overlay.hidden = !over;
    if (!over) {
        shown.for = null;
        return;
    }
    if (shown.for !== over.id) {
        overlay.innerHTML = `
            <header class="side-chat-head" id="side-head"></header>
            <div class="side-chat-body" id="side-body"></div>
            <div id="side-status"></div>
            <form class="composer" id="side-composer">
                <textarea id="side-input" rows="1" aria-label="Side question" spellcheck="false"></textarea>
                <button class="send-button" type="submit" ${sendHint('title', 'Ask ({key})')}>${agentIcons.send}</button>
            </form>`;
        Object.assign(shown, { for: over.id, head: '', status: '', blocks: [] });
        showDraft(over.id);
    }
    const side = Side.sideBeside(sideState.sides, over.id);
    if (side && !agentState.transcripts[side.id]) void load(side.id);
    drawHead(side);
    drawConversation(over, side);
    drawStatus(over, side);
    const box = $<HTMLTextAreaElement>('#side-input');
    if (box) box.placeholder = side ? 'Ask a follow-up…' : 'Ask a quick question…';
    markSideSeen();
}

/** The side conversation's `entry` came in: redraw it if it's on screen. */
export function sideEntryCame(id: string): void {
    const task = taskOfSide(id);
    if (task && task === shown.for) renderSide();
}

async function load(id: string): Promise<void> {
    if (sideState.loading.has(id)) return;
    sideState.loading.add(id);
    try {
        const entries = await loadTranscript(id);
        // Deleted while it loaded: nothing is left to show it.
        if (taskOfSide(id)) agentState.transcripts[id] = entries;
    } catch {
        // call() showed why. Opening the conversation again loads it again.
        return;
    } finally {
        sideState.loading.delete(id);
    }
    renderSide();
}

function drawHead(side: AgentView | null): void {
    const head = $('#side-head');
    const leaving = side && sideState.leaving.has(side.id) ? 'disabled' : '';
    const html = `
        <span class="side-chat-icon" aria-hidden="true">${agentIcons.chat}</span>
        <span class="side-chat-title">Side question</span>
        ${side && side.cost_usd > 0 ? `<span class="side-chat-cost" title="Counts towards the task’s cost">${escapeHtml(Agents.formatCost(side.cost_usd))}</span>` : ''}
        ${
            side
                ? `<button type="button" class="button" data-side="keep" title="Go on with this as a separate task" ${leaving}>Keep as Task</button>
                   <button type="button" class="icon-button" data-side="delete" title="Delete this side conversation" aria-label="Delete this side conversation" ${leaving}>${agentIcons.trash}</button>`
                : ''
        }
        <button type="button" class="icon-button" data-side="hide" title="Hide (Esc)" aria-label="Hide the side question">${agentIcons.cross}</button>`;
    if (!head || html === shown.head) return;
    head.innerHTML = html;
    shown.head = html;
}

function drawConversation(task: AgentView, side: AgentView | null): void {
    const body = $('#side-body');
    if (!body) return;
    const entries = side ? (agentState.transcripts[side.id] ?? []) : [];
    const blocks = entries.map((entry) => entryHtml(entry).trim() || '<div hidden></div>');
    const asking = sideState.asking.get(task.id);
    // The first question shows at once; later ones come with the conversation itself.
    if (!side && asking) blocks.push(userHtml(asking));
    if (!side && !asking) blocks.push('<p class="side-chat-empty">It knows this task, but never interrupts or changes it.</p>');
    const atEnd = body.scrollHeight - body.scrollTop - body.clientHeight < 24;
    const isNew = shown.blocks.length === 0;
    blocks.forEach((html, position) => {
        const block = body.children[position];
        if (!block) body.append(elementFrom(html));
        else if (shown.blocks[position] !== html) block.replaceWith(elementFrom(html));
    });
    while (body.children.length > blocks.length) body.lastElementChild?.remove();
    shown.blocks = blocks;
    if (atEnd || isNew) body.scrollTop = body.scrollHeight;
}

function userHtml(text: string): string {
    return `<div class="message-user"><div class="message-user-body"><div class="bubble">${escapeHtml(text)}</div></div></div>`;
}

function entryHtml(entry: Entry | undefined): string {
    switch (entry?.kind) {
        case 'user':
            return userHtml(entry.text);
        case 'assistant':
            return entry.text.trim() ? `<div class="markdown">${markdownOf(entry)}</div>` : '';
        case 'tool':
            return `<div class="side-chat-tool ${entry.is_error ? 'error' : ''}" title="${escapeHtml(entry.summary)}">${agentIcons.tools[entry.name] ?? agentIcons.tools.default}<span>${escapeHtml(Agents.toolLabel(entry.name))}</span> <code>${escapeHtml(entry.summary)}</code></div>`;
        case 'permission':
            return permissionHtml(entry);
        case 'notice':
            return `<div class="notice ${entry.is_error ? 'error' : ''}">${escapeHtml(entry.text)}</div>`;
        default:
            return '';
    }
}

function permissionHtml(entry: Extract<Entry, { kind: 'permission' }>): string {
    const decided = entry.decision !== null;
    const request = escapeHtml(entry.request_id);
    return `
        <div class="permission ${decided ? 'decided' : ''}">
            <div class="permission-head">
                <span class="permission-icon">${agentIcons.shield}</span>
                <span>Allow <strong>${escapeHtml(entry.tool_name)}</strong>?</span>
                ${decided ? `<span class="permission-decision ${entry.decision ? 'allowed' : 'denied'}">${entry.decision ? 'Allowed' : 'Denied'}</span>` : ''}
            </div>
            ${toolInputHtml(Agents.toolInput(entry.input))}
            ${
                decided
                    ? ''
                    : `<div class="permission-actions">
                           <button type="button" class="button" data-side-permission="${request}" data-allow="false">Deny</button>
                           <button type="button" class="button button-primary" data-side-permission="${request}" data-allow="true">Allow</button>
                       </div>`
            }
        </div>`;
}

function drawStatus(task: AgentView, side: AgentView | null): void {
    const line = $('#side-status');
    const limitReached = Agents.budgetState(withSideSpending(task))?.reached ?? false;
    const limit = limitLine(side ?? task, state.spending?.reached, limitReached);
    const stop = side ? '<button type="button" class="link-button" data-side="stop">Stop</button>' : '';
    let html = '';
    const standing = Side.sideStanding(side, sideState.asking.has(task.id), limitReached || !!limit);
    switch (side && isStopping(side.id) && (standing === 'working' || standing === 'asks') ? 'stopping' : standing) {
        case 'stopping':
            html = '<div class="status-line"><span class="spinner"></span> Stopping…</div>';
            break;
        case 'working':
            html = `<div class="status-line"><span class="spinner"></span> Looking into it…${stop}</div>`;
            break;
        case 'asks':
            html = `<div class="status-line attention">${agentIcons.shield} Waiting for your approval above${stop}</div>`;
            break;
        case 'limit':
            html = `<div class="status-line attention">${agentIcons.coin} ${escapeHtml(limit?.text ?? 'The task reached its spending limit.')}</div>`;
            break;
        case 'failed':
            html = `<div class="status-line error">${agentIcons.alert} It stopped with an error.<button type="button" class="link-button" data-side="continue">Try again</button></div>`;
            break;
        case 'waits':
            html = `<div class="status-line">${agentIcons.clock} ${escapeHtml(side?.limit_wait ? Agents.limitWaitLabel(side.limit_wait) : '')}</div>`;
            break;
        case 'interrupted':
            html = `<div class="status-line">${agentIcons.clock} Vixen closed before it finished.<button type="button" class="link-button" data-side="continue">Continue</button></div>`;
            break;
        default:
    }
    if (!line || html === shown.status) return;
    line.innerHTML = html;
    shown.status = html;
}

/** An answer on screen, with Vixen in front, is seen. */
export function markSideSeen(): void {
    const task = shownTask();
    const side = task && Side.sideBeside(sideState.sides, task.id);
    if (!side?.unseen || state.view !== 'agents' || !document.hasFocus()) return;
    sideState.sides = Agents.upsertById(sideState.sides, { ...side, unseen: false });
    call('mark_agent_seen', { id: side.id }).catch(() => {});
    renderSide();
}

export function initSide(): void {
    const overlay = need('#side-chat');
    overlay.addEventListener('click', (event) => {
        const button = closest<HTMLButtonElement>(event, '[data-side], [data-side-permission]');
        const side = Side.sideBeside(sideState.sides, shown.for);
        if (!button) return;
        if (button.dataset.side === 'hide') hideSide();
        if (!side) return;
        const requestId = button.dataset.sidePermission;
        if (requestId) {
            const allow = button.dataset.allow === 'true';
            void answerOnce(`${side.id}:${requestId}`, () => call('answer_permission', { id: side.id, requestId, allow }));
        }
        if (button.dataset.side === 'stop') void stopAgent(side.id, renderSide);
        if (button.dataset.side === 'continue') call('continue_agent', { id: side.id }).catch(() => {});
        if (button.dataset.side === 'keep') void keep(side);
        if (button.dataset.side === 'delete') void remove(side);
    });
    overlay.addEventListener('input', (event) => {
        const box = event.target;
        if (!(box instanceof HTMLTextAreaElement) || !shown.for) return;
        sideState.drafts[shown.for] = box.value;
        autosize(box);
    });
    overlay.addEventListener('keydown', (event) => {
        if (!(event.target instanceof HTMLTextAreaElement) || !sendsMessage(event)) return;
        event.preventDefault();
        event.target.form?.requestSubmit();
    });
    overlay.addEventListener('submit', (event) => {
        event.preventDefault();
        const task = shown.for;
        // While a question is on its way, the next stays in the box.
        if (!task || sideState.asking.has(task)) return;
        const question = sideState.drafts[task] ?? '';
        if (!question.trim()) return;
        sideState.drafts[task] = '';
        showDraft(task);
        void ask(task, question);
    });
}
