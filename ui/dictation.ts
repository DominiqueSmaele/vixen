// Dictation: the microphone button in the message box, and the words that appear there while the
// user talks. Rust listens (dictation.rs); this file decides where the words may go: only in the
// message box they were started in, and only until it's sent, left or stopped.
// Uses app.ts's call, closest, listen, need and toast, and agents.ts's openComposer.

import { openComposer } from './agents.ts';
import { call, closest, listen, need, toast } from './app.ts';
import * as Logic from './dictation-logic.ts';
import type { DictationHeard } from './rust/DictationHeard.ts';
import type { Preferences } from './rust/Preferences.ts';
import { shortcutTitle } from './shortcuts.ts';

/** One recording: `key` is the message box it's for, as the drafts name it. */
type Session = { id: string; key: string; stage: 'starting' | 'listening' | 'finishing'; dictated: Logic.Dictated };

/** `on` is the switch in Settings; off until those have loaded. */
const dictationState: { on: boolean; session: Session | null; started: number } = { on: false, session: null, started: 0 };

const microphone = '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3"/></svg>';

/** The microphone is on, or about to be. */
function isListening(): boolean {
    return dictationState.session !== null && dictationState.session.stage !== 'finishing';
}

/** The button, for the message box to put in its `#dictation-slot`; nothing when it's switched off. */
function dictationButtonHtml(): string {
    if (!dictationState.on) return '';
    const { session } = dictationState;
    const stage = !session || session.stage === 'finishing' ? 'off' : session.stage;
    const { title, label } = Logic.dictationLabel(stage);
    return `<button type="button" class="dictate-button ${stage}" data-dictate aria-pressed="${stage !== 'off'}" aria-label="${title}" ${shortcutTitle(title, 'dictate')}>${microphone}${label ? `<span role="status">${label}</span>` : ''}</button>`;
}

function drawButton(): void {
    const slot = document.querySelector('#dictation-slot');
    if (slot) slot.innerHTML = dictationButtonHtml();
}

/** Start dictating in the open message box, or stop. Whether there was anything to do. */
function toggleDictation(): boolean {
    if (isListening()) {
        stopDictation();
        return true;
    }
    const composer = openComposer();
    if (!dictationState.on || !composer) return false;
    void startDictation(composer.key, composer.box);
    return true;
}

async function startDictation(key: string, box: HTMLTextAreaElement): Promise<void> {
    // A box nobody has been in yet has its caret at the start: carry on at the end instead.
    const untouched = document.activeElement !== box && box.selectionEnd === 0;
    const caret = untouched ? box.value.length : box.selectionEnd;
    box.focus();
    box.setSelectionRange(caret, caret);
    const id = `${Date.now()}-${++dictationState.started}`;
    // Rust ends a recording that is still finishing when this one starts.
    dictationState.session = { id, key, stage: 'starting', dictated: Logic.dictateAt(box.value, caret) };
    drawButton();
    const on = await call<boolean>('start_dictation', { session: id }).catch(() => false);
    const { session } = dictationState;
    if (session?.id !== id) {
        // It was given up on while it started: whatever happened to that stop, the microphone goes off.
        if (on) void call('stop_dictation', { session: id, keepLastWords: false }).catch(() => {});
        return;
    }
    if (on) session.stage = 'listening';
    else dictationState.session = null;
    drawButton();
}

/** Close the microphone and let the last words come, as when the user presses the button again. */
function stopDictation(): void {
    const { session } = dictationState;
    if (session?.stage !== 'listening') {
        if (isListening()) cancelDictation();
        return;
    }
    session.stage = 'finishing';
    drawButton();
    void call('stop_dictation', { session: session.id, keepLastWords: true }).catch(() => {});
}

/** Close the microphone and drop what still comes: the message was sent, or is out of sight. */
function cancelDictation(): void {
    const { session } = dictationState;
    if (!session) return;
    dictationState.session = null;
    drawButton();
    void call('stop_dictation', { session: session.id, keepLastWords: false }).catch(() => {});
}

/** Stop unless the message box `key` is still the one shown; null when none is. */
function dictateOnlyIn(key: string | null): void {
    if (dictationState.session && dictationState.session.key !== key) cancelDictation();
}

function hear({ session: id, text, ended, error }: DictationHeard): void {
    const { session } = dictationState;
    if (session?.id !== id) return;
    if (text !== null) {
        const composer = openComposer();
        if (composer?.key !== session.key) {
            cancelDictation();
            return;
        }
        putWords(session, composer.box, text);
    }
    if (!ended) return;
    dictationState.session = null;
    drawButton();
    if (error) toast(error, 'error');
}

function putWords(session: Session, box: HTMLTextAreaElement, text: string): void {
    const { dictated, caret } = Logic.hearWords(Logic.followEdit(session.dictated, box.value), text, box.selectionEnd);
    session.dictated = dictated;
    if (box.value === dictated.value) return;
    // What the user has selected stays selected, unless the words change it.
    const selected = box.selectionEnd - box.selectionStart;
    const unmoved = selected > 0 && caret === box.selectionEnd;
    box.value = dictated.value;
    box.setSelectionRange(unmoved ? caret - selected : caret, caret);
    // As if typed: the draft is kept and the box grows.
    box.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText' }));
}

function takeSwitch(on: boolean): void {
    if (on === dictationState.on) return;
    dictationState.on = on;
    if (!on) cancelDictation();
    drawButton();
}

async function initDictation(): Promise<void> {
    window.addEventListener('vixen:providers-changed', (event) => {
        if (event instanceof CustomEvent) takeSwitch((event.detail as { preferences: Preferences }).preferences.dictation ?? true);
    });
    window.addEventListener('vixen:view-changed', (event) => {
        if (event instanceof CustomEvent && event.detail !== 'agents') cancelDictation();
    });
    document.addEventListener('visibilitychange', () => {
        if (document.hidden) cancelDictation();
    });
    // The message box keeps the keyboard and its caret when the button is clicked.
    document.addEventListener('mousedown', (event) => {
        if (closest(event, '[data-dictate]')) event.preventDefault();
    });
    document.addEventListener('click', (event) => {
        if (closest(event, '[data-dictate]')) toggleDictation();
    });
    // Before the others: Escape stops the microphone before it closes anything. In a dialog and
    // the terminal it keeps its own meaning.
    window.addEventListener(
        'keydown',
        (event) => {
            if (event.key !== 'Escape' || event.isComposing || !isListening()) return;
            if (!need('#dialog').hidden || !need('#palette').hidden || closest(event, '.terminal-panel')) return;
            event.preventDefault();
            event.stopImmediatePropagation();
            stopDictation();
        },
        true,
    );
    await listen<DictationHeard>('dictation-heard', ({ payload }) => hear(payload));
}

export { cancelDictation, dictateOnlyIn, dictationButtonHtml, initDictation, toggleDictation };
