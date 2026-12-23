// The Before and after view: each page a task changed the look of, its two pictures next to each
// other or under a slider, with what changed outlined. Uses escapeHtml from app.ts; agents.ts
// draws it in the task's pane and fills in the pictures.

import { escapeHtml } from './app.ts';
import * as Comparisons from './comparisons-logic.ts';
import type { Changes, Comparison, Mode, Pixels } from './comparisons-logic.ts';
import type { Side } from './rust/Side.ts';

/** Where the user left each slider, by task and page, so a redraw keeps it. */
const splits = new Map<string, number>();

/** What changed between two pictures, by their paths: a kept picture never changes. */
const found = new Map<string, { changes: Changes; width: number; heights: Record<Side, number> }>();

/** How wide the copies are that get compared: small enough to be quick, and to smooth out noise. */
const COMPARED_WIDTH = 480;

let mode: Mode = Comparisons.modeFrom(localStorage.getItem('vixen.compare'));

function pictureHtml(path: string, page: string, side: Side): string {
    const label = Comparisons.sideLabel(side);
    return `
        <figure class="compare-${side}">
            <figcaption class="compare-tag ${side}">${label}</figcaption>
            <div class="compare-picture" data-side="${side}"><img data-attachment="${escapeHtml(path)}" alt="${escapeHtml(`${page}, ${label.toLowerCase()}`)}" draggable="false" /></div>
        </figure>`;
}

function comparisonHtml(comparison: Comparison): string {
    const { key, page, before, after } = comparison;
    const pictures = (before ? pictureHtml(before, page, 'before') : '') + (after ? pictureHtml(after, page, 'after') : '');
    const slides = mode === 'slider' && before && after;
    return `
        <section class="compare" data-page="${escapeHtml(key)}">
            <header class="compare-head">
                <h3 class="compare-page" title="${escapeHtml(page)}">${escapeHtml(page)}</h3>
                <span class="compare-note">${Comparisons.missingNote(comparison) ?? ''}</span>
            </header>
            ${
                slides
                    ? `
            <div class="compare-stage" data-compare="${escapeHtml(key)}">
                ${pictures}
                <div class="compare-line" aria-hidden="true"><span class="compare-handle"><svg viewBox="0 0 24 24"><path d="m9 7-5 5 5 5M15 7l5 5-5 5"/></svg></span></div>
                <input class="compare-range" type="range" min="0" max="100" step="0.5" value="${Comparisons.START}" aria-label="${escapeHtml(`${page}: how much of the before picture shows`)}" />
            </div>`
                    : `<div class="compare-pair">${pictures}</div>`
            }
        </section>`;
}

function modesHtml(): string {
    const button = (value: Mode, label: string) =>
        `<button type="button" role="radio" aria-checked="${mode === value}" class="${mode === value ? 'active' : ''}" data-compare-mode="${value}">${label}</button>`;
    return `<div class="segmented compare-modes" role="radiogroup" aria-label="How to compare">${button('side', 'Side by side')}${button('slider', 'Slider')}</div>`;
}

function showSplit(stage: HTMLElement, value: number): void {
    stage.style.setProperty('--split', `${value}%`);
}

/** A small copy of a loaded picture, to compare. Null when the picture can't be read. */
function pixelsOf(image: HTMLImageElement): Pixels | null {
    const height = Math.round((image.naturalHeight / image.naturalWidth) * COMPARED_WIDTH);
    const canvas = document.createElement('canvas');
    canvas.width = COMPARED_WIDTH;
    canvas.height = height;
    const context = canvas.getContext('2d', { willReadFrequently: true });
    if (!context || !height) return null;
    try {
        context.drawImage(image, 0, 0, COMPARED_WIDTH, height);
        return context.getImageData(0, 0, COMPARED_WIDTH, height);
    } catch {
        // Without outlines the pictures still compare.
        return null;
    }
}

/** Outline what changed on both pictures of a page, once both have loaded. */
function outline(section: HTMLElement, { before, after }: Comparison): void {
    const [first, second] = section.querySelectorAll<HTMLImageElement>('.compare-picture img');
    if (!before || !after || !first?.naturalWidth || !second?.naturalWidth) return;
    const key = JSON.stringify([before, after]);
    if (!found.has(key)) {
        const [old, now] = [pixelsOf(first), pixelsOf(second)];
        if (!old || !now) return;
        found.set(key, { changes: Comparisons.changes(old, now), width: COMPARED_WIDTH, heights: { before: old.height, after: now.height } });
    }
    const result = found.get(key);
    if (!result) return;
    const note = section.querySelector('.compare-note');
    if (note) note.textContent = Comparisons.changesNote(result.changes);
    section.querySelectorAll('.compare-mark').forEach((mark) => mark.remove());
    for (const side of ['before', 'after'] as const) {
        const picture = section.querySelector(`.compare-picture[data-side="${side}"]`);
        for (const box of result.changes.boxes) {
            const place = Comparisons.placed(box, result.width, result.heights[side]);
            if (!place) continue;
            const mark = document.createElement('span');
            mark.className = 'compare-mark';
            Object.assign(mark.style, { left: `${place.x}%`, top: `${place.y}%`, width: `${place.width}%`, height: `${place.height}%` });
            picture?.append(mark);
        }
    }
}

/**
 * Draw the pages of task `id` in `body`, each slider where the user left it. `redraw` draws them
 * again with their pictures, once the user picks the other way to compare.
 */
export function drawComparisons(body: HTMLElement, id: string, list: Comparison[], redraw: () => void): void {
    const scroll = body.scrollTop;
    const focused = document.activeElement?.closest<HTMLElement>('[data-compare]')?.dataset.compare;
    body.innerHTML = `<div class="comparisons">${list.some(({ before, after }) => before && after) ? modesHtml() : ''}${list.map(comparisonHtml).join('')}</div>`;
    body.querySelectorAll<HTMLElement>('[data-compare-mode]').forEach((button) => {
        button.addEventListener('click', () => {
            mode = Comparisons.modeFrom(button.dataset.compareMode ?? null);
            localStorage.setItem('vixen.compare', mode);
            redraw();
            body.querySelector<HTMLElement>(`[data-compare-mode="${mode}"]`)?.focus();
        });
    });
    body.querySelectorAll<HTMLElement>('.compare').forEach((section, index) => {
        const comparison = list[index];
        if (!comparison) return;
        section.querySelectorAll('img').forEach((image) => image.addEventListener('load', () => outline(section, comparison)));
    });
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
