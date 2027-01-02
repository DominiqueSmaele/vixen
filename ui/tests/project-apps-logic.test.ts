import { expect, test } from 'vitest';
import { appStatus, logKey, projectOf, shownAddress } from '../project-apps-logic.ts';

test('an app shows how it stands, and one that runs without answering is in trouble', () => {
    expect(appStatus({ state: 'stopped', error: null })).toEqual({ label: 'Stopped', tone: 'off' });
    expect(appStatus({ state: 'stopped', error: 'The app stopped by itself.' })).toEqual({ label: 'Error', tone: 'error' });
    expect(appStatus({ state: 'starting', error: null })).toEqual({ label: 'Starting…', tone: 'warning' });
    expect(appStatus({ state: 'starting', error: 'It doesn’t answer.' })).toEqual({ label: 'Not answering', tone: 'error' });
    expect(appStatus({ state: 'running', error: null })).toEqual({ label: 'Running', tone: 'ok' });
});

test('what was recorded for a project’s app is told apart from a task’s', () => {
    expect(projectOf('project:shop')).toBe('shop');
    expect(projectOf('a1b2')).toBe(null);
    expect(logKey('shop')).toBe('agent:project:shop');
});

test('an address shows as people say it', () => {
    expect([shownAddress('https://shop.test'), shownAddress('http://127.0.0.1:6100/')]).toEqual(['shop.test', '127.0.0.1:6100']);
});
