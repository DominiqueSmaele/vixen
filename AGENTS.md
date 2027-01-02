# Vixen: instructions for coding agents

Vixen is a macOS developer toolkit built with Tauri 2. It runs coding agents in git worktrees, catches mail over SMTP, and runs local services (MySQL, Postgres, Redis and more) through Homebrew.

- **Backend:** Rust in `src-tauri/src`.
- **UI:** TypeScript modules in `ui/`, with no framework, built by Vite+ (`vp`).

**Read [STYLE.md](STYLE.md) before changing code.** It holds the project's coding rules. Below are the ones broken most often.

Step-by-step recipes for changes that touch several files live in `.claude/skills/`. Claude Code loads them by itself, and agents with Vixen's skills_search and skills_read find them there; other agents should read the one that fits before starting:

- [Adding or changing a Tauri command](.claude/skills/vixen-tauri-command/SKILL.md)
- [Changing data Vixen saves](.claude/skills/vixen-saved-data/SKILL.md)

## Commands

```sh
npm run fmt          # format everything (Oxfmt for ui/, rustfmt for Rust)
npm run check        # lint + all tests: must pass before every commit
npm test             # UI tests (Vitest) and Rust tests (cargo nextest)
npm run types        # regenerate ui/rust/, the UI's types for what Rust sends it
npm run test:claude  # tests against the real Claude CLI; costs money, ask first
npm run test:api     # the same tests in Vixen's engine, over an API provider set up in Vixen; costs money, ask first
npm run test:codex   # tests against the real Codex CLI, signed in; uses your plan, ask first
npm run test:gemini  # tests against the real Gemini CLI, signed in; uses your quota, ask first
npm run test:browser # tests in a real headless Chrome (downloads it once, about 100 MB)
npm run test:services # MySQL (two versions), PostgreSQL, Redis, Memcached, Meilisearch, Typesense, MongoDB and S3 storage run for real (installs them with Homebrew)
npm run test:languages # installs, runs and removes a Go through Homebrew for real, and builds extensions for a Homebrew PHP
npm run test:ui      # the real UI in headless Chrome with a scripted backend (needs test:browser's Chrome)
npm run test:runtimes # runtime context's reporters in real PHP, Node, Python and Ruby, whichever this Mac has
npm run test:terminal # the built-in terminal with your own login shell
npm run test:sentry  # sends one test report to Vixen's Sentry project
npm run test:app     # builds Vixen.app and opens it as Finder would, empty and on a copy of your data
npm run watch:claude # runs test:claude once per new Claude Code version; `-- install` checks hourly
cargo tauri dev      # run the app (starts the Vite dev server too)
npm run dmg          # build the installer: src-tauri/target/release/bundle/dmg/, signed with the "Vixen Self-Signed" certificate when this Mac has it (ad hoc otherwise), not notarized
npm run release      # the DMG people download and the signed update (needs ~/.tauri/vixen-updater.key, and the certificate scripts/signing-certificate.sh makes), checked to send error reports; writes updates/latest.json; uploads vixen.dSYM to Sentry when it can
```

Run commands from the repo root. Cargo commands run in `src-tauri/`.

Debug builds (`cargo tauri dev`, `npm run test:app`) keep their data in `~/Library/Application Support/be.vulpo.vixen.dev`, apart from the installed Vixen's `be.vulpo.vixen`.

**Don't run `target/debug/vixen` after a plain `cargo build`**: it has no UI inside and opens a window without its page on the user's screen. To try the real app next to the Vixen in use, build it with its UI and give it its own data folder and port:

```sh
cd src-tauri && cargo tauri build --debug --no-bundle
VIXEN_DATA_DIR=$(mktemp -d) VIXEN_HUB_PORT=26999 ./target/debug/vixen
```

## Layout

| Path | What's there |
|---|---|
| `src-tauri/src/main.rs` | Tauri setup and thin `#[tauri::command]` functions |
| `src-tauri/src/agents/` | `AgentManager`: worktrees, the Claude Code runtime, teams (`team.rs`), the built-in terminal (`terminal.rs`), queue, sync |
| `src-tauri/src/pty.rs` | Pseudo-terminals for the built-in terminal |
| `src-tauri/src/engine/` | Vixen's own agent engine: provider wire formats, streaming, tools |
| `src-tauri/src/browser/` | The headless Chrome agents try their app in: download, the pipe to it, tabs, page outlines, the accessibility check (`audit.rs`); `pane.rs` shows one to the user beside the chat |
| `src-tauri/src/hub/` | MCP/HTTP server on 127.0.0.1 that gives agents Vixen's tools |
| `src-tauri/src/local_https/` | HTTPS addresses for the apps of tasks and projects: the certificate authority, the proxy on this Mac, and switching them; `agents/app_address.rs` gives each task its name and keeps its `.env` in line, and `agents/project_app.rs` runs projects' own apps and keeps them on. `names.rs` is the choice of `.test` names, the only part that uses `/etc/resolver/test` and port 443, and never while Herd or Valet is installed |
| `src-tauri/src/agents/github.rs` | What agents read on GitHub with the user's `gh` (`github_*` tools in `hub/github.rs`): only reading, and only the project's own repository and the one it's a fork of |
| `src-tauri/src/code_map/` | The code map agents look things up in (`code_*` tools in `hub/code.rs`): tree-sitter grammars and queries per language, saved per project; `lookup.rs` answers by name, `links.rs` finds uses, tests and calls, `search.rs` answers questions (measure a change to it with `cargo test search_quality -- --ignored --nocapture`), `printed.rs` tells which lines a shell command prints |
| `src-tauri/src/agents/skills.rs` | The skills agents on Vixen's tools and in Vixen's engine find and read themselves (`hub/skills.rs`), from the same folders as the ones the user runs by name (`agents/commands.rs`) |
| `src-tauri/src/dictation.rs` | Dictating in the message box: when the microphone is on; `dictation/apple.rs` is macOS's speech recognition |
| `src-tauri/src/schedules.rs`, `triggers.rs` | Tasks that start on their own: at a time, or when something happens (`agents/events.rs` looks on GitHub, Linear and Sentry, `agents/failed_webhooks.rs` at caught webhooks) |
| `src-tauri/src/mail.rs`, `smtp.rs` | Mail catcher |
| `src-tauri/src/services.rs` | Homebrew services |
| `src-tauri/src/languages/` | Languages: the versions on this Mac (`found.rs`), what a project asks for (`asked.rs`), Homebrew (`homebrew.rs`), PHP's settings and extensions (`php.rs`), and staying first in shells (`shell.rs`). Everything that runs for a project gets its environment from `AgentManager::language_env` |
| `src-tauri/src/updates.rs` | Vixen updating itself from `updates/latest.json`, which `scripts/release.sh` writes |
| `ui/*-logic.ts` | Pure, DOM-free logic, tested in `ui/tests/` |
| `ui/app.ts`, `agents.ts`, `settings.ts` | Views; `main.ts` starts them |

## Rules you must not break

- **`npm run check` passes before every commit.** Don't silence a lint to get there. If a finding is deliberate, use `#[expect(clippy::…, reason = "…")]` or an `oxlint-disable-next-line rule -- reason` comment.
- **Every change comes with tests.** A change that might not work on the first try (processes, Claude Code's protocol, git, UI flows and layout) also gets an end-to-end test in one of the suites above. Name tests as behaviour sentences. Use the existing fakes (fake `claude`, fake `gh`, `MockApi`, `TestRepo`) and no network. Wait for a condition rather than sleeping.
- **Rust:**
  - No `unwrap()` outside tests, except `Mutex::lock()`.
  - Errors are `Result<T, String>` with messages written for the user.
  - Use `try_from`, not `as` casts.
  - Never hold a `std` mutex across `.await`, and never take `agents` while holding `dev`.
  - Signals go through `crate::process`, and child processes get their own process group.
- **Saved data keeps loading.** New fields get `#[serde(default)]`. Never change a saved format without a test that reads the old one.
- **UI:**
  - Every value put into HTML goes through `escapeHtml()`.
  - Call Rust through `call()`.
  - Logic you can test without a browser belongs in a `*-logic.ts` file, with a test.
- **Text the user reads** (errors, buttons, notices): plain full sentences that say what to do next.
- **Help text is short but clear**: one sentence of about ten words, saying only what the label doesn't. No internals, no obvious next steps. See STYLE.md, "Help text".
- **Commits:** one feature per commit. The subject is imperative and says what the user gets; the body says why.
- **Don't push, open pull requests, or run `npm run test:claude`, `npm run test:api`, `npm run test:codex` or `npm run test:gemini` unless the user asks.**
- **New dependencies need a reason** in the commit body, and must pass `cargo deny check`.
