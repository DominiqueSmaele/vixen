// The Before and after view: each page a task changed the look of, its two pictures on top of each
// other under a slider. Uses escapeHtml from app.ts; agents.ts draws it in the task's pane and
// fills in the pictures.

import { escapeHtml } from './app.ts';
import * as Comparisons from './comparisons-logic.ts';
import type { Comparison } from './comparisons-logic.ts';
import type { Side } from './rust/Side.ts';

/** Where the user left each slider, by task and page, so a redraw keeps it. */
const splits = new Map<string, number>();

function pictureHtml(path: string, page: string, side: Side): string {
    const label = Comparisons.sideLabel(side);
    return `
        <figure class="compare-${side}">
            <figcaption class="compare-tag ${side}">${label}</figcaption>
            <div class="compare-picture"><img data-attachment="${escapeHtml(path)}" alt="${escapeHtml(`${page}, ${label.toLowerCase()}`)}" draggable="false" /></div>
        </figure>`;
}

function comparisonHtml(comparison: Comparison): string {
    const { key, page, before, after } = comparison;
    const [size, width] = [Comparisons.sizeLabel(comparison), Comparisons.widthOf(comparison)];
    const pictures = (before ? pictureHtml(before, page, 'before') : '') + (after ? pictureHtml(after, page, 'after') : '');
    return `
        <section class="compare" data-page="${escapeHtml(key)}"${width ? ` style="--shown-width: ${width}px"` : ''}>
            <header class="compare-head">
                <h3 class="compare-page" title="${escapeHtml(page)}">${escapeHtml(page)}</h3>
                ${size ? `<span class="compare-note">${escapeHtml(size)}</span>` : ''}
                <span class="compare-note">${escapeHtml(Comparisons.missingNote(comparison) ?? '')}</span>
            </header>
            ${
                before && after
                    ? `
            <div class="compare-stage" data-compare="${escapeHtml(key)}">
                ${pictures}
                <div class="compare-line" aria-hidden="true"></div>
                <div class="compare-rail" aria-hidden="true"><span class="compare-handle"><svg viewBox="0 0 24 24"><path d="m9 7-5 5 5 5M15 7l5 5-5 5"/></svg></span></div>
                <input class="compare-range" type="range" min="0" max="100" step="0.5" value="${Comparisons.START}" aria-label="${escapeHtml(`${page}${size ? `, ${size}` : ''}: how much of the after picture shows`)}" />
            </div>`
                    : `<div class="compare-single">${pictures}</div>`
            }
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
