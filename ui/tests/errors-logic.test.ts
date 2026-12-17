import { expect, test } from 'vitest';
import { errorKey, parseStack, windowError } from '../errors-logic.ts';

test('a stack from the web view is read innermost call first', () => {
    const stack = ['renderTitle@tauri://localhost/assets/index.js:120:9', 'tauri://localhost/assets/index.js:40:3', '@tauri://localhost/assets/index.js:7:1', '[native code]'].join(
        '\n',
    );
    expect(parseStack(stack)).toStrictEqual([
        { function: 'renderTitle', file: 'tauri://localhost/assets/index.js', line: 120, column: 9 },
        { function: '', file: 'tauri://localhost/assets/index.js', line: 40, column: 3 },
        { function: '', file: 'tauri://localhost/assets/index.js', line: 7, column: 1 },
    ]);
});

test('a stack from chrome is read too', () => {
    const stack = [
        "TypeError: Cannot read properties of undefined (reading 'title')",
        '    at renderTitle (http://localhost:1420/agents.ts:12:5)',
        '    at http://localhost:1420/main.ts:3:1',
    ].join('\n');
    expect(parseStack(stack)).toStrictEqual([
        { function: 'renderTitle', file: 'http://localhost:1420/agents.ts', line: 12, column: 5 },
        { function: '', file: 'http://localhost:1420/main.ts', line: 3, column: 1 },
    ]);
});

test('only real errors are reported, not the messages a failed command already showed', () => {
    expect(windowError('Choose a port of 1024 or higher.')).toBeNull();
    expect(windowError(undefined)).toBeNull();
    const report = windowError(new TypeError('agent is undefined'));
    expect(report?.name).toBe('TypeError');
    expect(report?.message).toBe('agent is undefined');
    expect(report?.frames.length).toBeGreaterThan(0);
});

test('the same error thrown twice from the same place has the same key', () => {
    const at = (line: number) => ({ name: 'TypeError', message: 'x is undefined', frames: [{ function: 'f', file: 'index.js', line, column: 1 }] });
    expect(errorKey(at(3))).toBe(errorKey(at(3)));
    expect(errorKey(at(3))).not.toBe(errorKey(at(4)));
});
