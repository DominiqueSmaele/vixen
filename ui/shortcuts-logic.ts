// Vixen's keyboard shortcuts: which key does what, which keys the user may pick instead, and
// the list ⌘/ shows. No DOM here.
//
// A shortcut is written as macOS writes it, such as ⌥⌘↑ or ⇧⌘P: that text is what's saved,
// shown and compared. `keysFromPress` writes a key press the same way on every keyboard layout.

export type Action =
    | 'new-task'
    | 'palette'
    | 'terminal'
    | 'browser'
    | 'agents'
    | 'mail'
    | 'services'
    | 'webhooks'
    | 'requests'
    | 'settings'
    | 'next-task'
    | 'previous-task'
    | 'stop'
    | 'focus-message'
    | 'dictate'
    | 'find-task'
    | 'find-in-task'
    | 'pin-task'
    | 'hold-task'
    | 'view-file'
    | 'plan-mode'
    | 'shortcuts';

/** The parts of a key press a shortcut depends on, as a KeyboardEvent has them. */
export type Press = { key: string; code?: string; metaKey: boolean; shiftKey: boolean; altKey: boolean; ctrlKey: boolean };

/** The keys of every action now; empty for one without a shortcut. */
export type Shortcuts = Record<Action, string>;

/** What the user changed, as Settings saves it: keys by action, empty for one they cleared. */
export type SavedShortcuts = { [action in string]?: string };

/** Every shortcut with its default keys, in the order ⌘/ lists them. */
export const SHORTCUTS: { action: Action; keys: string; label: string }[] = [
    { action: 'new-task', keys: '⌘N', label: 'New task' },
    { action: 'palette', keys: '⌘K', label: 'Start, open or find anything' },
    { action: 'focus-message', keys: '⌘L', label: 'Write a message' },
    { action: 'dictate', keys: '⇧⌘D', label: 'Dictate the message, or stop' },
    { action: 'find-task', keys: '⌘F', label: 'Search tasks (in Mail, Webhooks, Requests and Settings: search them)' },
    { action: 'find-in-task', keys: '⇧⌘F', label: 'Find in the conversation' },
    { action: 'pin-task', keys: '⇧⌘P', label: 'Pin or unpin the task' },
    { action: 'hold-task', keys: '⇧⌘H', label: 'Put the task on hold, or bring it back' },
    { action: 'view-file', keys: '⇧⌘E', label: 'Mark a file as viewed, or not (in Changes)' },
    { action: 'previous-task', keys: '⌥⌘↑', label: 'Previous task' },
    { action: 'next-task', keys: '⌥⌘↓', label: 'Next task' },
    { action: 'stop', keys: '⌘.', label: 'Stop the agent' },
    { action: 'plan-mode', keys: '⇧Tab', label: 'Plan first, or not (in the message box)' },
    { action: 'terminal', keys: '⌘J', label: 'Show or hide the terminal' },
    { action: 'browser', keys: '⇧⌘B', label: 'Show or hide the browser' },
    { action: 'agents', keys: '⌘1', label: 'Tasks' },
    { action: 'mail', keys: '⌘2', label: 'Mail' },
    { action: 'services', keys: '⌘3', label: 'Services' },
    { action: 'webhooks', keys: '⌘4', label: 'Webhooks' },
    { action: 'requests', keys: '⌘5', label: 'Requests' },
    { action: 'settings', keys: '⌘,', label: 'Settings' },
    { action: 'shortcuts', keys: '⌘/', label: 'Keyboard shortcuts' },
];

/** Opens Settings whatever else is changed, so there is always a way back to change it again. */
const ALWAYS_SETTINGS = '⌘,';
/** What the terminal does itself, as macOS's terminals do: clear its screen. */
const CLEAR_TERMINAL = '⌘K';

/** Keys with a name rather than a character, as macOS's menus write them. */
const NAMED: Record<string, string> = {
    ArrowUp: '↑',
    ArrowDown: '↓',
    ArrowLeft: '←',
    ArrowRight: '→',
    Enter: '↩',
    Escape: '⎋',
    Backspace: '⌫',
    Delete: '⌦',
    Home: '↖',
    End: '↘',
    PageUp: '⇞',
    PageDown: '⇟',
    Tab: 'Tab',
    ' ': 'Space',
};
const ARROWS = '↑↓←→';
/** Keys that type, delete, confirm, cancel or move on, with or without a modifier. */
const TYPING_KEYS = ['↩', '⎋', '⌫', '⌦', 'Tab', 'Space'];
/** Keys that are only held, with nothing pressed yet. */
const HELD_KEYS = ['Shift', 'Meta', 'Alt', 'Control', 'CapsLock', 'Fn', 'FnLock'];

/** The character each symbol key types on a US keyboard, by its place. */
const US_SYMBOLS: Record<string, string> = {
    Backquote: '`',
    Minus: '-',
    Equal: '=',
    BracketLeft: '[',
    BracketRight: ']',
    Backslash: '\\',
    Semicolon: ';',
    Quote: "'",
    Comma: ',',
    Period: '.',
    Slash: '/',
};

/** Keys macOS, or the menu every Mac app has, acts on before Vixen sees them. */
const TAKEN_BY_MACOS = new Set(['⌘Q ⇧⌘Q ⌃⌘Q ⌘W ⇧⌘W ⌘H ⌘M ⌃⌘F ⌃⌘D ⌘` ⇧⌘` ⇧⌘3 ⇧⌘4 ⇧⌘5 ⇧⌘6 ⌃⇧⌘3 ⌃⇧⌘4 F11', '⌘C ⌘V ⇧⌘V ⌘X ⌘A ⌘Z ⇧⌘Z'].flatMap((keys) => keys.split(' ')));
/** Letters that move or delete in every text box while Control is held. */
const CONTROL_EDITS = 'ABDEFHKNOPTVY';

const DEFAULTS = Object.fromEntries(SHORTCUTS.map(({ action, keys }) => [action, keys])) as Shortcuts;

/** Whether `text` is one character that shows, and not the name of a key. */
function isCharacter(text: string): boolean {
    return /^[^\p{Cc}]$/u.test(text);
}

/** Whether only a modifier is pressed so far, with the key itself still to come. */
export function onlyHeld(press: Press): boolean {
    return HELD_KEYS.includes(press.key);
}

/**
 * The keys of a press, such as ⇧⌘P, or empty for one that can't be written. Letters and symbols
 * go by what the layout types, so ⌘Q is the key marked Q on AZERTY too. Digits go by their
 * place: AZERTY types them with Shift, and with ⌘ alone macOS reports the & on that key.
 */
export function keysFromPress(press: Press): string {
    const { key, code = '' } = press;
    let shift = press.shiftKey;
    let name = /^Digit(\d)$/.exec(code)?.[1] ?? NAMED[key] ?? '';
    if (!name && /^F\d{1,2}$/.test(key)) name = key;
    if (!name) {
        if (!isCharacter(key)) return '';
        name = key.toUpperCase();
        // Shift that only serves to type the symbol, as for / and . on AZERTY, isn't part of the
        // shortcut. On a US keyboard macOS reports the key's own symbol, so there Shift counts.
        const letter = key.toLowerCase() !== name;
        if (!letter && US_SYMBOLS[code] !== key) shift = false;
    }
    return `${press.ctrlKey ? '⌃' : ''}${press.altKey ? '⌥' : ''}${shift ? '⇧' : ''}${press.metaKey ? '⌘' : ''}${name}`;
}

/** The modifiers and the key of a shortcut, or null when it isn't written as one. */
function parts(keys: string): { control: boolean; option: boolean; shift: boolean; command: boolean; key: string } | null {
    const [, control, option, shift, command, key = ''] = /^(⌃?)(⌥?)(⇧?)(⌘?)(.+)$/u.exec(keys) ?? [];
    const known = Object.values(NAMED).includes(key) || /^F([1-9]|1\d)$/.test(key) || (isCharacter(key) && !'⌃⌥⇧⌘ '.includes(key) && key === key.toUpperCase());
    return known ? { control: !!control, option: !!option, shift: !!shift, command: !!command, key } : null;
}

/** Why `keys` can't be the shortcut of `action` (null for one of the user's own), or null if they can. */
export function problemWith(keys: string, action: Action | null): string | null {
    const pressed = parts(keys);
    if (!pressed) return 'That key can’t be a shortcut.';
    if (keys === ALWAYS_SETTINGS && action !== 'settings') return `${keys} always opens Settings.`;
    // In the message box only, as in Claude Code; anywhere else it moves the keyboard back.
    if (keys === DEFAULTS['plan-mode'] && action === 'plan-mode') return null;
    const { control, option, shift, command, key } = pressed;
    if (TYPING_KEYS.includes(key)) return `${key} is needed for typing and dialogs. Pick another key.`;
    const functionKey = /^F\d/.test(key);
    if (TAKEN_BY_MACOS.has(keys) || (functionKey && control)) return `macOS uses ${keys} itself.`;
    if (functionKey) return null;
    if (!command && !control) return 'Hold ⌘ or ⌃ as well, so typing still works.';
    if (ARROWS.includes(key)) {
        if (!command) return `macOS uses ${keys} itself.`;
        return control || option ? null : `Text boxes use ${keys} to move. Add ⌥ or ⌃.`;
    }
    if (option && !/^\d$/.test(key) && !Object.values(NAMED).includes(key)) return 'With ⌥, only digits, arrows and function keys work on every keyboard.';
    if (control && !command && !option && !shift && CONTROL_EDITS.includes(key)) return `Text boxes use ${keys} to edit.`;
    return null;
}

/**
 * The shortcuts in use: the defaults with what the user saved over them. A saved one that can't
 * work, such as from a file edited by hand, is passed over. A default gives way to the user's
 * pick, so one a later Vixen adds never takes a key they use.
 */
export function shortcutsFrom(saved: SavedShortcuts): Shortcuts {
    const picked = new Map<Action, string>();
    for (const { action } of SHORTCUTS) {
        const keys = saved[action];
        if (keys === undefined || (keys === '' && action === 'settings')) continue;
        if (keys === '' || (!problemWith(keys, action) && ![...picked.values()].includes(keys))) picked.set(action, keys);
    }
    const used = new Set(picked.values());
    return Object.fromEntries(SHORTCUTS.map(({ action, keys }) => [action, picked.get(action) ?? (used.has(keys) ? '' : keys)])) as Shortcuts;
}

/** The other action that has `keys` now, if any. */
export function holderOf(shortcuts: Shortcuts, keys: string, except: Action | null): Action | null {
    return SHORTCUTS.find(({ action }) => action !== except && keys !== '' && shortcuts[action] === keys)?.action ?? null;
}

/**
 * What to save once `action` has `keys` (empty clears it), taking them from `replaced`. Only
 * what differs from the defaults is kept, so a default that changes later still reaches the user.
 */
export function withShortcut(saved: SavedShortcuts, action: Action, keys: string, replaced: Action | null = null): SavedShortcuts {
    const next = { ...saved };
    const set = (changed: Action, value: string) => {
        // Settings is never left without keys: cleared, it goes back to its own.
        if (value === DEFAULTS[changed] || (value === '' && changed === 'settings')) delete next[changed];
        else next[changed] = value;
    };
    if (replaced) set(replaced, '');
    set(action, keys);
    return next;
}

/** What to save to bring the defaults back, except ones a project's action has: those stay cleared. */
export function resetShortcuts(taken: string[]): SavedShortcuts {
    return Object.fromEntries(SHORTCUTS.filter(({ action, keys }) => action !== 'settings' && taken.includes(keys)).map(({ action }) => [action, '']));
}

/** What an action is called, and its keys unless the user changes them. */
export function labelOf(action: Action): string {
    return SHORTCUTS.find((shortcut) => shortcut.action === action)?.label ?? '';
}
export function defaultKeys(action: Action): string {
    return DEFAULTS[action];
}

/** `Terminal (⌘J)`, or only `Terminal` for an action without a shortcut. */
export function withKeys(label: string, keys: string): string {
    return keys ? `${label} (${keys})` : label;
}

/**
 * What a shortcut does while the keyboard is in the terminal. Only ones with ⌘ work there: any
 * other key is the shell's. ⌘K clears the terminal, as in macOS's own, unless the user gave
 * it to something else, and stopping the agent and searching tasks are left out.
 */
export function inTerminal(press: Press, shortcuts: Shortcuts): Action | 'clear-terminal' | null {
    const keys = keysFromPress(press);
    if (!keys.includes('⌘')) return null;
    const action = actionFor(press, shortcuts);
    if (keys === CLEAR_TERMINAL && (!action || action === 'palette')) return 'clear-terminal';
    return action === 'stop' || action === 'find-task' ? null : action;
}

/**
 * What a key press does anywhere in the app, or null if it isn't a shortcut. ⌘⇧[ and ⌘⇧] also
 * move between tasks while those keep their defaults, as they move between tabs in browsers;
 * they are read by the key's place, since layouts put other symbols there.
 */
export function actionFor(press: Press, shortcuts: Shortcuts): Action | null {
    const keys = keysFromPress(press);
    if (!keys) return null;
    // Plan mode is the message box's own: `togglesPlan`.
    const found = SHORTCUTS.find(({ action }) => action !== 'plan-mode' && shortcuts[action] === keys)?.action;
    if (found) return found;
    if (keys === ALWAYS_SETTINGS) return 'settings';
    if (press.metaKey && press.shiftKey && !press.altKey && !press.ctrlKey) {
        const beside: Action | null = press.code === 'BracketLeft' ? 'previous-task' : press.code === 'BracketRight' ? 'next-task' : null;
        if (beside && shortcuts[beside] === DEFAULTS[beside]) return beside;
    }
    return null;
}

/** The digit from 1 to 9 pressed with ⌘, with or without the Shift some layouts need for it. */
export function digitWithCommand(press: Press): number | null {
    const digit = /^⇧?⌘([1-9])$/.exec(keysFromPress(press))?.[1];
    return digit ? Number(digit) : null;
}

/** The task a step away from the selected one, in the sidebar's order; the first when none is selected. */
export function stepTask(ids: string[], selected: string | null | undefined, step: 1 | -1): string | null {
    if (!ids.length) return null;
    const at = selected ? ids.indexOf(selected) : -1;
    if (at < 0) return step === 1 ? ids[0] : (ids.at(-1) ?? null);
    return ids[Math.min(ids.length - 1, Math.max(0, at + step))];
}

/** Whether a key press in the message box switches Plan on or off. */
export function togglesPlan(press: Press, shortcuts: Shortcuts): boolean {
    return shortcuts['plan-mode'] !== '' && keysFromPress(press) === shortcuts['plan-mode'];
}

/** What a key does in the list of mail, webhooks or requests. */
export type ListKey = 'next' | 'previous' | 'delete' | 'search';

/**
 * What a key press does in the list of mail, webhooks or requests, or null. Of the keys with a modifier
 * only the one that searches tasks does something: the others are shortcuts of their own and
 * leave the selected item alone.
 */
export function listKeyFor(press: Press, shortcuts: Shortcuts): ListKey | null {
    if (shortcuts['find-task'] !== '' && keysFromPress(press) === shortcuts['find-task']) return 'search';
    if (press.metaKey || press.ctrlKey || press.altKey) return null;
    const keys: Record<string, ListKey> = { ArrowDown: 'next', j: 'next', ArrowUp: 'previous', k: 'previous', Backspace: 'delete', Delete: 'delete', '/': 'search' };
    return keys[press.key] ?? null;
}
