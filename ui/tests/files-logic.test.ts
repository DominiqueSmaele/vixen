import { expect, test } from 'vitest';
import { renderMarkdown } from '../agents-logic.ts';
import { fileLines, mention } from '../files-logic.ts';
import { fileDiff } from './fixtures.ts';

test('a file is read from how replies name it, with its line', () => {
    expect(mention('routes/web.php')).toEqual({ name: 'routes/web.php', line: null });
    expect(mention('web.php:12')).toEqual({ name: 'web.php', line: 12 });
    expect(mention('web.php:12:5')).toEqual({ name: 'web.php', line: 12 });
    expect(mention('src/a.ts#L7-L9')).toEqual({ name: 'src/a.ts', line: 7 });
    expect(mention('.env')?.name).toBe('.env');
    expect(mention('app/[id]/(shop)/page.tsx')?.name).toBe('app/[id]/(shop)/page.tsx');
});

test('code, folders and addresses aren’t taken for files', () => {
    for (const text of ['npm run test', 'status: ok', 'confirm', "DB::select('select 1')", 'https://shop.test/a.js', 'src/', '...', '{"a":1.5}', '']) {
        expect(mention(text), text).toBeNull();
    }
});

test('a link to a file is kept for opening, and other links stay as they were', () => {
    expect(renderMarkdown('See [web.php](routes/web.php:3).')).toBe('<p>See <span data-file="routes/web.php:3">web.php</span>.</p>');
    expect(renderMarkdown('[docs](https://shop.test/a.md)')).toContain('data-href="https://shop.test/a.md"');
    expect(renderMarkdown('[x](a.js"onclick=1)')).not.toContain('data-file');
});

test('the file’s lines are numbered, with those the task added marked', () => {
    const diff = fileDiff({
        hunks: [
            {
                header: '',
                lines: [
                    { kind: 'added', old_number: null, new_number: 2, text: 'b' },
                    { kind: 'removed', old_number: 1, new_number: null, text: 'x' },
                ],
            },
        ],
    });
    expect(fileLines('a\r\nb\n', diff)).toEqual([
        { number: 1, text: 'a', added: false },
        { number: 2, text: 'b', added: true },
    ]);
    expect(fileLines('', null)).toEqual([]);
});
