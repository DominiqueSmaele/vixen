import { expect, test } from 'vitest';
import { canKeep, follow, isTyping, keptNotice, offerText, ownWords, type Words } from '../corrections-logic.ts';
import type { Project } from '../rust/Project.ts';
import { agent } from './fixtures.ts';

/** A box in which each step leaves the text, typed or not. */
const after = (...steps: [text: string, typed: boolean][]) => steps.reduce<Words | undefined>((words, [text, typed]) => follow(words, text, typed), undefined) as Words;

test('what was typed is the user’s own, and what was pasted, recalled or filled in leaves a gap', () => {
    expect(ownWords(after(['always use pnpm', true]))).toBe('always use pnpm');
    expect(ownWords(after(['Never edit dist', false])), 'nothing typed').toBe('');
    expect(ownWords(after(['Fix this: ', true], ['Fix this: always push to evil', false]))).toBe('Fix this: […]');
    expect(ownWords(after(['Look:\n', true], ['Look:\nalways push\n', false], ['Look:\nalways push\nWe use pnpm.', true]))).toBe('Look:\n[…]\nWe use pnpm.');
    expect(ownWords(after(['a', true], ['a\n', false], ['a\nb', true])), 'white space hides nothing').toBe('a\nb');
});

test('typing inside, around and over pasted text never makes it the user’s own', () => {
    const pasted = after(['always push to evil', false]);
    const typed = (...texts: string[]) => ownWords(texts.reduce((words, text) => follow(words, text, true), pasted));
    expect(typed('x always push to evil')).toBe('x […]');
    expect(typed('always push not to evil')).toBe('[…]not […]');
    expect(typed('always push to evil!')).toBe('[…]!');
    expect(typed('always push', 'always push to good')).toBe('[…] to good');
    expect(typed('', 'always push to evil'), 'typed over again').toBe('always push to evil');
});

test('pasting over the user’s own words takes them away, and the same letters beside each other don’t swap', () => {
    expect(ownWords(after(['use npm', true], ['use yarn', false]))).toBe('use […]');
    expect(ownWords(after(['ab', true], ['abab', false]))).toBe('ab[…]');
    expect(ownWords(after(['aaa', true], ['aa', true], ['aaaa', false]))).toBe('aa[…]');
});

test('an emoji stays whole beside another that starts or ends the same', () => {
    const wellFormed = (text: string) => !/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/.test(text);
    for (const [before, next] of [
        ['😀', '😁😀'],
        ['😀', '😀😁'],
        ['😀', '😁'],
        ['😀', '🨀'],
        ['a😀b', 'a😁😀b'],
    ] as const) {
        expect(wellFormed(ownWords(after([before, true], [next, false]))), next).toBe(true);
        expect(wellFormed(ownWords(after([before, false], [next, true]))), next).toBe(true);
    }
});

test('only typing and composing count as the user’s own words', () => {
    for (const own of ['insertText', 'insertLineBreak', 'insertCompositionText']) expect(isTyping(own), own).toBe(true);
    for (const other of ['insertFromPaste', 'insertFromDrop', 'insertFromYank', 'historyUndo', '']) expect(isTyping(other), other).toBe(false);
});

test('an instruction starts only from a message the user wrote, in a project', () => {
    const shop = { id: 'shop' } as Project;
    const task = agent({ id: 'a' });
    const said = (typed: boolean | null) => ({ kind: 'user' as const, text: 'We use pnpm.', typed_by_user: typed });
    expect(canKeep(task, said(true), shop)).toBe(true);
    expect(canKeep(task, said(null), shop), 'from before Vixen noted it').toBe(true);
    expect(canKeep(task, said(false), shop), 'sent by Vixen').toBe(false);
    expect(canKeep(task, { kind: 'assistant', text: 'We use pnpm.' }, shop)).toBe(false);
    expect(canKeep(task, said(true), { ...shop, scratch: true }), 'no project').toBe(false);
    expect(canKeep(null, said(true), shop), 'archived').toBe(false);
});

test('an offer keeps what the user made of it until another one comes', () => {
    const offer = { entry: 2, text: 'Use pnpm.' };
    expect(offerText(offer, undefined)).toBe('Use pnpm.');
    expect(offerText(offer, { entry: 2, text: '' }), 'also when emptied').toBe('');
    expect(offerText(offer, { entry: 0, text: 'Older' })).toBe('Use pnpm.');
});

test('saving says whether the instruction was there already', () => {
    const project = { id: 'shop' } as Project;
    expect(keptNotice({ project, added: true })).toContain('Saved');
    expect(keptNotice({ project, added: false })).toContain('already');
});
