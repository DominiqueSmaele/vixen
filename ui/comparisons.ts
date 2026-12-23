// The Before and after view: each page a task changed the look of, with its after picture over
// its before and a slider between them. Uses escapeHtml from app.ts; agents.ts draws it in the
// task's pane and fills in the pictures.

import { escapeHtml } from './app.ts';
import * as Comparisons from './comparisons-logic.ts';
import type { Comparison } from './comparisons-logic.ts';

/** Where the user left each slider, by task and page, so a redraw keeps it. */
const splits = new Map<string, number>();

function pictureHtml(path: string, label: string): string {
    return `<img data-attachment="${escapeHtml(path)}" alt="${escapeHtml(label)}" draggable="false" />`;
}

function comparisonHtml(comparison: Comparison): string {
    const { key, page, before, after } = comparison;
    const missing = Comparisons.missingNote(comparison);
    const single = before ?? after ?? '';
    const pictures =
        before && after
            ? `
            <div class="compare-stage" data-compare="${escapeHtml(key)}">
                <div class="compare-before">${pictureHtml(before, `${page}, before`)}</div>
                <div class="compare-after">${pictureHtml(after, `${page}, after`)}</div>
                <div class="compare-line" aria-hidden="true"><span class="compare-handle"><svg viewBox="0 0 24 24"><path d="m9 7-5 5 5 5M15 7l5 5-5 5"/></svg></span></div>
                <input class="compare-range" type="range" min="0" max="100" step="0.5" value="${Comparisons.START}" aria-label="${escapeHtml(`${page}: how much of the before picture shows`)}" />
            </div>`
            : `<div class="compare-stage">${pictureHtml(single, page)}</div>`;
    return `
        <section class="compare">
            <header class="compare-head">
                <span class="compare-side">${before ? 'Before' : ''}</span>
                <h3 class="compare-page" title="${escapeHtml(page)}">${escapeHtml(page)}${missing ? `<span class="compare-missing">${missing}</span>` : ''}</h3>
                <span class="compare-side">${after ? 'After' : ''}</span>
            </header>
            ${pictures}
        </section>`;
}

function showSplit(stage: HTMLElement, value: number): void {
    stage.style.setProperty('--split', `${value}%`);
}

/** Draw the pages of task `id` in `body`, each slider where the user left it. */
export function drawComparisons(body: HTMLElement, id: string, list: Comparison[]): void {
    const scroll = body.scrollTop;
    const focused = document.activeElement?.closest<HTMLElement>('[data-compare]')?.dataset.compare;
    body.innerHTML = `<div class="comparisons">${list.map(comparisonHtml).join('')}</div>`;
    body.querySelectorAll<HTMLElement>('[data-compare]').forEach((stage) => {
        const range = stage.querySelector<HTMLInputElement>('.compare-range');
        if (!range) return;
        const place = `${id}:${stage.dataset.compare}`;
        range.value = String(splits.get(place) ?? Comparisons.START);
        showSplit(stage, range.valueAsNumber);
        range.addEventListener('input', () => {
            splits.set(place, range.valueAsNumber);
            showSplit(stage, range.valueAsNumber);
        });
        if (stage.dataset.compare === focused) range.focus({ preventScroll: true });
    });
    body.scrollTop = scroll;
}
