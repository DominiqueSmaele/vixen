// Keeping the user's corrections as instructions of the project: which words in a message box are
// the user's own, and which of their messages an instruction can start from. No DOM here;
// agents.ts holds the boxes. `agents/corrections.rs` does the rest.

import type { AgentView } from './rust/AgentView.ts';
import type { Entry } from './rust/Entry.ts';
import type { InstructionOffer } from './rust/InstructionOffer.ts';
import type { KeptInstruction } from './rust/KeptInstruction.ts';
import type { Project } from './rust/Project.ts';
import { isScratch } from './agents-logic.ts';
import { typedByUser } from './recall-logic.ts';

/** The text in a message box, and for each of its characters whether the user typed or said it. */
export type Words = { text: string; marks: string };

const OWN = 'o';
const OTHER = '-';

/** What stands for the words that aren't the user's. `agents/corrections.rs` knows it too. */
export const GAP = '[…]';

/** The ways text comes into a box as the user types it, or `dictation.ts` for them; pasting and dropping have their own. */
const TYPING = new Set(['insertText', 'insertLineBreak', 'insertParagraph', 'insertCompositionText', 'insertFromComposition', 'insertReplacementText', 'insertFromDictation']);

/** Whether an input event of this type holds the user's own words. Unknown ones don't. */
export function isTyping(inputType: string): boolean {
    return TYPING.has(inputType);
}

const isHigh = (char: string | undefined) => !!char && char >= '\uD800' && char <= '\uDBFF';
const isLow = (char: string | undefined) => !!char && char >= '\uDC00' && char <= '\uDFFF';

/** The words once the box holds `next`: what came in is the user's own only when `typed`. */
export function follow(words: Words | undefined, next: string, typed: boolean): Words {
    const { text, marks } = words ?? { text: '', marks: '' };
    if (text === next) return { text, marks };
    const shortest = Math.min(text.length, next.length);
    let start = 0;
    while (start < shortest && text[start] === next[start]) start++;
    // An emoji is two characters here: never one half the user's and the other not.
    if (isHigh(text[start - 1])) start--;
    let end = 0;
    while (end < shortest - start && text[text.length - 1 - end] === next[next.length - 1 - end]) end++;
    if (isLow(text[text.length - end])) end--;
    const came = (typed ? OWN : OTHER).repeat(next.length - start - end);
    return { text: next, marks: marks.slice(0, start) + came + marks.slice(marks.length - end) };
}

/**
 * The user's own words in a message, with a gap where there were others: a sentence with a hole
 * in it isn't one they wrote. Empty when none are theirs.
 */
export function ownWords({ text, marks }: Words): string {
    let own = '';
    let said = '';
    for (let at = 0; at < text.length;) {
        const other = marks[at] === OTHER;
        const next = marks.indexOf(other ? OWN : OTHER, at);
        const run = text.slice(at, next < 0 ? text.length : next);
        at += run.length;
        if (!other) said += run;
        if (!other || !run.trim()) own += run;
        else own += (run.startsWith('\n') ? '\n' : '') + GAP + (run.endsWith('\n') ? '\n' : '');
    }
    return said.trim() ? own : '';
}

/** Whether an instruction of the project can start from this message: one the user wrote, in a project. */
export function canKeep(agent: AgentView | null, entry: Entry, project: Project | null | undefined): boolean {
    return !!agent && !!project && !isScratch(project) && entry.kind === 'user' && typedByUser(entry, agent.role);
}

/** What the offer's field holds: what the user made of it, unless that was another offer. */
export function offerText(offer: InstructionOffer, edited: InstructionOffer | undefined): string {
    return edited?.entry === offer.entry ? edited.text : offer.text;
}

/** What Vixen says once an instruction was kept. */
export function keptNotice({ added }: KeptInstruction): string {
    return added ? 'Saved for later tasks. Change it in the project’s settings.' : 'The project’s instructions already say this.';
}
