import { expect, test } from 'vitest';
import * as logic from '../claude-accounts-logic.ts';
import type { ClaudeAccount } from '../rust/ClaudeAccount.ts';
import type { ClaudeSignIn } from '../rust/ClaudeSignIn.ts';
import { agent } from './fixtures.ts';

const account = (fields: Partial<ClaudeAccount> = {}): ClaudeAccount => ({ id: '', name: 'Default', usage: null, limited_until: null, ...fields });
const signIn = (fields: Partial<ClaudeSignIn> = {}): ClaudeSignIn => ({ id: '', signed_in: true, plan: 'Claude Max plan', email: 'ann@example.com', same_as: null, ...fields });
const accounts = [account(), account({ id: 'w', name: 'Work' }), account({ id: 'o', name: 'Own' })];

test('an account is at its limit while a task on it waits, or while Vixen remembers so', () => {
    const waiting = (claude_account: string | null, until: number, whole_plan = true) => agent({ claude_account, limit_wait: { until, whole_plan } });
    expect(logic.limitedUntil(null, [waiting(null, 300)], accounts, 100)).toBe(300);
    expect(logic.limitedUntil('w', [waiting(null, 300)], accounts, 100), 'another account’s').toBeNull();
    expect(logic.limitedUntil('w', [waiting('w', 300, false)], accounts, 100), 'one model’s own limit').toBeNull();
    expect(logic.limitedUntil('w', [], [account({ id: 'w', limited_until: 400 })], 100)).toBe(400);
    expect(logic.limitedUntil('w', [], [account({ id: 'w', limited_until: 400 })], 400), 'reset').toBeNull();
});

test('a stopped task is offered the other signed-in accounts, without those that can’t help', () => {
    const now = new Date(2026, 11, 15, 10, 0);
    const later = now.getTime() / 1000 + 3600;
    const choices = (current: string | null, known: ClaudeAccount[], signIns: ClaudeSignIn[]) =>
        logic.accountChoices(agent({ claude_account: current }), [], known, signIns, now).map((choice) => [choice.id, choice.disabled]);
    const all = [signIn(), signIn({ id: 'w' }), signIn({ id: 'o' })];
    expect(choices(null, accounts, all)).toEqual([
        ['w', false],
        ['o', false],
    ]);
    expect(choices('w', accounts, all), 'back to the default one too').toEqual([
        ['', false],
        ['o', false],
    ]);
    expect(choices(null, accounts, [signIn(), signIn({ id: 'w', signed_in: false })]), 'not signed in, or not known to be').toEqual([]);
    expect(choices(null, [account(), account({ id: 'w', name: 'Work', limited_until: later })], all)).toEqual([['w', true]]);
    const twins = [signIn(), signIn({ id: 'w' }), signIn({ id: 'o', same_as: 'Work' })];
    expect(choices('o', accounts, twins), 'one sign-in has one limit').toEqual([
        ['', false],
        ['w', true],
    ]);
});

test('an account says how it is signed in and what is known of its usage', () => {
    const usage = { session: { utilization: 0.4, resets_at: 500, status: 'allowed' }, weekly: { utilization: 0.1, resets_at: 50, status: 'allowed' } };
    expect(logic.usageText({ usage }, 100)).toBe('Session 40% · Week 0%');
    expect(logic.usageText({ usage: null }, 100)).toBe('Usage not known yet');
    expect(logic.accountStatus(account({ usage }), signIn(), 100)).toBe('Claude Max plan · ann@example.com · Session 40% · Week 0%');
    expect(logic.accountStatus(account(), undefined, 100)).toBe('Checking the sign-in…');
    expect(logic.accountStatus(account(), signIn({ signed_in: false }), 100)).toBe('Not signed in.');
    expect(logic.accountStatus(account(), signIn({ same_as: 'Default' }), 100)).toContain('Same sign-in as “Default”');
});

test('a task names its account only when that isn’t the default one', () => {
    expect(logic.accountName(agent(), accounts)).toBeNull();
    expect(logic.accountName(agent({ claude_account: 'w' }), accounts)).toBe('Work');
    expect(logic.accountName(agent({ claude_account: 'w', runtime: 'codex' }), accounts)).toBeNull();
});
