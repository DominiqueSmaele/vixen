// Writes updates/latest.json: the list Vixen reads to learn about a new version. It names the
// version, its notes and the signed app archive on the release's GitHub page. Vixen reads it
// from the main branch (see plugins.updater in src-tauri/tauri.conf.json), so a release is
// only offered once this file is committed and pushed there.
//
// Usage: node --experimental-strip-types scripts/update-manifest.ts <version> <signature file> <output>
// The notes come from VIXEN_RELEASE_NOTES, or the file VIXEN_RELEASE_NOTES_FILE names.

import { readFileSync, writeFileSync } from 'node:fs';
import process from 'node:process';
import { pathToFileURL } from 'node:url';

/** Where the releases are published. */
export const REPOSITORY = 'DominiqueSmaele/vixen';

/** The platform key the updater looks for: Vixen ships for Apple Silicon only. */
export const PLATFORM = 'darwin-aarch64';

/** The app archive `tauri build` makes for the updater, as uploaded to the release. */
export const ARCHIVE = 'Vixen.app.tar.gz';

export type Manifest = {
    version: string;
    notes: string;
    pub_date: string;
    platforms: Record<string, { signature: string; url: string }>;
};

/** Where the release tagged `v<version>` keeps its app archive. */
export function downloadUrl(version: string, repository = REPOSITORY): string {
    return `https://github.com/${repository}/releases/download/v${version}/${ARCHIVE}`;
}

/** The list for one release. Throws a sentence saying what to fix when a part is missing. */
export function updateManifest({ version, notes, signature, date }: { version: string; notes: string; signature: string; date: Date }): Manifest {
    if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version)) throw new Error(`“${version}” isn't a version like 0.0.3. Check "version" in src-tauri/tauri.conf.json.`);
    const trimmed = signature.trim();
    if (!/^[A-Za-z0-9+/=]+$/.test(trimmed)) throw new Error('The signature file is empty or damaged. Build again with the updater key set.');
    return {
        version,
        notes: notes.trim(),
        // RFC 3339 without milliseconds, as the updater expects.
        pub_date: date.toISOString().replace(/\.\d{3}Z$/, 'Z'),
        platforms: { [PLATFORM]: { signature: trimmed, url: downloadUrl(version) } },
    };
}

/** The notes from the environment: the text itself, or a file holding it. */
export function releaseNotes(env: Record<string, string | undefined>): string {
    if (env.VIXEN_RELEASE_NOTES) return env.VIXEN_RELEASE_NOTES;
    if (env.VIXEN_RELEASE_NOTES_FILE) return readFileSync(env.VIXEN_RELEASE_NOTES_FILE, 'utf8');
    return '';
}

function main(args: string[]): void {
    const [version, signatureFile, output] = args;
    if (!version || !signatureFile || !output) throw new Error('Usage: update-manifest.ts <version> <signature file> <output>');
    const manifest = updateManifest({ version, notes: releaseNotes(process.env), signature: readFileSync(signatureFile, 'utf8'), date: new Date() });
    writeFileSync(output, `${JSON.stringify(manifest, null, 4)}\n`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
    try {
        main(process.argv.slice(2));
    } catch (error) {
        console.error(error instanceof Error ? error.message : String(error));
        process.exit(1);
    }
}
