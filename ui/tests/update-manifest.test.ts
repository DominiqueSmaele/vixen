import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, test } from 'vitest';
import { downloadUrl, releaseNotes, updateManifest } from '../../scripts/update-manifest.ts';

const signature = 'dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZQ==\n';

test('the update list points Vixen on Apple Silicon at the signed app archive of the release', () => {
    const manifest = updateManifest({ version: '0.0.3', notes: '  Faster agents.\n', signature, date: new Date('2026-12-17T12:34:56.789Z') });
    expect(manifest).toEqual({
        version: '0.0.3',
        notes: 'Faster agents.',
        pub_date: '2026-12-17T12:34:56Z',
        platforms: {
            'darwin-aarch64': {
                signature: 'dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZQ==',
                url: 'https://github.com/DominiqueSmaele/vixen/releases/download/v0.0.3/Vixen.app.tar.gz',
            },
        },
    });
});

test('the update list downloads from the release tagged with the version', () => {
    expect(downloadUrl('0.1.0-beta.1')).toBe('https://github.com/DominiqueSmaele/vixen/releases/download/v0.1.0-beta.1/Vixen.app.tar.gz');
});

test('the update list refuses a version that is not one and an empty signature', () => {
    expect(() => updateManifest({ version: 'v0.0.3', notes: '', signature, date: new Date() })).toThrow("isn't a version");
    expect(() => updateManifest({ version: '0.0.3', notes: '', signature: '\n', date: new Date() })).toThrow('The signature file is empty or damaged.');
});

test('the update list takes the notes from the environment, as text or from a file, or leaves them empty', () => {
    expect(releaseNotes({ VIXEN_RELEASE_NOTES: 'Fixes.' })).toBe('Fixes.');
    const file = join(mkdtempSync(join(tmpdir(), 'vixen-notes-')), 'notes.md');
    writeFileSync(file, 'From a file.');
    expect(releaseNotes({ VIXEN_RELEASE_NOTES_FILE: file })).toBe('From a file.');
    expect(releaseNotes({})).toBe('');
});
