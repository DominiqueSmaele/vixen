const { test } = require('node:test');
const assert = require('node:assert/strict');
const env = require('../env-logic.js');

const value = (lines, key) => lines.find(([k]) => k === key)?.[1];

test('mail lines point every stack at the catcher', () => {
    assert.equal(value(env.mailLines('laravel', 2626), 'MAIL_PORT'), '2626');
    assert.equal(value(env.mailLines('symfony', 2525), 'MAILER_DSN'), 'smtp://127.0.0.1:2525');
    assert.equal(value(env.mailLines('django', 2525), 'EMAIL_PORT'), '2525');
    assert.equal(value(env.mailLines('node', 2525), 'SMTP_HOST'), '127.0.0.1');
    assert.equal(value(env.mailLines('spring', 2525), 'SPRING_MAIL_PORT'), '2525');
    assert.equal(value(env.mailLines('generic', 2525), 'SMTP_URL'), 'smtp://127.0.0.1:2525');
    assert.deepEqual(env.mailLines('cobol', 2525), env.mailLines('laravel', 2525), 'an unknown stack falls back to the first');
});

test('database lines use each stack\'s own format', () => {
    assert.equal(value(env.serviceLines('laravel', 'postgres', 5432), 'DB_CONNECTION'), 'pgsql');
    assert.equal(value(env.serviceLines('rails', 'mysql', 3306), 'DATABASE_URL'), 'mysql2://root@127.0.0.1:3306/app_development');
    assert.equal(value(env.serviceLines('django', 'postgres', 5433), 'DB_ENGINE'), 'django.db.backends.postgresql');
    assert.equal(value(env.serviceLines('spring', 'mysql@8.4', 3307), 'SPRING_DATASOURCE_URL'), 'jdbc:mysql://127.0.0.1:3307/app');
    assert.equal(value(env.serviceLines('node', 'postgres', 5432), 'DATABASE_URL'), 'postgresql://root@127.0.0.1:5432/app');
});

test('every service has lines for every stack', () => {
    for (const service of ['mysql', 'postgres', 'redis', 'meilisearch', 'memcached', 'mongodb', 'typesense', 'soketi']) {
        for (const stack of env.STACKS) {
            assert.ok(env.serviceLines(stack.id, service, 1234).length > 0, `${service} in ${stack.id}`);
        }
    }
    assert.equal(value(env.serviceLines('node', 'redis', 6380), 'REDIS_URL'), 'redis://127.0.0.1:6380');
});
