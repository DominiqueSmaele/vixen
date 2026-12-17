import { expect, test } from 'vitest';
import type { UpdateStatus } from '../rust/UpdateStatus.ts';
import { busyAgents, checkResult, restartWarning, updateNotice } from '../updates-logic.ts';

const upToDate: UpdateStatus = { supported: true, current: '0.0.2', ready: null };
const ready: UpdateStatus = { supported: true, current: '0.0.2', ready: { version: '0.0.3', notes: 'Faster agents.' } };

test('no notice shows until an update has downloaded', () => {
    expect(updateNotice(null, false)).toBeNull();
    expect(updateNotice(upToDate, false)).toBeNull();
});

test('a downloaded update offers a restart, with its notes as the tooltip', () => {
    expect(updateNotice(ready, false)).toEqual({ text: 'Vixen 0.0.3 is ready', tooltip: 'Faster agents.', button: 'Restart to Update', busy: false });
});

test('an update without notes says what the button does instead', () => {
    const plain: UpdateStatus = { ...ready, ready: { version: '0.0.3', notes: ' ' } };
    expect(updateNotice(plain, false)?.tooltip).toBe('Restart Vixen to update to 0.0.3.');
});

test('the notice shows the restart is under way and cannot be pressed twice', () => {
    expect(updateNotice(ready, true)).toMatchObject({ button: 'Restarting…', busy: true });
});

test('check now says whether Vixen is up to date or which version is coming', () => {
    expect(checkResult(null)).toBe('Vixen is up to date.');
    expect(checkResult('0.0.3')).toBe('Vixen 0.0.3 is available. It downloads in the background.');
});

test('agents in a turn, waiting for approval or setting up count as working', () => {
    expect(busyAgents(['working', 'needs_you', 'preparing', 'idle', 'queued', 'failed'])).toBe(3);
    expect(busyAgents([])).toBe(0);
});

test('restarting warns only while agents work, in the right number', () => {
    expect(restartWarning(0)).toBeNull();
    expect(restartWarning(1)).toBe('1 agent is working; restarting stops its turn. It picks up where it left off when you click Continue.');
    expect(restartWarning(3)).toBe('3 agents are working; restarting stops their turns. They pick up where they left off when you click Continue.');
});
