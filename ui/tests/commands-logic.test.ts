import { expect, test } from 'vitest';
import { allCommands, commandQuery, matching, menuKey, ownAction, runsAtOnce, sideQuestion } from '../commands-logic.ts';
import type { ChatCommand } from '../rust/ChatCommand.ts';

const command = (name: string, fields: Partial<ChatCommand> = {}): ChatCommand => ({ name, description: '', argument_hint: '', kind: 'command', ...fields });
const names = (commands: ChatCommand[]) => commands.map(({ name }) => name);
const press = (key: string, held = {}) => ({ key, shiftKey: false, metaKey: false, ctrlKey: false, altKey: false, isComposing: false, ...held });

test('a command is being typed only while its name is, at the start of the message', () => {
    expect(commandQuery('/', 1)).toEqual({ text: '', skillsOnly: false });
    expect(commandQuery('/com', 4)).toEqual({ text: 'com', skillsOnly: false });
    for (const text of ['', 'Run /com', '/compact now', '/Users/me', ' /com']) expect(commandQuery(text, text.length), text).toBeNull();
    expect(commandQuery('/com', 0), 'the caret is before the slash').toBeNull();
});

test('/skills finds among skills only, by what follows it', () => {
    expect(commandQuery('/skills', 7)).toEqual({ text: '', skillsOnly: true });
    expect(commandQuery('/skills fix', 11)).toEqual({ text: 'fix', skillsOnly: true });
    const commands = [command('fixup'), command('fix', { kind: 'skill' })];
    expect(names(matching(commands, { text: 'fix', skillsOnly: true }))).toEqual(['fix']);
});

test('the best match comes first: the name, its start, a part of it, then the description', () => {
    const commands = [
        command('review', { description: 'Compare with main' }),
        command('incompact'),
        command('plugin:compose', { kind: 'skill' }),
        command('compactor'),
        command('compact'),
        command('comp'),
    ];
    expect(names(matching(commands, { text: 'comp', skillsOnly: false }))).toEqual(['comp', 'compactor', 'compact', 'plugin:compose', 'incompact', 'review']);
    expect(names(matching(commands, { text: 'COMPACT', skillsOnly: false }))[0]).toBe('compact');
});

test('Vixen’s own commands stand in for the agent’s of the same name', () => {
    const all = names(allCommands([command('model'), command('compact')]));
    expect(all.filter((name) => name === 'model')).toHaveLength(1);
    expect(all).toContain('compact');
});

test('Vixen takes only its own commands, and only as a whole message', () => {
    expect(ownAction('/model ')).toBe('model');
    expect(ownAction('/effort')).toBe('model');
    expect(ownAction('/skills fix')).toBe('skills');
    expect(ownAction('/plan')).toBe('plan');
    expect(ownAction('/plan the release')).toBeNull();
    expect(ownAction('/compact')).toBeNull();
});

test('/btw takes the question after it, on one line or more, and works without one', () => {
    expect(ownAction('/btw')).toBe('side');
    expect(ownAction('/btw why two tables?')).toBe('side');
    expect(sideQuestion(' /btw  why two\ntables? ')).toBe('why two\ntables?');
    expect(sideQuestion('/btw ')).toBe('');
    for (const text of ['/btwice', 'And /btw this', 'btw', '']) expect(sideQuestion(text), text).toBeNull();
});

test('/btw waits for its question once picked, and isn’t offered before there is a task', () => {
    const btw = allCommands([]).find(({ name }) => name === 'btw');
    expect(btw && runsAtOnce(btw, '/bt')).toBe(false);
    expect(names(allCommands([command('btw')], false))).not.toContain('btw');
});

test('a command that takes more, and a skill, wait for it unless typed whole', () => {
    expect(runsAtOnce(command('compact'), '/com')).toBe(true);
    expect(runsAtOnce(command('loop', { argument_hint: '[interval]' }), '/lo')).toBe(false);
    expect(runsAtOnce(command('tidy', { kind: 'skill' }), '/ti')).toBe(false);
    expect(runsAtOnce(command('tidy', { kind: 'skill' }), '/tidy')).toBe(true);
});

test('the menu leaves Enter alone when nothing matches, and ⇧Tab to Plan', () => {
    expect(menuKey(press('Enter'), 2)).toBe('run');
    expect(menuKey(press('Tab'), 2)).toBe('complete');
    expect(menuKey(press('Enter'), 0)).toBeNull();
    expect(menuKey(press('Escape'), 0)).toBe('close');
    expect(menuKey(press('Tab', { shiftKey: true }), 2)).toBeNull();
    expect(menuKey(press('a'), 2)).toBeNull();
});

test('when ⌘Enter sends, it runs the marked command and Enter only puts it in the message', () => {
    expect(menuKey(press('Enter'), 2, 'command_enter')).toBe('complete');
    expect(menuKey(press('Enter', { metaKey: true }), 2, 'command_enter')).toBe('run');
    expect(menuKey(press('Enter', { metaKey: true }), 0, 'command_enter'), 'the message is sent as typed').toBeNull();
    expect(menuKey(press('Enter', { shiftKey: true }), 2, 'command_enter')).toBeNull();
    expect(menuKey(press('Tab'), 2, 'command_enter')).toBe('complete');
});
