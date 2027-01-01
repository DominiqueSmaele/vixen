import { expect, test } from 'vitest';
import * as logic from '../requests-logic.ts';
import type { RequestDetail } from '../rust/RequestDetail.ts';
import type { RequestSummary } from '../rust/RequestSummary.ts';

const request = (fields: Partial<RequestSummary> = {}): RequestSummary => ({
    id: 'r1',
    agent_id: 'a1',
    received_at: '2027-01-01T10:00:00+01:00',
    kind: 'request',
    method: 'GET',
    url: '/orders',
    status: 200,
    duration_ms: 12,
    failed: false,
    queries: 0,
    most_repeated: 0,
    slow_queries: 0,
    ...fields,
});

const detail = (fields: Partial<RequestDetail> = {}): RequestDetail => ({
    summary: request(),
    route: '',
    queries: [],
    logs: [],
    jobs: [],
    dumps: [],
    http: [],
    left_out: 0,
    repeated: [],
    slow: [],
    ...fields,
});

const query = (duration_ms: number | null) => ({ sql: 'select 1', duration_ms, connection: '' });

test('a duration reads well from a fraction of a millisecond to seconds', () => {
    expect([0.256, 1.5, 9.999, 48.4, 999.4, 999.6, 1420, null].map(logic.duration)).toEqual(['0.26 ms', '1.5 ms', '10 ms', '48 ms', '999 ms', '1.0 s', '1.4 s', '']);
});

test('how a request or job ended shows in a word and a colour', () => {
    const ended = (fields: Partial<RequestSummary>) => [logic.answerLabel(request(fields)), logic.answerTone(request(fields))];
    expect(ended({})).toEqual(['200', 'ok']);
    expect(ended({ status: 302 })).toEqual(['302', 'warning']);
    expect(ended({ status: 404, failed: true })).toEqual(['404', 'error']);
    expect(ended({ failed: true }), 'answered, but logged an error').toEqual(['200', 'error']);
    expect(ended({ kind: 'job', status: null })).toEqual(['Ran', 'ok']);
    expect(ended({ kind: 'job', status: null, failed: true })).toEqual(['Failed', 'error']);
});

test('a search finds requests by path, method, status and task, and can keep to problems', () => {
    const requests = [
        request({ id: 'r1' }),
        request({ id: 'r2', agent_id: 'a2', method: 'POST', url: '/login', status: 500, failed: true }),
        request({ id: 'r3', url: '/slow', slow_queries: 2 }),
        request({ id: 'r4', url: '/rows', most_repeated: 9 }),
    ];
    const found = (words: string, problems = false) =>
        logic.filterRequests(requests, words, problems, (id) => (id === 'a2' ? 'Fix the sign-in' : 'Orders page')).map((item) => item.id);
    expect(found('')).toEqual(['r1', 'r2', 'r3', 'r4']);
    expect(found('', true)).toEqual(['r2', 'r3', 'r4']);
    expect(found(' post ')).toEqual(['r2']);
    expect(found('500')).toEqual(['r2']);
    expect(found('SIGN-IN')).toEqual(['r2']);
    expect(found('orders', true)).toEqual(['r3', 'r4']);
    expect(logic.flags(request({ most_repeated: 9, slow_queries: 2 }))).toEqual(['Repeats 9×', '2 slow']);
});

test('only parts with something in them show, and the one picked last is kept when it can be', () => {
    const open = detail({ queries: [query(1)], logs: [{ level: 'info', message: 'Hi', context: '' }] });
    expect(logic.partsOf(open).map((entry) => entry.label)).toEqual(['Queries', 'Log']);
    expect(logic.partToShow(open, 'logs')).toBe('logs');
    expect(logic.partToShow(open, 'http')).toBe('queries');
    expect(logic.partToShow(detail(), 'queries')).toBe(null);
});

test('an open request outlives the newest hundred, but not its task', () => {
    expect(logic.staysOpen(request({ id: 'dropped' }), [request({ id: 'newer' })])).toBe(true);
    expect(logic.staysOpen(request(), [request({ agent_id: 'a2' })])).toBe(false);
});

test('each query is marked with how often it repeats and whether it is slow', () => {
    const marks = logic.queryMarks({ repeated: [{ sql: 'select ?', duration_ms: 3, queries: [0, 2, 3] }], slow: [2, 4] });
    expect(marks.get(0)).toEqual({ times: 3, slow: false });
    expect(marks.get(1)).toBeUndefined();
    expect(marks.get(2)).toEqual({ times: 3, slow: true });
    expect(marks.get(4)).toEqual({ times: 0, slow: true });
});

test('the queries’ time is a sum of those measured', () => {
    expect(logic.queriesTook(detail({ queries: [query(1.5), query(null), query(2)] }))).toBe(3.5);
    expect(logic.queriesTook(detail({ queries: [query(null)] }))).toBe(null);
});

test('log levels of every runtime get their colour', () => {
    expect(['ERROR', 'fatal', 'warning', 'warn', 'info', ''].map(logic.levelTone)).toEqual(['error', 'error', 'warning', 'warning', null, null]);
});
