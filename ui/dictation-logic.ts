// Where dictated words go in a message: at the caret, growing and changing as macOS recognises
// more, around whatever the user types meanwhile. No DOM here.

/** A message being dictated into, and the part of it that is dictated and may still change. */
export type Dictated = {
    /** The message as it was last seen. */
    value: string;
    /** Where the changing part starts, and how long it is. */
    at: number;
    length: number;
    /** Everything said so far, and what of it the user has edited since and is left alone. */
    heard: string;
    settled: string;
};

/** Dictate into a message from the caret on. */
export function dictateAt(value: string, caret: number): Dictated {
    return { value, at: caret, length: 0, heard: '', settled: '' };
}

/**
 * Follow what the user changed in the message. An edit before the dictated part moves it. One in
 * it, or right behind it, settles what's there: new words come after both.
 */
export function followEdit(dictated: Dictated, value: string): Dictated {
    const old = dictated.value;
    if (value === old) return dictated;
    let start = 0;
    while (start < old.length && start < value.length && old[start] === value[start]) start++;
    let same = 0;
    while (same < old.length - start && same < value.length - start && old.at(-1 - same) === value.at(-1 - same)) same++;
    const oldEnd = old.length - same;
    const newEnd = value.length - same;
    const end = dictated.at + dictated.length;
    if (oldEnd <= dictated.at) return { ...dictated, value, at: dictated.at + newEnd - oldEnd };
    if (start > end || (start === end && newEnd === start)) return { ...dictated, value };
    return { ...dictated, value, at: newEnd + Math.max(0, end - oldEnd), length: 0, settled: dictated.heard };
}

/** What was said after `settled`. macOS may have changed its mind about that part, so then it goes by the number of words. */
function saidAfter(settled: string, heard: string): string {
    if (heard.startsWith(settled)) return heard.slice(settled.length).trim();
    const words = settled.split(/\s+/).filter(Boolean).length;
    // Without spaces between words, as in Japanese, it goes by the number of characters.
    if (words === 1 && !/\s/.test(heard)) return heard.slice(settled.length);
    return heard.split(/\s+/).filter(Boolean).slice(words).join(' ');
}

/** Where words join what's there with a space: not at brackets, quotes or punctuation, or beside Chinese and Japanese, which use none. */
const JOINS_AFTER = /[^\s([{"'“‘\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}]$/u;
const JOINS_BEFORE = /^[^\s.,;:!?)\]}"'”’\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}]/u;

/** Put everything said so far in the message, leaving a caret elsewhere in it where it is. */
export function hearWords(dictated: Dictated, heard: string, caret: number): { dictated: Dictated; caret: number } {
    const { value, at, length, settled } = dictated;
    const before = value.slice(0, at);
    const after = value.slice(at + length);
    const said = saidAfter(settled, heard);
    const words = said && `${JOINS_AFTER.test(before) ? ' ' : ''}${said}${JOINS_BEFORE.test(after) ? ' ' : ''}`;
    const end = at + length;
    const moved = caret >= end ? caret + words.length - length : Math.min(caret, at + words.length);
    return { dictated: { value: before + words + after, at, length: words.length, heard, settled }, caret: moved };
}

/** What the microphone button does and says at each stage. */
export function dictationLabel(stage: 'off' | 'starting' | 'listening'): { title: string; label: string } {
    if (stage === 'starting') return { title: 'Stop dictating', label: 'Starting…' };
    if (stage === 'listening') return { title: 'Stop dictating', label: 'Listening' };
    return { title: 'Dictate', label: '' };
}
