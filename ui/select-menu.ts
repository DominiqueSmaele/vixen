// Dropdowns for forms and dialogs, in place of the native select element, which WebKit draws as a
// grey macOS menu that ignores the theme. They look like the Settings page's dropdowns, but
// keep their state in the page itself, so they work in any dialog without a view's state:
// a hidden input holds the picked value, read with `.value` and announcing each pick with a
// `change` event, as a select would. The menu is placed over the window, so a dialog that
// scrolls doesn't cut it off. Uses escapeHtml from app.ts.

import { escapeHtml } from './app.ts';
import { SelectMenu } from './select-menu-logic.ts';

/** A choice in a form dropdown; a disabled one shows but can't be picked. */
export type SelectOption = { value: string; label: string; disabled?: boolean };

const CHEVRON = '<svg viewBox="0 0 24 24"><path d="m7 10 5 5 5-5"/></svg>';
const CHECK = '<svg viewBox="0 0 24 24"><path d="m5 12 5 5L20 7"/></svg>';

/**
 * A dropdown whose value is read from the hidden input `#id`, as a select's would be. `name`
 * is what a screen reader calls it, such as "Repeat".
 */
export function selectMenuHtml({ id, name, value, options, className = '' }: { id: string; name: string; value: string; options: SelectOption[]; className?: string }): string {
    const current = options.find((option) => option.value === value) ?? options[0];
    const rows = options
        .map((option) => {
            const picked = option === current;
            return `
                <button type="button" role="option" tabindex="-1" aria-selected="${picked}" class="dropdown-option ${picked ? 'selected' : ''}" data-select-value="${escapeHtml(option.value)}" ${option.disabled ? 'disabled' : ''}>
                    <span class="dropdown-option-label">${escapeHtml(option.label)}</span>${CHECK}
                </button>`;
        })
        .join('');
    return `
        <div class="dropdown select-menu ${escapeHtml(className)}">
            <input type="hidden" id="${escapeHtml(id)}" value="${escapeHtml(current?.value ?? '')}">
            <span id="${escapeHtml(id)}-name" hidden>${escapeHtml(name)}</span>
            <button type="button" class="dropdown-button" data-select-toggle aria-haspopup="listbox" aria-expanded="false" aria-labelledby="${escapeHtml(`${id}-name ${id}-label`)}">
                <span class="dropdown-button-label" id="${escapeHtml(id)}-label">${escapeHtml(current?.label ?? '')}</span>${CHEVRON}
            </button>
            <div class="dropdown-menu" role="listbox" aria-labelledby="${escapeHtml(id)}-name" hidden>${rows}</div>
        </div>`;
}

/** The parts of a drawn dropdown. */
type Parts = { root: HTMLElement; input: HTMLInputElement; button: HTMLButtonElement; menu: HTMLElement };

function partsOf(root: Element | null): Parts | null {
    if (!(root instanceof HTMLElement)) return null;
    const input = root.querySelector<HTMLInputElement>(':scope > input');
    const button = root.querySelector<HTMLButtonElement>(':scope > [data-select-toggle]');
    const menu = root.querySelector<HTMLElement>(':scope > [role="listbox"]');
    return input && button && menu ? { root, input, button, menu } : null;
}

/** The open dropdown; only one is open at a time. */
function openParts(): Parts | null {
    return partsOf(document.querySelector('.select-menu.open'));
}

function choices(menu: HTMLElement): HTMLButtonElement[] {
    return [...menu.querySelectorAll<HTMLButtonElement>('[data-select-value]:not(:disabled)')];
}

/**
 * Move the focus to an option, scrolling the menu, and only the menu, to it: scrolling what's
 * under the menu would close it.
 */
function highlight(menu: HTMLElement, option: HTMLButtonElement | undefined): void {
    if (!option) return;
    option.focus({ preventScroll: true });
    const bottom = option.offsetTop + option.offsetHeight;
    if (option.offsetTop < menu.scrollTop) menu.scrollTop = option.offsetTop;
    else if (bottom > menu.scrollTop + menu.clientHeight) menu.scrollTop = bottom - menu.clientHeight;
}

/** Put the open menu beside its button, inside the window, with the picked option highlighted. */
function placeMenu({ button, menu }: Parts): void {
    menu.style.visibility = '';
    menu.style.maxHeight = '';
    // As wide as its button at least, before it's measured: a percentage would be of the window's width.
    menu.style.minWidth = `${button.offsetWidth}px`;
    const { top, left, maxHeight } = SelectMenu.place(button.getBoundingClientRect(), menu.offsetWidth, menu.offsetHeight, window.innerWidth, window.innerHeight);
    menu.style.top = `${top}px`;
    menu.style.left = `${left}px`;
    menu.style.maxHeight = `${Math.min(menu.offsetHeight, maxHeight)}px`;
    highlight(menu, menu.querySelector<HTMLButtonElement>('.selected:not(:disabled)') ?? choices(menu)[0]);
}

/**
 * Run `then` once nothing around `root` moves any more. While a dialog pops up, its scaling makes
 * a menu's place relative to the dialog rather than the window.
 */
export function onceStill(root: HTMLElement, then: () => void): void {
    const moving = document.getAnimations().filter((animation) => {
        const target = animation.effect instanceof KeyframeEffect ? animation.effect.target : null;
        return target instanceof Element && target.contains(root);
    });
    if (!moving.length) return then();
    void Promise.all(moving.map((animation) => animation.finished.catch(() => {}))).then(then);
}

function open(parts: Parts): void {
    close();
    const { root, button, menu } = parts;
    root.classList.add('open');
    button.setAttribute('aria-expanded', 'true');
    menu.hidden = false;
    // It waits, unseen, until the dialog it's in stands still.
    menu.style.visibility = 'hidden';
    onceStill(root, () => {
        if (root.classList.contains('open') && root.isConnected) placeMenu(parts);
    });
}

/** Close the open dropdown, if any; `refocus` puts the focus back on its button. */
function close(refocus = false): void {
    const parts = openParts();
    if (!parts) return;
    parts.root.classList.remove('open');
    parts.button.setAttribute('aria-expanded', 'false');
    parts.menu.hidden = true;
    parts.menu.style.visibility = '';
    if (refocus) parts.button.focus();
}

function pick(parts: Parts, option: HTMLButtonElement): void {
    const value = option.dataset.selectValue ?? '';
    for (const row of parts.menu.querySelectorAll<HTMLButtonElement>('[data-select-value]')) {
        const picked = row === option;
        row.classList.toggle('selected', picked);
        row.setAttribute('aria-selected', String(picked));
    }
    const label = parts.button.querySelector('.dropdown-button-label');
    if (label) label.textContent = option.querySelector('.dropdown-option-label')?.textContent ?? '';
    close(true);
    if (parts.input.value === value) return;
    parts.input.value = value;
    parts.input.dispatchEvent(new Event('change', { bubbles: true }));
}

function onClick(event: MouseEvent): void {
    const target = event.target instanceof Element ? event.target : null;
    const root = target?.closest('.select-menu');
    const parts = partsOf(root ?? null);
    if (!target || !parts) return;
    if (target.closest('[data-select-toggle]')) {
        if (parts.root.classList.contains('open')) close(true);
        else open(parts);
        return;
    }
    const option = target.closest<HTMLButtonElement>('[data-select-value]');
    if (option && !option.disabled) pick(parts, option);
}

/** Keys work as in a macOS menu; caught before the dialog's own Enter and Escape. */
function onKey(event: KeyboardEvent): void {
    const target = event.target instanceof Element ? event.target : null;
    const opened = openParts();
    const parts = opened ?? partsOf(target?.closest('.select-menu') ?? null);
    if (!parts) return;
    const inside = !!target && parts.root.contains(target);
    if (!opened) {
        // Closed: its button opens it with Enter or an arrow, and Space as any button.
        if (!inside || !['Enter', 'ArrowDown', 'ArrowUp'].includes(event.key)) return;
        open(parts);
    } else if (event.key === 'Escape') {
        close(true);
    } else if (event.key === 'Tab') {
        close();
        return;
    } else if (!inside) {
        return;
    } else if (event.key === 'Enter' || event.key === ' ') {
        const option = target?.closest<HTMLButtonElement>('[data-select-value]');
        if (option && !option.disabled) pick(parts, option);
        else close(true);
    } else {
        const rows = choices(parts.menu);
        const index = rows.findIndex((row) => row === document.activeElement);
        const typed = event.key.length === 1 && !event.metaKey && !event.ctrlKey ? event.key.toLowerCase() : '';
        const next = typed ? rows.findIndex((row) => row.innerText.trim().toLowerCase().startsWith(typed)) : SelectMenu.step(event.key, index, rows.length);
        if (next === null || next < 0) return;
        highlight(parts.menu, rows[next]);
    }
    event.preventDefault();
    event.stopPropagation();
}

/** Make every form dropdown on the page work. Called once, at start. */
export function installSelectMenus(): void {
    document.addEventListener('click', onClick);
    document.addEventListener('keydown', onKey, true);
    // A press anywhere else closes the open one, even where a click handler stops the click.
    document.addEventListener(
        'pointerdown',
        (event) => {
            const parts = openParts();
            if (parts && !(event.target instanceof Node && parts.root.contains(event.target))) close();
        },
        true,
    );
    // The pointer and the keys share one highlight, as in a macOS menu.
    document.addEventListener('pointermove', (event) => {
        const option = event.target instanceof Element ? event.target.closest<HTMLButtonElement>('.select-menu.open [data-select-value]:not(:disabled)') : null;
        if (option && document.activeElement !== option) option.focus({ preventScroll: true });
    });
    // The menu sits over the window where it opened: when what's under it moves, it closes.
    document.addEventListener(
        'scroll',
        (event) => {
            const parts = openParts();
            if (parts && !(event.target instanceof Node && parts.menu.contains(event.target))) close();
        },
        true,
    );
    window.addEventListener('resize', () => close());
    window.addEventListener('blur', () => close());
}
