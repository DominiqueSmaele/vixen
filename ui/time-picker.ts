// The time field for forms and dialogs, in place of the browser's own, which ignores the theme
// and shows 12 hours where Vixen says 24. A time is typed, stepped with the arrow keys, or
// picked from a menu with every hour and each five minutes. The focus stays in the field.

import { escapeHtml } from './app.ts';
import { SelectMenu } from './select-menu-logic.ts';
import { onceStill } from './select-menu.ts';
import { TimePicker, type TimeStyle } from './time-picker-logic.ts';
import { onUserScroll } from './user-scroll.ts';

const CLOCK = '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg>';

function optionsHtml(kind: 'hour' | 'minute', values: number[]): string {
    return values
        .map(TimePicker.two)
        .map((value) => `<button type="button" tabindex="-1" class="time-option" data-time-${kind}="${value}" aria-pressed="false">${value}</button>`)
        .join('');
}

/** A time field whose text is in the input `#id`: read it with `timeValue`. `minutesOnly` is for every hour. */
export function timePickerHtml({ id, value, minutesOnly }: { id: string; value: string; minutesOnly: boolean }): string {
    // A time that couldn't be read is shown as it was typed.
    const time = TimePicker.parse(value, { minutesOnly: false, hour: '09' });
    return `
        <div class="time-picker ${minutesOnly ? 'minutes-only' : ''}" data-hour="${time?.slice(0, 2) ?? '09'}">
            <input class="input" id="${escapeHtml(id)}" value="${escapeHtml(time ? TimePicker.shown(time, minutesOnly) : value)}" role="combobox" aria-haspopup="dialog" aria-expanded="false" autocomplete="off" spellcheck="false">
            <button type="button" class="time-toggle" tabindex="-1" data-time-toggle title="Pick a time">${CLOCK}</button>
            <div class="time-menu" role="dialog" aria-label="Pick a time" hidden>
                <div class="time-hours"><div class="time-head">Hour</div><div class="time-grid">${optionsHtml(
                    'hour',
                    Array.from({ length: 24 }, (_, hour) => hour),
                )}</div></div>
                <div class="time-head">Minute</div>
                <div class="time-grid">${optionsHtml(
                    'minute',
                    Array.from({ length: 12 }, (_, index) => index * 5),
                )}</div>
            </div>
        </div>`;
}

type Parts = { root: HTMLElement; input: HTMLInputElement; menu: HTMLElement };

function partsOf(root: Element | null | undefined): Parts | null {
    if (!(root instanceof HTMLElement)) return null;
    const input = root.querySelector('input');
    const menu = root.querySelector<HTMLElement>('.time-menu');
    return input && menu ? { root, input, menu } : null;
}

const openParts = () => partsOf(document.querySelector('.time-picker.open'));
const styleOf = ({ root }: Parts): TimeStyle => ({ minutesOnly: root.classList.contains('minutes-only'), hour: root.dataset.hour ?? '09' });
const timeOf = (parts: Parts) => TimePicker.parse(parts.input.value, styleOf(parts));

/** The time in the field `#id` as "HH:MM", or what was typed when it isn't a time. */
export function timeValue(id: string): string {
    const parts = partsOf(document.getElementById(id)?.closest('.time-picker'));
    return parts ? (timeOf(parts) ?? parts.input.value) : '';
}

/** Whether the field `#id` asks only for minutes, keeping the hour for when it asks for that again. */
export function setMinutesOnly(id: string, minutesOnly: boolean): void {
    const parts = partsOf(document.getElementById(id)?.closest('.time-picker'));
    if (!parts) return;
    const time = timeOf(parts) ?? `${styleOf(parts).hour}:00`;
    parts.root.classList.toggle('minutes-only', minutesOnly);
    show(parts, time);
}

/** Mark the hour and minute that are in the field. */
function mark(parts: Parts): void {
    const [hour, minute] = (timeOf(parts) ?? '').split(':');
    for (const option of parts.menu.querySelectorAll<HTMLElement>('.time-option')) {
        const picked = option.dataset.timeHour === undefined ? option.dataset.timeMinute === minute : option.dataset.timeHour === hour;
        option.classList.toggle('selected', picked);
        option.setAttribute('aria-pressed', String(picked));
    }
}

/** Put a time in the field, and say so to whoever listens if it's another one. */
function show(parts: Parts, time: string): void {
    const text = TimePicker.shown(time, styleOf(parts).minutesOnly);
    parts.root.dataset.hour = time.slice(0, 2);
    const changed = parts.input.value !== text;
    parts.input.value = text;
    mark(parts);
    if (changed) parts.input.dispatchEvent(new Event('change', { bubbles: true }));
}

/** Write what was typed as Vixen does: 5pm becomes 17:00. */
function tidy(parts: Parts): void {
    const time = timeOf(parts);
    if (time) show(parts, time);
}

function open(parts: Parts): void {
    const { root, input, menu } = parts;
    if (root.classList.contains('open')) return;
    close();
    root.classList.add('open');
    input.setAttribute('aria-expanded', 'true');
    menu.hidden = false;
    menu.style.visibility = 'hidden';
    mark(parts);
    onceStill(root, () => {
        if (!root.classList.contains('open') || !root.isConnected) return;
        const { top, left } = SelectMenu.place(input.getBoundingClientRect(), menu.offsetWidth, menu.offsetHeight, window.innerWidth, window.innerHeight);
        menu.style.top = `${top}px`;
        menu.style.left = `${left}px`;
        menu.style.visibility = '';
    });
}

function close(): void {
    const parts = openParts();
    if (!parts) return;
    parts.root.classList.remove('open');
    parts.input.setAttribute('aria-expanded', 'false');
    parts.menu.hidden = true;
}

function onClick(event: MouseEvent): void {
    const target = event.target instanceof Element ? event.target : null;
    const parts = partsOf(target?.closest('.time-picker'));
    if (!target || !parts) return;
    if (target.closest('[data-time-toggle]')) {
        parts.input.focus();
        if (parts.root.classList.contains('open')) close();
        else open(parts);
        return;
    }
    if (target === parts.input) return open(parts);
    const option = target.closest<HTMLElement>('.time-option');
    if (!option) return;
    const [hour, minute] = (timeOf(parts) ?? `${styleOf(parts).hour}:00`).split(':');
    show(parts, `${option.dataset.timeHour ?? hour}:${option.dataset.timeMinute ?? minute}`);
    // The minute comes last: with it, the time is picked.
    if (option.dataset.timeMinute !== undefined) close();
}

/** Caught before the dialog's own Enter and Escape, which are only kept from it while the menu is open. */
function onKey(event: KeyboardEvent): void {
    const parts = event.target instanceof HTMLInputElement ? partsOf(event.target.closest('.time-picker')) : null;
    if (!parts) return;
    const { input, root } = parts;
    const wasOpen = root.classList.contains('open');
    if (event.key === 'Enter' || event.key === 'Tab') {
        tidy(parts);
        close();
        if (event.key === 'Tab' || !wasOpen) return;
    } else if (event.key === 'Escape') {
        if (!wasOpen) return;
        close();
    } else if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
        const { minutesOnly, hour } = styleOf(parts);
        const caret = input.selectionStart ?? 0;
        const inHour = !minutesOnly && caret <= Math.max(0, input.value.indexOf(':'));
        show(parts, TimePicker.step(timeOf(parts) ?? `${hour}:00`, inHour ? 'hour' : 'minute', event.key === 'ArrowUp', minutesOnly));
        input.setSelectionRange(caret, caret);
    } else {
        return;
    }
    event.preventDefault();
    event.stopPropagation();
}

/** Make every time field on the page work. Called once, at start. */
export function installTimePickers(): void {
    document.addEventListener('click', onClick);
    document.addEventListener('keydown', onKey, true);
    document.addEventListener('input', (event) => {
        const parts = event.target instanceof HTMLInputElement ? partsOf(event.target.closest('.time-picker')) : null;
        if (parts) mark(parts);
    });
    document.addEventListener('focusout', (event) => {
        const parts = event.target instanceof HTMLInputElement ? partsOf(event.target.closest('.time-picker')) : null;
        if (parts) tidy(parts);
    });
    // Pressing in the menu leaves the focus in the field.
    document.addEventListener('mousedown', (event) => {
        if (event.target instanceof Element && event.target.closest('.time-menu, [data-time-toggle]')) event.preventDefault();
    });
    const away = (event: Event) => {
        const parts = openParts();
        if (parts && !(event.target instanceof Node && parts.root.contains(event.target))) close();
    };
    document.addEventListener('pointerdown', away, true);
    // The menu sits over the window where it opened: when the user moves what's under it, it closes.
    onUserScroll(away);
    window.addEventListener('resize', close);
    window.addEventListener('blur', close);
}
