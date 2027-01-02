import { expect, test } from 'vitest';
import type { ServiceView } from '../rust/ServiceView.ts';
import * as logic from '../services-logic.ts';

const service = (id: string, name: string, addable: string[] = []): ServiceView => ({
    id,
    kind: id.split('@')[0],
    name,
    description: '',
    formula: id,
    install: id,
    port: 3306,
    autostart: false,
    installed: true,
    version: null,
    status: { state: 'stopped' },
    data_dir: '',
    url: '',
    key: null,
    can_create_database: true,
    addable,
});

test('older versions are offered from the usual one and can be removed once added', () => {
    const mysql = service('mysql', 'MySQL', ['8.4', '8.0']);
    expect(logic.versionChoices(mysql)).toStrictEqual([
        { id: 'mysql@8.4', label: 'Add MySQL 8.4' },
        { id: 'mysql@8.0', label: 'Add MySQL 8.0' },
    ]);
    expect(logic.isAddedVersion(mysql)).toBe(false);
    expect(logic.isAddedVersion(service('mysql@8.0', 'MySQL 8.0'))).toBe(true);
});

test('a version shows without the Homebrew rebuild number', () => {
    expect(logic.shownVersion('26.10.0.1_1')).toBe('26.10.0.1');
    expect(logic.shownVersion('18.7')).toBe('18.7');
    expect(logic.shownVersion('8.2.2_12')).toBe('8.2.2');
});

test('the page counts how many of the installed services run, and Start all leaves the others alone', () => {
    const running: ServiceView = { ...service('mysql', 'MySQL'), status: { state: 'running' } };
    const failed: ServiceView = { ...service('redis', 'Redis'), status: { state: 'error', message: 'Port in use' } };
    const missing: ServiceView = { ...service('mongodb', 'MongoDB'), installed: false, status: { state: 'not_installed' } };
    expect(logic.servicesSummary([running, failed, missing])).toBe('1 of 2 running');
    expect(logic.servicesSummary([missing])).toBe('Install a service to use it in your apps.');
    expect([running, failed, missing].filter(logic.canStart)).toEqual([failed]);
    expect([running, failed, missing].filter(logic.isOn)).toEqual([running]);
});

test('the arrow keys go round the tabs, and an unknown tab opens the first', () => {
    expect([logic.nextTab('services', 'ArrowRight'), logic.nextTab('services', 'ArrowLeft'), logic.nextTab('languages', 'ArrowRight')]).toEqual([
        'languages',
        'languages',
        'services',
    ]);
    expect(logic.nextTab('services', 'Enter')).toBeNull();
    expect([logic.tabOrDefault('languages'), logic.tabOrDefault('gone'), logic.tabOrDefault(null)]).toEqual(['languages', 'services', 'services']);
});
