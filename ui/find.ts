// The find bar over a task's conversation. It searches what is on screen, and marks what it finds
// with the browser's highlights, which leave the conversation's own elements alone.

import * as Title from './title-logic.ts';

/** The elements text reads on in: a match never runs from one of these into the next. */
const BLOCKS = 'p, li, pre, td, th, h1, h2, h3, h4, h5, h6, summary, button, div';

type Find = { taskId: string; bar: HTMLElement; input: HTMLInputElement; ranges: Range[]; current: number };

let find: Find | null = null;
/** Told when the conversation scrolls to a match, so it stops following the latest message. */
let onJump = () => {};

const BAR = `
    <input class="input" type="text" placeholder="Find in conversation" aria-label="Find in conversation" spellcheck="false">
    <span class="find-count" role="status"></span>
    <button type="button" class="icon-button" data-find="previous" title="Previous match (⇧Enter)"><svg viewBox="0 0 24 24"><path d="m6 15 6-6 6 6"/></svg></button>
    <button type="button" class="icon-button" data-find="next" title="Next match (Enter)"><svg viewBox="0 0 24 24"><path d="m6 9 6 6 6-6"/></svg></button>
    <button type="button" class="icon-button" data-find="close" title="Close (Esc)"><svg viewBox="0 0 24 24"><path d="M6 6l12 12M18 6 6 18"/></svg></button>`;

/** Open the find bar over the conversation of `taskId`, or go back to it when it's open. */
export function openFind(taskId: string, jumped: () => void): void {
    onJump = jumped;
    if (find?.taskId !== taskId) {
        closeFind();
        const bar = document.createElement('div');
        bar.className = 'find-bar';
        bar.setAttribute('role', 'search');
        bar.innerHTML = BAR;
        const input = bar.querySelector('input');
        if (!input) return;
        find = { taskId, bar, input, ranges: [], current: -1 };
        input.addEventListener('input', () => search(true));
        bar.addEventListener('keydown', onKey);
        bar.addEventListener('click', (event) => {
            const button = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-find]') : null;
            if (button?.dataset.find === 'close') closeFind();
            else if (button) step(button.dataset.find === 'next' ? 1 : -1);
        });
    }
    refreshFind(taskId);
    find?.input.select();
}

export function closeFind(): void {
    if (!find) return;
    const hadFocus = find.bar.contains(document.activeElement);
    find.bar.remove();
    find = null;
    mark();
    if (hadFocus) document.querySelector<HTMLElement>('#agent-input')?.focus();
}

/** Search again once the conversation of `taskId` was drawn, putting the bar back if it went with the old page. */
export function refreshFind(taskId: string): void {
    if (find?.taskId !== taskId) return;
    if (!find.bar.isConnected) document.querySelector('.agent-stage')?.append(find.bar);
    search(false);
}

function onKey(event: KeyboardEvent): void {
    if (event.isComposing || (event.key !== 'Enter' && event.key !== 'Escape')) return;
    // A focused button does what it says on Enter.
    if (event.key === 'Enter' && event.target instanceof HTMLButtonElement) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.key === 'Escape') closeFind();
    else step(event.shiftKey ? -1 : 1);
}

function step(by: 1 | -1): void {
    if (!find) return;
    find.current = Title.stepMatch(find.current, find.ranges.length, by);
    mark();
    jump();
}

/** Find what is typed. A new search starts at the first match; the same one keeps its place. */
function search(fresh: boolean): void {
    if (!find) return;
    find.ranges = rangesOf(find.input.value);
    find.current = fresh ? 0 : Math.max(find.current, 0);
    find.current = Math.min(find.current, find.ranges.length - 1);
    mark();
    if (fresh) jump();
}

function rangesOf(query: string): Range[] {
    const transcript = document.querySelector('#agent-body .transcript');
    if (!transcript || !query.trim()) return [];
    // The texts of each block together, so a match may run through a bold word or a link.
    const runs: { block: Element | null; nodes: Text[] }[] = [];
    const walker = document.createTreeWalker(transcript, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
        const node = walker.currentNode;
        if (!(node instanceof Text) || !node.parentElement?.checkVisibility()) continue;
        const block = node.parentElement.closest(BLOCKS);
        const last = runs.at(-1);
        if (last && last.block === block) last.nodes.push(node);
        else runs.push({ block, nodes: [node] });
    }
    return runs.flatMap(({ nodes }) =>
        Title.matchesIn(
            nodes.map((node) => node.data),
            query,
        ).flatMap(({ start, end }) => {
            const [from, to] = [nodes[start.text], nodes[end.text]];
            if (!from || !to) return [];
            const range = document.createRange();
            range.setStart(from, start.offset);
            range.setEnd(to, end.offset);
            return [range];
        }),
    );
}

/** Mark every match, the current one stronger, and say how many there are. */
function mark(): void {
    const current = find?.ranges[find.current];
    if (find) {
        const count = find.bar.querySelector('.find-count');
        if (count) count.textContent = Title.matchCount(find.input.value, find.current, find.ranges.length);
        find.bar.querySelectorAll<HTMLButtonElement>('[data-find="next"], [data-find="previous"]').forEach((button) => (button.disabled = !current));
    }
    // Safari before 17.2 has no highlights: matches are only scrolled to there.
    if (!('highlights' in CSS)) return;
    CSS.highlights.set('find', new Highlight(...(find?.ranges ?? [])));
    const strong = new Highlight(...(current ? [current] : []));
    strong.priority = 1;
    CSS.highlights.set('find-current', strong);
}

/** Scroll the conversation to the current match. */
function jump(): void {
    const range = find?.ranges[find.current];
    const body = document.querySelector('#agent-body');
    if (!range || !body) return;
    onJump();
    // Sideways first, for a match far along a line of code.
    range.startContainer.parentElement?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    const [match, view] = [range.getBoundingClientRect(), body.getBoundingClientRect()];
    body.scrollTop += match.top - view.top - view.height / 2;
}
