const { test } = require('node:test');
const assert = require('node:assert/strict');
const logic = require('../settings-logic.js');

test('badges hide at zero and cap at 99+', () => {
    assert.equal(logic.badgeText(0), '');
    assert.equal(logic.badgeText(undefined), '');
    assert.equal(logic.badgeText(7), '7');
    assert.equal(logic.badgeText(99), '99');
    assert.equal(logic.badgeText(120), '99+');
});

test('smtp status covers running, failed and starting', () => {
    assert.deepEqual(logic.smtpStatus({ running: true, port: 2525 }), { tone: 'ok', label: 'Catching mail on 127.0.0.1:2525', detail: '' });

    const failed = logic.smtpStatus({ running: false, port: 2525, error: 'Port 2525 is already in use.' });
    assert.equal(failed.tone, 'error');
    assert.equal(failed.detail, 'Port 2525 is already in use.');

    assert.equal(logic.smtpStatus(null).tone, 'pending');
});

test('an empty sound reads as None', () => {
    assert.equal(logic.soundLabel(''), 'None');
    assert.equal(logic.soundLabel('Glass'), 'Glass');
});

test('every permission mode explains itself', () => {
    for (const mode of logic.permissionModes) assert.ok(logic.permissionHelp(mode.value).length > 10, mode.value);
    assert.equal(logic.permissionHelp('bypassPermissions'), '');
});

test('changing a preference returns a copy and refuses unknown keys', () => {
    const preferences = { model: '', banners: true };
    const changed = logic.withPreference(preferences, 'model', 'opus');
    assert.deepEqual(changed, { model: 'opus', banners: true });
    assert.equal(preferences.model, '', 'original untouched');
    assert.throws(() => logic.withPreference(preferences, 'nope', 1));
});

test('ports must be whole numbers between 1024 and 65535', () => {
    assert.equal(logic.parsePort('2525'), 2525);
    assert.equal(logic.parsePort(' 65535 '), 65535);
    for (const bad of ['', '25', '1023', '65536', '25.5', 'abc', null]) assert.equal(logic.parsePort(bad), null, String(bad));
});

test('the option lists match what the backend accepts', () => {
    assert.deepEqual(logic.appearances.map((o) => o.value), ['system', 'light', 'dark']);
    assert.deepEqual(logic.models.map((o) => o.value), ['', 'opus', 'sonnet', 'haiku']);
    assert.deepEqual(logic.permissionModes.map((o) => o.value), ['auto', 'acceptEdits', 'default']);
});
