import { defineConfig } from 'vite-plus';

// One config for the whole UI toolchain: the dev server and build Tauri loads, Vitest,
// Oxlint and Oxfmt. The Rust side has its own tools (rustfmt, clippy, nextest).
export default defineConfig({
    root: 'ui',
    // Tauri shows Rust's errors; Vite shouldn't clear them away.
    clearScreen: false,
    server: {
        // Tauri's devUrl points here, so the port can't move.
        port: 1420,
        strictPort: true,
    },
    build: {
        outDir: '../dist',
        emptyOutDir: true,
        // The macOS web view is WebKit; this is the target Tauri recommends for it.
        target: 'safari13',
    },
    test: {
        root: '.',
        include: ['ui/tests/**/*.test.{js,ts}'],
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
