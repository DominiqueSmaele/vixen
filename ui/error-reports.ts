// Sends errors thrown in the window to Rust, which reports them while the user lets it
// (Settings › General › Error reports). Uses `call()` from app.ts.
import { call } from './app.ts';
import { errorKey, windowError } from './errors-logic.ts';

/** Errors already sent, so one thrown on every render is sent once. */
const sent = new Set<string>();

function report(thrown: unknown): void {
    const error = windowError(thrown);
    if (!error) return;
    const key = errorKey(error);
    if (sent.has(key)) return;
    sent.add(key);
    // A report that can't be sent is dropped: reporting must never cause another error.
    call('report_window_error', { error }).catch(() => {});
}

function installErrorReports(): void {
    window.addEventListener('error', (event) => report(event.error));
    window.addEventListener('unhandledrejection', (event) => report(event.reason));
}

export { installErrorReports };
