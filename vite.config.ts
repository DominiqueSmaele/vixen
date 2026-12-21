import { readFileSync } from 'node:fs';
import process from 'node:process';
import { defineConfig } from 'vite-plus';

/** The window's Content-Security-Policy, as tauri.conf.json gives it to the built app. */
const csp: Record<string, string> = JSON.parse(readFileSync(new URL('./src-tauri/tauri.conf.json', import.meta.url), 'utf8')).app.security.csp;

/**
 * The same policy for the dev server, so `cargo tauri dev`, previews and the UI tests run under
 * the rules the built app has, with Vite's socket for reloading added.
 */
function devCsp(): string {
    const directives = { ...csp, 'connect-src': `${csp['connect-src']} ws://localhost:* ws://127.0.0.1:*` };
    return Object.entries(directives)
        .map(([name, sources]) => `${name} ${sources}`)
        .join('; ');
}

// One config for the whole UI toolchain: the dev server and build Tauri loads, Vitest,
// Oxlint and Oxfmt. The Rust side has its own tools (rustfmt, clippy, nextest).
export default defineConfig({
    root: 'ui',
    plugins: [
        {
            // Vixen's window gets its backend from Tauri. In a plain browser, such as an agent's
            // preview of its worktree, the dev server gives the UI the tests' sample backend instead,
            // so the page shows something rather than staying blank. Builds never include it.
            name: 'vixen-preview-backend',
            apply: 'serve',
            // Before Vite's own changes to the page, which add a version to main.ts once a file changed.
            transformIndexHtml: {
                order: 'pre',
                handler: (html) =>
                    html.includes('./e2e/fake-backend.ts')
                        ? html
                        : html.replace(/<script type="module" src="\.\/main\.ts[^"]*"><\/script>/, '<script type="module" src="./e2e/fake-backend.ts"></script>$&'),
            },
        },
    ],
    // Tauri shows Rust's errors; Vite shouldn't clear them away.
    clearScreen: false,
    server: {
        // Tauri's devUrl points here, so the port can't move.
        port: 1420,
        strictPort: true,
        headers: { 'Content-Security-Policy': devCsp() },
    },
    build: {
        outDir: '../dist',
        emptyOutDir: true,
        // The macOS web view is WebKit; this is the target Tauri recommends for it.
        target: 'safari13',
        // Error reports from the window name the functions they were thrown in. A desktop
        // app loads from disk, so the smaller files minifying would give don't matter.
        minify: false,
    },
    test: {
        root: '.',
        // `npm run test:ui` runs the UI in a real browser instead: slower, so apart.
        include: process.env.VIXEN_UI_TESTS ? ['ui/e2e/**/*.e2e.ts'] : ['ui/tests/**/*.test.ts'],
        testTimeout: process.env.VIXEN_UI_TESTS ? 30_000 : 5_000,
    },
    fmt: {
        ignorePatterns: ['dist/**', 'src-tauri/**', 'package-lock.json', '**/*.md', 'ui/rust/**'],
        tabWidth: 4,
        printWidth: 180,
        singleQuote: true,
    },
    lint: {
        ignorePatterns: ['dist/**', 'src-tauri/**', 'ui/rust/**'],
        env: { browser: true },
        rules: {
            // Modules share nothing by accident: a name has to be imported.
            'no-undef': 'error',
        },
        options: {
            typeAware: true,
            typeCheck: true,
        },
    },
});
