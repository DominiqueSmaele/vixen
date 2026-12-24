// Files named in replies: which words can be one, and the lines the panel shows. No DOM, no
// Tauri, so it can be tested without a browser.

import type { FileDiff } from './rust/FileDiff.ts';

/** A file as a reply names it, with the line it points at. */
type Mention = { name: string; line: number | null };

/** A line of the file as it is now, and whether the task added it. */
type FileLine = { number: number; text: string; added: boolean };

/**
 * The file `text` may name, such as `routes/web.php:12` or `web.php#L12`. Whether it exists is
 * for Rust to say; this only keeps out what can't be one, such as code with spaces.
 */
function mention(text: string): Mention | null {
    const parts = /^([^\s:#`'"<>|*?;,={}\\]+)(?::(\d+)(?::\d+|-\d+)?|#L(\d+)(?:-L?\d+)?)?$/.exec(text.trim());
    const name = parts?.[1] ?? '';
    if (!/[./]/.test(name) || !/[\p{L}\p{N}]/u.test(name) || name.endsWith('/') || name.startsWith('//')) return null;
    const line = Number(parts?.[2] ?? parts?.[3] ?? 0);
    return { name, line: line > 0 ? line : null };
}

/** The file's lines, those `diff` added marked. The end of the last line starts no new one. */
function fileLines(text: string, diff: FileDiff | null): FileLine[] {
    const added = new Set(diff?.hunks.flatMap((hunk) => hunk.lines.filter((line) => line.kind === 'added').map((line) => line.new_number)));
    const lines = text.split(/\r?\n/);
    if (lines.at(-1) === '') lines.pop();
    return lines.map((line, index) => ({ number: index + 1, text: line, added: added.has(index + 1) }));
}

export { fileLines, mention };
export type { FileLine, Mention };
