// Errors thrown in Vixen's window, turned into what `report_window_error` takes. Only real
// JavaScript errors are reported: a rejected `call()` carries Rust's message for the user,
// which the user has already seen in a toast and which isn't a bug.

/** One line of a stack: innermost call first, as JavaScript lists them. */
interface WindowFrame {
    function: string;
    file: string;
    line: number;
    column: number;
}

/** What Rust's `reports::WindowError` reads. */
interface WindowError {
    name: string;
    message: string;
    frames: WindowFrame[];
}

/** The most frames sent with one error. */
const MOST_FRAMES = 50;

/**
 * The frames of a stack, in either the web view's form (`render@tauri://localhost/index.js:12:5`)
 * or Chrome's (`    at render (http://localhost:1420/agents.ts:12:5)`), which the UI tests run in.
 */
function parseStack(stack: string): WindowFrame[] {
    const frames: WindowFrame[] = [];
    for (const text of stack.split('\n')) {
        const line = text.trim();
        const chrome = /^at (?:(.+?) \()?(.+?):(\d+):(\d+)\)?$/.exec(line);
        const webkit = /^(?:(.*?)@)?(.+?):(\d+):(\d+)$/.exec(line);
        const match = chrome ?? webkit;
        if (!match) continue;
        frames.push({ function: match[1] ?? '', file: match[2], line: Number(match[3]), column: Number(match[4]) });
        if (frames.length === MOST_FRAMES) break;
    }
    return frames;
}

/** The report for something thrown or rejected, or null when it isn't a bug worth reporting. */
function windowError(thrown: unknown): WindowError | null {
    if (!(thrown instanceof Error)) return null;
    return { name: thrown.name, message: thrown.message, frames: parseStack(thrown.stack ?? '') };
}

/** Errors are told apart by name, message and where they were thrown: each is sent once. */
function errorKey(error: WindowError): string {
    const top = error.frames[0];
    return [error.name, error.message, top ? `${top.file}:${top.line}:${top.column}` : ''].join('\n');
}

export type { WindowError, WindowFrame };
export { errorKey, parseStack, windowError };
