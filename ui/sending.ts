// The key that sends messages, as picked in Settings, for every box a message is typed in.
// Uses app.ts's escapeHtml.

import { escapeHtml } from './app.ts';
import * as Logic from './sending-logic.ts';

let current: Logic.SendWith = 'enter';

/** The key that sends now. */
export function sendWith(): Logic.SendWith {
    return current;
}

/** Whether a key pressed in a message box sends what's typed. */
export function sendsMessage(event: KeyboardEvent): boolean {
    return Logic.sends(event, current);
}

/** Keep the keys that only pick a word in an input method from everything that acts on keys. */
export function ignoreComposingKeys(): void {
    window.addEventListener(
        'keydown',
        (event) => {
            // The terminal and the browser beside the chat compose words with these keys themselves.
            const composesItself = event.target instanceof Element && event.target.closest('.terminal-panel, .browser-keys');
            if (Logic.isComposingKey(event) && !composesItself) event.stopImmediatePropagation();
        },
        true,
    );
}

/** Take the key Settings has saved, and show it wherever a hint names it. */
export function takeSendWith(saved: string | undefined): void {
    current = Logic.sendWithFrom(saved);
    for (const attribute of ['title', 'placeholder']) {
        document.querySelectorAll<HTMLElement>(`[data-send-${attribute}]`).forEach((element) => {
            element.setAttribute(attribute, Logic.withSendKey(element.getAttribute(`data-send-${attribute}`) ?? '', current));
        });
    }
}

/** A tooltip or placeholder that names the key as `{key}`, kept up to date when it changes. */
export function sendHint(attribute: 'title' | 'placeholder', hint: string): string {
    return `${attribute}="${escapeHtml(Logic.withSendKey(hint, current))}" data-send-${attribute}="${escapeHtml(hint)}"`;
}
