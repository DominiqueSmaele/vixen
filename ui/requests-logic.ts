// What the Requests view shows, worked out without the DOM: how a request fared, what stands out
// in it, which ones a search finds, and the parts one has to read.
import type { RequestDetail } from './rust/RequestDetail.ts';
import type { RequestSummary } from './rust/RequestSummary.ts';

type Tone = 'ok' | 'warning' | 'error';
/** One kind of thing a request did, as a tab of its own. */
type Part = 'queries' | 'logs' | 'dumps' | 'jobs' | 'http';

/** `1.25 ms`, `48 ms` or `1.4 s`; empty when it wasn't measured. */
function duration(ms: number | null): string {
    if (ms == null) return '';
    if (ms >= 999.5) return `${(ms / 1000).toFixed(1)} s`;
    return ms < 9.995 ? `${Number(ms.toFixed(2))} ms` : `${Math.round(ms)} ms`;
}

/** `1 query` or `3 queries`. */
function count(number: number, one: string, many: string): string {
    return `${number} ${number === 1 ? one : many}`;
}

/** What goes before the path: the method, or that it's a job. */
function methodLabel(request: Pick<RequestSummary, 'kind' | 'method'>): string {
    return request.kind === 'job' ? 'JOB' : request.method;
}

/** How it ended, in a word or number: its status, or for a job whether it failed. */
function answerLabel(request: Pick<RequestSummary, 'kind' | 'status' | 'failed'>): string {
    if (request.status != null) return String(request.status);
    if (request.failed) return 'Failed';
    return request.kind === 'job' ? 'Ran' : 'No status';
}

/** Red for what failed, though the page may have answered 200; amber for redirects. */
function answerTone(request: Pick<RequestSummary, 'status' | 'failed'>): Tone {
    if (request.failed) return 'error';
    return request.status != null && request.status >= 300 ? 'warning' : 'ok';
}

/** What stands out in its queries, each in a few words. */
function flags(request: Pick<RequestSummary, 'most_repeated' | 'slow_queries'>): string[] {
    const found: string[] = [];
    if (request.most_repeated > 0) found.push(`Repeats ${request.most_repeated}×`);
    if (request.slow_queries > 0) found.push(`${request.slow_queries} slow`);
    return found;
}

/** Whether there is something to look into. */
function hasProblem(request: RequestSummary): boolean {
    return request.failed || flags(request).length > 0;
}

/**
 * The requests a search finds, by path, method, status or the task's title (`titleOf`), and with
 * `problemsOnly` just the ones to look into.
 */
function filterRequests(requests: RequestSummary[], query: string, problemsOnly: boolean, titleOf: (agentId: string) => string): RequestSummary[] {
    const words = query.trim().toLowerCase();
    return requests.filter(
        (request) =>
            (!problemsOnly || hasProblem(request)) &&
            (!words || [request.url, methodLabel(request), answerLabel(request), titleOf(request.agent_id)].some((field) => field.toLowerCase().includes(words))),
    );
}

/** The parts an open request has something in, with how much. */
function partsOf(detail: RequestDetail): { part: Part; label: string; count: number }[] {
    const all: { part: Part; label: string; count: number }[] = [
        { part: 'queries', label: 'Queries', count: detail.queries.length },
        { part: 'logs', label: 'Log', count: detail.logs.length },
        { part: 'dumps', label: 'Dumps', count: detail.dumps.length },
        { part: 'jobs', label: 'Jobs', count: detail.jobs.length },
        { part: 'http', label: 'HTTP', count: detail.http.length },
    ];
    return all.filter((entry) => entry.count > 0);
}

/** The part to show: the one picked last while this request has it, or else its first. */
function partToShow(detail: RequestDetail, picked: Part): Part | null {
    const parts = partsOf(detail).map((entry) => entry.part);
    return parts.includes(picked) ? picked : (parts[0] ?? null);
}

/**
 * Whether an open request stays open now that `requests` is what Vixen keeps. One dropped for
 * newer ones of its task does, as the user may be reading it; one whose task is gone doesn't.
 */
function staysOpen(open: Pick<RequestSummary, 'agent_id'>, requests: RequestSummary[]): boolean {
    return requests.some((request) => request.agent_id === open.agent_id);
}

/** A log line's level as a tone; null for one that says nothing is wrong. */
function levelTone(level: string): Tone | null {
    const name = level.toLowerCase();
    if (['error', 'critical', 'fatal', 'alert', 'emergency'].includes(name)) return 'error';
    return name.startsWith('warn') ? 'warning' : null;
}

/** For each query, by its place: how often it repeats, and whether it's slow. */
function queryMarks(detail: Pick<RequestDetail, 'repeated' | 'slow'>): Map<number, { times: number; slow: boolean }> {
    const marks = new Map<number, { times: number; slow: boolean }>();
    for (const group of detail.repeated) for (const place of group.queries) marks.set(place, { times: group.queries.length, slow: false });
    for (const place of detail.slow) marks.set(place, { times: marks.get(place)?.times ?? 0, slow: true });
    return marks;
}

/** How long all of an open request's queries took together; null when none was measured. */
function queriesTook(detail: Pick<RequestDetail, 'queries'>): number | null {
    const measured = detail.queries.flatMap((query) => query.duration_ms ?? []);
    return measured.length ? measured.reduce((total, ms) => total + ms, 0) : null;
}

export { answerLabel, answerTone, count, duration, filterRequests, flags, hasProblem, levelTone, methodLabel, partToShow, partsOf, queriesTook, queryMarks, staysOpen };
export type { Part, Tone };
