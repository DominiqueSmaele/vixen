// Which key sends a message, and what the hints that name it say: no DOM, so it can be tested without a browser.

/** Sending with Enter, or with ⌘Enter while Enter makes a new line. */
export type SendWith = 'enter' | 'command_enter';

/** What Settings offers. */
export const sendKeys: { value: SendWith; label: string }[] = [
    { value: 'enter', label: 'Enter' },
    { value: 'command_enter', label: '⌘Enter' },
];

/** The key a saved setting stands for; anything unknown is Enter, as Vixen always had it. */
export function sendWithFrom(saved: string | undefined): SendWith {
    return saved === 'command_enter' ? 'command_enter' : 'enter';
}

/** What makes a new line with the picked key. */
export function sendWithHelp(sendWith: SendWith): string {
    return sendWith === 'command_enter' ? 'Enter makes a new line.' : 'Shift+Enter makes a new line.';
}

/** The parts of a key press that decide. */
export type Press = { key: string; shiftKey: boolean; metaKey: boolean; ctrlKey: boolean; altKey: boolean; isComposing: boolean };

/**
 * Whether a key belongs to an input method, such as for Japanese, that's still making a word.
 * WebKit ends the word before it reports the Enter that did so: only the key code 229 tells.
 */
export function isComposingKey({ isComposing, keyCode, key }: { isComposing: boolean; keyCode: number; key: string }): boolean {
    // The first half of an accent has that code too, and can be a shortcut's key.
    return isComposing || (keyCode === 229 && key !== 'Dead');
}

/**
 * Whether a key pressed in a message box sends what's typed. Any other Enter is a new line, and
 * one that only picks a word in an input method, such as for Japanese, is neither.
 */
export function sends(press: Press, sendWith: SendWith): boolean {
    if (press.key !== 'Enter' || press.shiftKey || press.isComposing) return false;
    return sendWith === 'enter' || (press.metaKey && !press.ctrlKey && !press.altKey);
}

/** A hint with the key that sends in place of `{key}`. */
export function withSendKey(hint: string, sendWith: SendWith): string {
    return hint.replace('{key}', sendWith === 'command_enter' ? '⌘Enter' : 'Enter');
}
