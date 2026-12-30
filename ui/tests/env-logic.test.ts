import { expect, test } from 'vitest';
import type { EnvLine } from '../env-logic.ts';
import * as env from '../env-logic.ts';

const value = (lines: EnvLine[], key: string) => lines.find(([k]) => k === key)?.[1];

test('mail lines point every stack at the catcher', () => {
    expect(value(env.mailLines('laravel', 2626), 'MAIL_PORT')).toBe('2626');
    expect(value(env.mailLines('symfony', 2525), 'MAILER_DSN')).toBe('smtp://127.0.0.1:2525');
    expect(value(env.mailLines('django', 2525), 'EMAIL_PORT')).toBe('2525');
    expect(value(env.mailLines('node', 2525), 'SMTP_HOST')).toBe('127.0.0.1');
    expect(value(env.mailLines('spring', 2525), 'SPRING_MAIL_PORT')).toBe('2525');
    expect(value(env.mailLines('generic', 2525), 'SMTP_URL')).toBe('smtp://127.0.0.1:2525');
    expect(env.mailLines('cobol', 2525), 'an unknown stack falls back to plain URLs, which suit any app').toStrictEqual(env.mailLines('generic', 2525));
    expect(env.STACKS[0].id, 'and they come first').toBe('generic');
});

test("database lines use each stack's own format", () => {
    expect(value(env.serviceLines('laravel', 'postgres', 5432), 'DB_CONNECTION')).toBe('pgsql');
    expect(value(env.serviceLines('rails', 'mysql', 3306), 'DATABASE_URL')).toBe('mysql2://root@127.0.0.1:3306/app_development');
    expect(value(env.serviceLines('django', 'postgres', 5433), 'DB_ENGINE')).toBe('django.db.backends.postgresql');
    expect(value(env.serviceLines('spring', 'mysql@8.4', 3307), 'SPRING_DATASOURCE_URL')).toBe('jdbc:mysql://127.0.0.1:3307/app');
    expect(value(env.serviceLines('node', 'postgres', 5432), 'DATABASE_URL')).toBe('postgresql://root@127.0.0.1:5432/app');
});

test('every service has lines for every stack', () => {
    for (const service of ['mysql', 'postgres', 'redis', 'meilisearch', 'memcached', 'mongodb', 'typesense', 's3']) {
        for (const stack of env.STACKS) {
            expect(env.serviceLines(stack.id, service, 1234).length > 0, `${service} in ${stack.id}`).toBeTruthy();
        }
    }
    expect(value(env.serviceLines('node', 'redis', 6380), 'REDIS_URL')).toBe('redis://127.0.0.1:6380');
});

test('the lines of a search service hold its own key in every stack', () => {
    for (const service of ['meilisearch', 'typesense', 'typesense@29.0']) {
        for (const stack of env.STACKS) {
            const keys = env.serviceLines(stack.id, service, 1234, 'abc123').filter(([name]) => name.endsWith('_KEY'));
            expect(
                keys.map(([, key]) => key),
                `${service} in ${stack.id}`,
            ).toEqual(['abc123']);
        }
    }
});

test('the lines of S3 storage hold its address and keys in every stack, under names the stack reads', () => {
    for (const stack of env.STACKS) {
        const values = env.serviceLines(stack.id, 's3', 7071, 's3cret').map(([, held]) => held);
        expect(values, stack.id).toEqual(expect.arrayContaining(['http://127.0.0.1:7071', 'vixen', 's3cret']));
    }
    expect(value(env.serviceLines('laravel', 's3', 7070, 'k'), 'AWS_USE_PATH_STYLE_ENDPOINT')).toBe('true');
    expect(value(env.serviceLines('django', 's3', 7070, 'k'), 'AWS_STORAGE_BUCKET_NAME')).toBe('app');
    expect(value(env.serviceLines('node', 's3', 7070, 'k'), 'AWS_ENDPOINT_URL_S3')).toBe('http://127.0.0.1:7070');
});

test('the .env editor warns before saving over a change made while editing, and says when it creates the file', () => {
    expect(env.envEditorNote('A=1\n', false), 'an ordinary edit needs no note').toBeNull();
    expect(env.envEditorNote(null, false)).toStrictEqual({ text: 'There’s no .env yet. Saving creates one.', warning: false });
    expect(env.envEditorNote('A=1\n', true)?.warning).toBe(true);
    expect(env.envEditorNote(null, true)?.text, 'removed while editing is a change too').toContain('changed while you edited it');
});

test('a .env is coloured by names, values and comments, without changing a character', () => {
    const text = '# Mail\nMAIL_HOST=127.0.0.1 # local\nexport A="b=c"\n\nnot a line\n';
    const pieces = env.envPieces(text);
    expect(pieces.map((piece) => piece.text).join('')).toBe(text);
    expect(pieces.filter((piece) => piece.kind === 'key').map((piece) => piece.text)).toEqual(['MAIL_HOST', 'export A']);
    expect(pieces.filter((piece) => piece.kind === 'comment').map((piece) => piece.text)).toEqual(['# Mail\n']);
    expect(env.envPieces('')).toEqual([]);
});
