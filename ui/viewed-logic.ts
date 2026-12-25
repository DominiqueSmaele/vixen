// Which files of a task's changes the user marked as viewed. No DOM here.
//
// A mark holds the fingerprint of the changes that were on screen. It counts only while the
// file still has that one, so a file that changed since is no longer viewed.

import { type DiffComment, lineInDiff } from './agents-logic.ts';
import type { FileDiff } from './rust/FileDiff.ts';

/** A task's marks: by path, the fingerprint of the changes the user saw. */
type Marks = ReadonlyMap<string, string>;

/** Whether a file is viewed, was until its changes changed, or never was. */
type Mark = 'viewed' | 'changed' | 'none';

/** The most lines a file that wasn't viewed opens with by itself. */
const MAX_OPEN_LINES = 400;

function markOf(marks: Marks, file: Pick<FileDiff, 'path' | 'fingerprint'>): Mark {
    const seen = marks.get(file.path);
    return seen === undefined ? 'none' : seen === file.fingerprint ? 'viewed' : 'changed';
}

/** "3 of 8 viewed". */
function viewedLabel(marks: Marks, files: FileDiff[]): string {
    return `${files.filter((file) => markOf(marks, file) === 'viewed').length} of ${files.length} viewed`;
}

/**
 * Whether a file is drawn open. `before` is how it was last drawn: it stays as the user folded
 * it until its mark comes, which closes it, or goes, which opens it.
 */
function isOpen(mark: Mark, lines: number, before: { open: boolean; viewed: boolean } | undefined): boolean {
    const viewed = mark === 'viewed';
    if (before) return before.viewed === viewed ? before.open : !viewed;
    return mark === 'changed' || (mark === 'none' && lines <= MAX_OPEN_LINES);
}

/** What a folded file says of the comments on it that weren't sent, the one being written included; empty without any. */
function unsentLabel(file: FileDiff, comments: DiffComment[], draft: DiffComment | null): string {
    const unsent = [...comments, ...(draft?.text.trim() ? [draft] : [])].filter((comment) => lineInDiff([file], comment)).length;
    return unsent ? `${unsent} unsent ${unsent === 1 ? 'comment' : 'comments'}` : '';
}

/** Where a file is in the window, from its top to its bottom. */
type Place = { top: number; bottom: number };

/**
 * Which file the shortcut marks, by its index: the one with the keyboard, or else the first
 * that isn't viewed yet. Only one in sight, so nothing is marked unseen; -1 when there is none.
 */
function fileToMark(files: (Place & { viewed: boolean; focused: boolean })[], view: Place): number {
    const inSight = (file: Place) => file.bottom > view.top && file.top < view.bottom;
    const focused = files.findIndex((file) => file.focused && inSight(file));
    return focused >= 0 ? focused : files.findIndex((file) => !file.viewed && inSight(file));
}

export { fileToMark, isOpen, markOf, unsentLabel, viewedLabel };
export type { Mark, Marks };
