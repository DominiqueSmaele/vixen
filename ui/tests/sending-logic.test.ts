import { expect, test } from 'vitest';
import { isComposingKey, sends, sendWithFrom, sendWithHelp, withSendKey, type Press } from '../sending-logic.ts';

const enter = (held: Partial<Press> = {}): Press => ({ key: 'Enter', shiftKey: false, metaKey: false, ctrlKey: false, altKey: false, isComposing: false, ...held });

test('Enter sends by default, and Shift+Enter makes a new line', () => {
    expect(sends(enter(), 'enter')).toBe(true);
    expect(sends(enter({ metaKey: true }), 'enter'), '⌘Enter sends too, as it always did').toBe(true);
    expect(sends(enter({ shiftKey: true }), 'enter')).toBe(false);
    expect(sends({ ...enter(), key: 'a' }, 'enter')).toBe(false);
});

test('with ⌘Enter picked only that sends, and every other Enter makes a new line', () => {
    expect(sends(enter({ metaKey: true }), 'command_enter')).toBe(true);
    for (const held of [{}, { shiftKey: true }, { ctrlKey: true }, { altKey: true }, { metaKey: true, shiftKey: true }, { metaKey: true, altKey: true }]) {
        expect(sends(enter(held), 'command_enter'), JSON.stringify(held)).toBe(false);
    }
});

test('the Enter that picks a word in an input method never sends', () => {
    expect(sends(enter({ isComposing: true }), 'enter')).toBe(false);
    expect(sends(enter({ isComposing: true, metaKey: true }), 'command_enter')).toBe(false);
});

test('hints name the key that sends, and settings without one mean Enter', () => {
    expect(withSendKey('Send ({key})', sendWithFrom(undefined))).toBe('Send (Enter)');
    expect(withSendKey('Send ({key})', sendWithFrom('command_enter'))).toBe('Send (⌘Enter)');
    expect(sendWithHelp('command_enter')).toBe('Enter makes a new line.');
});

test('the Enter that ends a word in an input method is known in every browser', () => {
    const press = (held: Partial<Parameters<typeof isComposingKey>[0]>) => isComposingKey({ key: 'Enter', keyCode: 13, isComposing: false, ...held });
    expect(press({ isComposing: true }), 'as Chrome says it').toBe(true);
    expect(press({ keyCode: 229 }), 'as WebKit does').toBe(true);
    expect(press({})).toBe(false);
    expect(press({ key: 'Dead', keyCode: 229 }), 'an accent’s key').toBe(false);
});
