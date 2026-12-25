// Makes panes bigger and smaller by dragging the line between them, or with the arrow keys on it.
// A handle is a `.resize-handle` with `data-resize` naming its pane. A size is a CSS variable on
// the page's root, not a style on the pane, so drawing the pane again keeps it, even mid-drag.

import { ContextMenu } from './context-menu.ts';
import * as Resize from './resize-logic.ts';

/** A pane that can be resized: where it is while it shows, the side its handle is on, and the CSS variable with its size. */
type Pane = { selector: string; edge: Resize.Edge; variable: string };

const PANES: Record<string, Pane> = {
    sidebar: { selector: '#task-pane', edge: 'right', variable: '--sidebar-width' },
    browser: { selector: '#browser-panel', edge: 'left', variable: '--browser-width' },
    file: { selector: '#file-panel', edge: 'left', variable: '--file-width' },
    terminal: { selector: '.agent-split:not(.terminal-below) > #terminal-panel', edge: 'left', variable: '--terminal-width' },
    'terminal-below': { selector: '.terminal-below > #terminal-panel', edge: 'top', variable: '--terminal-height' },
    list: { selector: '.view.active .mail-list-pane', edge: 'right', variable: '--list-width' },
    drawer: { selector: '.drawer.open:not(.browse-drawer)', edge: 'left', variable: '--drawer-width' },
    'browse-drawer': { selector: '.browse-drawer.open', edge: 'left', variable: '--browse-width' },
};

type Drag = { pane: Pane; pointer: number; x: number; y: number; size: number; moved: boolean };

let drag: Drag | null = null;

/** The pane a handle resizes. The terminal moves between beside and below while its handle stays. */
function paneOf(handle: HTMLElement): Pane | null {
    const name = handle.dataset.resize ?? '';
    return PANES[name === 'terminal' && handle.closest('.terminal-below') ? 'terminal-below' : name] ?? null;
}

/** How large a pane is on the screen now, or null while it doesn't show. */
function sizeOf({ selector, edge }: Pane): number | null {
    const box = document.querySelector(selector)?.getBoundingClientRect();
    return (box && Math.round(Resize.isVertical(edge) ? box.height : box.width)) || null;
}

function setSize({ variable }: Pane, size: number | null): void {
    if (size === null) document.documentElement.style.removeProperty(variable);
    else document.documentElement.style.setProperty(variable, `${size}px`);
}

function storageKey({ variable }: Pane): string {
    return `vixen.size${variable}`;
}

/** Keep the size the pane really got, which styles.css may have limited. */
function keepSize(pane: Pane): void {
    const size = sizeOf(pane);
    if (size === null) return;
    setSize(pane, size);
    localStorage.setItem(storageKey(pane), String(size));
}

function resetSize(pane: Pane): void {
    setSize(pane, null);
    localStorage.removeItem(storageKey(pane));
}

/** Tell a screen reader what the handle does and how large its pane is. */
function describe(handle: HTMLElement, pane: Pane): void {
    handle.setAttribute('aria-orientation', Resize.isVertical(pane.edge) ? 'horizontal' : 'vertical');
    handle.setAttribute('aria-valuenow', String(sizeOf(pane) ?? 0));
}

function handleAt(event: Event): HTMLElement | null {
    return event.target instanceof Element ? event.target.closest<HTMLElement>('.resize-handle') : null;
}

function startDrag(event: PointerEvent): void {
    const handle = handleAt(event);
    // ⌃-click is a right-click on macOS.
    if (!handle || drag || event.button !== 0 || event.ctrlKey) return;
    const pane = paneOf(handle);
    const size = pane && sizeOf(pane);
    if (!pane || !size) return;
    drag = { pane, pointer: event.pointerId, x: event.clientX, y: event.clientY, size, moved: false };
    // Frames, such as a mail's preview, let the mouse through until the drag ends.
    document.documentElement.dataset.resizing = Resize.isVertical(pane.edge) ? 'vertical' : 'horizontal';
}

function moveDrag(event: PointerEvent): void {
    if (!drag || event.pointerId !== drag.pointer) return;
    // Let go where Vixen couldn't hear it.
    if (!(event.buttons & 1)) return endDrag();
    const grown = Resize.growth(drag.pane.edge, event.clientX - drag.x, event.clientY - drag.y);
    if (!drag.moved) {
        if (Math.abs(grown) < Resize.DRAG_STARTS) return;
        drag.moved = true;
        // On the root, as the handle itself may be drawn again meanwhile.
        document.documentElement.setPointerCapture(event.pointerId);
    }
    setSize(drag.pane, Math.max(1, drag.size + grown));
}

function endDrag(): void {
    if (!drag) return;
    const { pane, moved } = drag;
    drag = null;
    delete document.documentElement.dataset.resizing;
    if (moved) keepSize(pane);
}

function onKey(event: KeyboardEvent): void {
    const handle = handleAt(event);
    const pane = handle && paneOf(handle);
    if (!pane || event.metaKey || event.altKey || event.ctrlKey) return;
    const grown = Resize.growthByKey(pane.edge, event.key, event.shiftKey);
    const size = sizeOf(pane);
    if (grown === null || size === null) return;
    // The arrows are the handle's now, not the list's behind it.
    event.preventDefault();
    event.stopPropagation();
    setSize(pane, Math.max(1, size + grown));
    keepSize(pane);
    describe(handle, pane);
}

/** Give every pane the size it was left at, and let its handle change it. */
export function initResizing(): void {
    for (const pane of Object.values(PANES)) setSize(pane, Resize.savedSize(localStorage.getItem(storageKey(pane))));

    document.addEventListener('pointerdown', startDrag);
    window.addEventListener('pointermove', moveDrag);
    for (const end of ['pointerup', 'pointercancel'] as const) {
        window.addEventListener(end, (event) => {
            if (event.pointerId === drag?.pointer) endDrag();
        });
    }
    window.addEventListener('blur', endDrag);
    document.addEventListener('mousedown', (event) => {
        // No text gets selected, and the message box keeps the keyboard.
        if (handleAt(event)) event.preventDefault();
    });
    document.addEventListener('dblclick', (event) => {
        const handle = handleAt(event);
        const pane = handle && paneOf(handle);
        if (pane) resetSize(pane);
    });
    document.addEventListener('keydown', onKey, true);
    document.addEventListener('focusin', (event) => {
        const handle = handleAt(event);
        const pane = handle && paneOf(handle);
        if (pane) describe(handle, pane);
    });
    ContextMenu.register('.resize-handle', (handle) => {
        const pane = paneOf(handle);
        return pane ? [{ label: 'Reset Size', run: () => resetSize(pane) }] : [];
    });
}
