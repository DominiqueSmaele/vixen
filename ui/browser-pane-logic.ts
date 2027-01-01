// The browser pane's rules: how a page is laid out and drawn in it, which keys go to the page,
// how the user's mouse and keys are passed on in order, and the message comments become. No DOM.

import type { BrowserView } from './rust/BrowserView.ts';
import type { Device } from './rust/Device.ts';
import type { PageInput } from './rust/PageInput.ts';
import type { PickedElement } from './rust/PickedElement.ts';

export type Size = { width: number; height: number };

/** An image as Vixen takes it with a message. */
export type Picture = { media_type: string; data: string };

/** A comment on an element of the page, until it's sent. */
export type PageComment = { element: PickedElement; text: string; picture: Picture | null };

/** The widths a page can be shown at, and on what; null is the pane's own. Agents get the same (`Size::of` in Rust). */
export const WIDTHS: { label: string; width: number | null; device: Device }[] = [
    { label: 'Fit the Pane', width: null, device: 'desktop' },
    { label: 'Phone (390)', width: 390, device: 'phone' },
    { label: 'Tablet (820)', width: 820, device: 'tablet' },
    { label: 'Desktop (1280)', width: 1280, device: 'desktop' },
];

/** What a page shown at `width` shows on. */
export function deviceAt(width: number | null): Device {
    return WIDTHS.find((choice) => choice.width === width)?.device ?? 'desktop';
}

/** The most images one message carries. */
export const MAX_PICTURES = 6;

/** The size to lay the page out for in a `place`, and how much smaller it's drawn to fit. */
export function layout(width: number | null, place: Size): Size & { scale: number } {
    const wanted = width ?? place.width;
    const scale = Math.min(1, place.width / wanted);
    return { width: Math.round(wanted), height: Math.round(place.height / scale), scale };
}

/** How large the page's own points are drawn: a phone zooms out a page that isn't made for it. */
export function pointScale(scale: number, view: Pick<BrowserView, 'zoom'> | null): number {
    return scale * (view?.zoom || 1);
}

/** What a key press has that the page needs, as a KeyboardEvent has it. */
export type Key = {
    key: string;
    code: string;
    keyCode: number;
    metaKey: boolean;
    ctrlKey: boolean;
    altKey: boolean;
    shiftKey: boolean;
    isComposing: boolean;
};

/** The modifiers held, as Chrome counts them. */
export function modifiers(event: Pick<Key, 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey'>): number {
    return (event.altKey ? 1 : 0) | (event.ctrlKey ? 2 : 0) | (event.metaKey ? 4 : 0) | (event.shiftKey ? 8 : 0);
}

/** What macOS does in a text field for ⌘ or ⌥ with a key. */
const COMMANDS: Record<string, string> = {
    '⌘a': 'selectAll',
    '⌘z': 'undo',
    '⇧⌘z': 'redo',
    '⌘Backspace': 'deleteToBeginningOfLine',
    '⌘ArrowLeft': 'moveToBeginningOfLine',
    '⌘ArrowRight': 'moveToEndOfLine',
    '⌘ArrowUp': 'moveToBeginningOfDocument',
    '⌘ArrowDown': 'moveToEndOfDocument',
    '⇧⌘ArrowLeft': 'moveToBeginningOfLineAndModifySelection',
    '⇧⌘ArrowRight': 'moveToEndOfLineAndModifySelection',
    '⇧⌘ArrowUp': 'moveToBeginningOfDocumentAndModifySelection',
    '⇧⌘ArrowDown': 'moveToEndOfDocumentAndModifySelection',
    '⌥Backspace': 'deleteWordBackward',
    '⌥Delete': 'deleteWordForward',
    '⌥ArrowLeft': 'moveWordLeft',
    '⌥ArrowRight': 'moveWordRight',
    '⇧⌥ArrowLeft': 'moveWordLeftAndModifySelection',
    '⇧⌥ArrowRight': 'moveWordRightAndModifySelection',
};

/**
 * What a key press does on the page, or null when it isn't the page's: a shortcut of Vixen's
 * with ⌘, or a key that starts or ends a composed character, whose text comes by itself.
 */
export function keyInputs(event: Key, down: boolean): PageInput[] | null {
    if (event.isComposing || event.keyCode === 229 || ['Dead', 'Process', 'Unidentified', 'CapsLock', 'Fn'].includes(event.key)) return null;
    const types = /^.$/u.test(event.key);
    const name = types ? event.key.toLowerCase() : event.key;
    const command = COMMANDS[`${event.shiftKey ? '⇧' : ''}${event.altKey ? '⌥' : ''}${event.metaKey ? '⌘' : ''}${name}`];
    const input = (isDown: boolean, text: string, held: number, commands: string[]): PageInput => ({
        kind: 'key',
        down: isDown,
        key: event.key,
        code: event.code,
        key_code: event.keyCode,
        text,
        modifiers: held,
        commands,
    });
    if (event.metaKey) {
        // macOS reports no release of a key while ⌘ is held, so both go at once.
        return command && down ? [input(true, '', modifiers(event), [command]), input(false, '', modifiers(event), [])] : null;
    }
    if (command) return [input(down, '', modifiers(event), down ? [command] : [])];
    if (types && !event.ctrlKey) {
        // ⌥ only served to type the character, such as @ on AZERTY.
        return [input(down, down ? event.key : '', event.shiftKey ? 8 : 0, [])];
    }
    return [input(down, down && event.key === 'Enter' ? '\r' : '', modifiers(event), [])];
}

/** `waiting` with `next` after it. A pointer on its way and a wheel still turning are one step each, so a slow page never falls behind. */
export function queued(waiting: PageInput[], next: PageInput): PageInput[] {
    const last = waiting.at(-1);
    if (last?.kind === 'mouse' && next.kind === 'mouse' && last.action === 'move' && next.action === 'move' && last.buttons === next.buttons)
        return [...waiting.slice(0, -1), next];
    if (last?.kind === 'wheel' && next.kind === 'wheel' && last.modifiers === next.modifiers) {
        return [...waiting.slice(0, -1), { ...next, dx: last.dx + next.dx, dy: last.dy + next.dy }];
    }
    return [...waiting, next];
}

/** Passes inputs on in the order they came: one batch at a time, each with all that came meanwhile. */
export function inOrder(send: (inputs: PageInput[]) => Promise<unknown>): (input: PageInput) => void {
    let waiting: PageInput[] = [];
    let sending = false;
    const pass = async (): Promise<void> => {
        sending = true;
        while (waiting.length) {
            const batch = waiting;
            waiting = [];
            // The page that closed meanwhile says so in the pane.
            await send(batch).catch(() => {});
        }
        sending = false;
    };
    return (input) => {
        waiting = queued(waiting, input);
        if (!sending) void pass();
    };
}

/** Which button changed, as Chrome names it. */
export function buttonName(button: number): string {
    return ['left', 'middle', 'right'][button] ?? 'none';
}

/** The button held during a move, as Chrome names it. */
export function heldButton(buttons: number): string {
    if (buttons & 1) return 'left';
    if (buttons & 2) return 'right';
    return buttons & 4 ? 'middle' : 'none';
}

/** An address without the scheme Vixen adds by itself: http for this Mac's own sites, https for others. */
export function shortAddress(url: string): string {
    const [, scheme, rest = ''] = /^(https?):\/\/(.*)$/s.exec(url) ?? [];
    if (!scheme) return url;
    const isLocal = /^(localhost|127\.0\.0\.1|[^/:]+\.test)([:/?#]|$)/i.test(rest);
    return (scheme === 'http') === isLocal ? rest.replace(/^([^/]+)\/$/, '$1') : url;
}

/** `text` as code in Markdown, whatever backticks it has. */
function code(text: string): string {
    const longest = Math.max(0, ...[...text.matchAll(/`+/g)].map(([ticks]) => ticks.length));
    const fence = '`'.repeat(longest + 1);
    const room = text.startsWith('`') || text.endsWith('`') ? ' ' : '';
    return `${fence}${room}${text}${room}${fence}`;
}

/** The pictures that go with `comments`, and which of them each comment has, from 1. */
export function picturesOf(comments: PageComment[]): { pictures: Picture[]; numbers: (number | null)[] } {
    const pictures: Picture[] = [];
    const numbers = comments.map(({ picture }) => (picture && pictures.length < MAX_PICTURES ? pictures.push(picture) : null));
    return { pictures, numbers };
}

/** The message that sends comments on the page to the agent, each with what finds its element in the code. */
export function commentsMessage(comments: PageComment[]): string {
    const { numbers } = picturesOf(comments);
    const items = comments.map(({ element, text }, index) => {
        const lines = [
            `${index + 1}. ${text.trim()}`,
            `   - Element: ${code(element.html || element.label)}${element.text ? `, which says “${element.text}”` : ''}`,
            `   - Selector: ${code(element.selector)}`,
            `   - Page: ${code(element.url)}`,
        ];
        if (element.request) lines.push(`   - What the app did for this page: request_read with id ${code(element.request)}`);
        if (numbers[index]) lines.push(`   - Outlined in picture ${numbers[index]}`);
        return lines.join('\n');
    });
    return `Comments on the page in Vixen's browser:\n\n${items.join('\n')}\n\nWork on each of them, then say what you changed.`;
}
