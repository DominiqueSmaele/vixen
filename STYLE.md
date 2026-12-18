# Vixen style guide

The rules every change to Vixen follows. Most are checked by tools; the rest are checked in review.
When code here disagrees with this guide, the guide wins and the code gets fixed.

Each rule says how it's checked:

- **[tool]**: `npm run check` fails when the rule is broken.
- **[review]**: a person (or agent) checks it.

---

## 1. Principles

1. **Plain over clever.** Write code a newcomer can follow on the first read. A longer, obvious version beats a shorter, surprising one.
2. **Small, whole changes.** One feature per commit, with its tests, passing `npm run check`.
3. **The user's words.** Names, messages and comments talk about what the user sees: agents, tasks, worktrees, mail, services. Don't use internal jargon.
4. **Nothing breaks on upgrade.** Saved files, settings and agents from older versions keep loading.
5. **No dependency without a reason.** Use std, tokio, serde or something already in `Cargo.toml` first. A new crate has to earn its place and pass `cargo deny`.
6. **Leave it cleaner.** If you touch code that breaks a rule here, fix it in the same change.

---

## 2. Before you commit

```sh
npm run fmt     # Oxfmt (UI) and rustfmt (Rust) format everything
npm run check   # lint, then every test
```

`npm run check` runs these, and all must pass:

| Step | Tool | Checks |
|---|---|---|
| Spelling | `typos` | Spelling mistakes in code, comments and file names. Real words it gets wrong go in `_typos.toml`. |
| UI | `vp check --deny-warnings` | Oxfmt formatting of `ui/` (JS, CSS, HTML) and JSON, Oxlint with type-aware rules, and type checks (`vite.config.ts`) |
| Rust format | `cargo fmt --check` | `src-tauri/rustfmt.toml`: 180 columns |
| Rust lint | `cargo clippy --all-targets -D warnings` | Clippy's default and **pedantic** groups (`[lints.clippy]` in `Cargo.toml`) |
| Dependencies | `cargo deny check` | Advisories, licences and sources (`src-tauri/deny.toml`) |
| Tests | `vp test` (Vitest), `cargo nextest run` | UI logic and Rust. A FLAKY result is a bug to fix, not a pass. |

The Rust version is pinned in `rust-toolchain.toml`. Upgrade it in its own commit, and fix whatever the new rustfmt and Clippy report in that same commit.

One-time setup on a new machine: `brew install cargo-deny typos-cli cargo-nextest`, then `npm install`.

---

## 3. Writing: comments, messages and commits

This applies to code comments, UI copy, error messages and commit messages alike.

### Comments [review]

- Every module starts with a `//!` paragraph saying what the module is for and how it fits in.
  ```rust
  //! Vixen's hub: a small HTTP server on 127.0.0.1 that gives agents Vixen's own tools. Claude
  //! Code reaches them as an MCP server; agents in Vixen's engine call the same tools directly.
  ```
- Public items, struct fields that aren't self-explanatory, and every constant get a `///` line. Say **what it is for**, not what its type already says.
  ```rust
  /// How long a preview waits for the app to start listening.
  const DEV_START_TIMEOUT: Duration = Duration::from_secs(60);
  ```
- Inside functions, comment only the **why**: a constraint, a pitfall, a decision. Never narrate the code.
  ```rust
  // Read-only, without taking git's index lock: this runs in the background while a merge may be running.
  ```
- Write full sentences in plain English, and use the same spelling throughout.
- Wrap names in backticks in doc comments, unless they're listed in `clippy.toml` **[tool]**.
- Don't commit `TODO` without a plan. Fix it now, or describe the limitation as a fact ("Only the first 4,000 characters are quoted.").

### Messages the user reads [review]

- **Errors say what happened and what to do**, in one or two sentences that end with a full stop:
  `"Choose a port of 1024 or higher."`, `"“Fix login” is still open. Merge or discard its workers first."`
- Name things the way the screen does. Put user-given names in curly quotes: `“{name}”`.
- Leave out "Error:", stack traces, Rust type names and exclamation marks.
- Buttons and menu items use Title Case verbs: `Copy Code`, `Start Now`, `Add project` follows the existing screen.
- Notices that come from Vixen itself, inside an agent's conversation, start with `[Vixen]`.

### Help text: short but clear [review]

Help lines under settings and fields, hints, empty states, tooltips and dialog text are read at a glance.

- **One short sentence, about ten words at most.** Two only when the second is a limit the user must know: `"While a task works. A closed lid on battery still sleeps."`
- **Say only what the label and the control don't already say.** Under "Keep the Mac awake", don't repeat "keep the Mac awake".
- **Leave out how it works inside** (APFS, process names, which provider reports what), the reasons behind a design, and anything the user can't act on.
- **Leave out the obvious next step.** "Images over 5 MB were left out." needs no "Attach smaller ones."
- **One example is enough**: `such as <code>.env</code>`, not a list.
- **Tooltips name the action and its shortcut**: `"Hide the terminal (⌘J)"`.

Too long: `"As each provider reports it. On a Claude plan, Claude Code’s part is what the API would charge; Codex and Gemini report nothing."`
Short but clear: `"Claude plans show API prices. Codex and Gemini don’t report spending."`

### Commits [review]

- **Subject:** imperative, at most about 60 characters, no full stop. Say what the user gets, not which file changed. Write "Queue tasks: start one after another merges", not "Update queue.rs".
- **Body:** say why, and anything a reviewer wouldn't see in the diff. Wrap at 72 columns.
- One feature or fix per commit, with its tests. Commit pure formatting or tooling changes separately from behaviour changes.

---

## 4. Rust

### Structure [review]

- Split one area by concern into files of `impl` blocks on the same type. For example, `agents/team.rs`, `sync.rs` and `queue.rs` each extend `AgentManager`. A file covers one subject and its `//!` says which.
- Keep **Tauri commands in `main.rs` thin**: read the arguments, call a manager, return. The logic lives in the module, where it can be tested without Tauri.
- Draw **seams as traits** (`Host`, `AgentTools`, `Extras`), so tests can plug in a recorder or a fake instead of the app.
- Give magic numbers a named `const` with a `///` comment, at the top of the module.
- Keep visibility as narrow as works: private, then `pub(super)` or `pub(crate)`, then `pub`.

### Naming [review]

- Use full words: `worktree`, `agent`, `request`, not `wt`, `ag`, `req`. Short names are fine only in closures of a line or two (`|e| e.to_string()`).
- Name functions after what they return (`changed_files`, `standing`, `free_branch`) or what they do (`merge_into_parent`, `refresh_project`). Booleans read as questions: `has_room`, `is_risky`, `alive`.
- Name types after things in the user's world: `Agent`, `Project`, `Transcript`, `Stamp`.

### Errors [tool + review]

- Fallible functions return `Result<T, String>`. **The message is written for the user** (see §3), because it ends up in a toast or in an agent's conversation.
- Add context where the error happens: `format!("Couldn't read {url}: {e}")`. Don't pass a bare `e.to_string()` up when the caller can't add more.
- **No `unwrap()` outside tests**, with one exception: `Mutex::lock().unwrap()`, since a poisoned lock means a thread already panicked. Use `?`, a fallback, or `expect("why this can't fail")` for a true invariant.
- Never `panic!` on input from the user, a file, the network, a model or a child process.
- **Numeric casts use `try_from`** with a sensible fallback, not `as` **[tool: pedantic]**. Where `as` really is fine, use `#[expect(clippy::…, reason = "…")]`.

### Concurrency [review]

- **Never hold a `std::sync::Mutex` guard across `.await`.** Copy out what you need, drop the guard, then await.
- **Lock order:** the manager's `dev` lock is never held while `agents` is taken. If you add a lock, write its rule on the field's doc comment the same way:
  ```rust
  /// Agents' apps running for a preview. Never locked while `agents` is wanted.
  ```
- Keep critical sections short: lock, read or change, unlock. Do no I/O, git or process work while holding a lock.
- Spawn background work with `tauri::async_runtime::spawn`. Work that outlives a borrow holds an `Arc`, or a `Weak` it upgrades, never a reference.
- Background refreshes must never change shared state on disk that a user action may be using. Git commands that only read use `--no-optional-locks`.

### Processes and the system [review]

- Start child processes in **their own process group** (`.process_group(0)`) and stop them through it. A dev server's children go away with it.
- All signals go through `crate::process`. Don't call `libc::kill` or `killpg` anywhere else.
- **Keep `unsafe` in one small module** with a safe API around it (see `process.rs`). Every `unsafe` block must be obviously correct from the few lines around it.
- Pass command arguments as an array (`.args([...])`). Build a `sh -c` string only when the user typed the command, as Bash and dev-server commands do.
- Secrets, such as API keys, live in the Keychain (`secrets.rs`). Pass them over stdin, never as arguments. Never log or emit them, or put them in an error.
- Network servers bind to `127.0.0.1` only. The hub needs a per-agent bearer token.

### Data that's saved or sent to the screen [review]

- Serialize structs as `snake_case` (`#[serde(rename_all = "snake_case")]` on enums).
- **New fields on saved structs get `#[serde(default)]`**, so files from older versions still load.
- **Never change a saved format without reading the old one.** Add a test that parses a sample written by the previous version, as `clock::tests` does.
- Timestamps are `clock::Stamp`: RFC 3339 with the local offset. The UI compares them as strings.

### Lints [tool]

- Clippy pedantic is on. Fix what it finds.
- To deliberately keep something it flags, use `#[expect(clippy::lint, reason = "…")]` on the smallest item possible. `expect` warns once the reason no longer applies; `allow` stays silent forever. Only rules that are wrong for the whole codebase go in `Cargo.toml`, with a comment saying why.

---

## 5. Tests

- **Every feature and every bug fix comes with a test** that fails without it. [review]
- Test names describe behaviour as a sentence: `refuses_to_merge_a_conflicting_branch_and_leaves_both_sides_intact`, `markdown escapes html before adding any tags`. [review]
- Test the way the user would see it: through `AgentManager`, the hub and the engine, with fakes at the edges.
  - A fake `claude` script.
  - A fake `gh`.
  - `MockApi` for model providers.
  - A temporary git repo per test (`TestRepo`).
  - For the UI, the builders in `ui/tests/fixtures.ts`, which make whole objects of the shapes Rust sends.
  - No network, no real Keychain, no shared folders.
- **Don't wait with fixed sleeps.** Wait for the condition (`wait_until`) with a deadline. A test that can be FLAKY under nextest has to be fixed.
- Tests that need the real Claude CLI or cost money are `#[ignore = "reason"]` and run with `npm run test:claude`. Tests that drive a real browser are ignored the same way, named `real_browser_…`, and run with `npm run test:browser`.
- Unit tests live in a `#[cfg(test)] mod tests` at the bottom of the file. Tests across modules go in `agents/tests.rs` and `hub/tests.rs`.

---

## 6. UI (`ui/`)

### Structure [review]

- **No framework, and one npm runtime dependency: xterm.js**, which draws the built-in terminal. Add another only when writing it ourselves would be unreasonable, with the reason in the commit. The files are TypeScript ES modules; `main.ts` imports every view and then starts them, so views may import from each other. Vite+ serves them in development (`vp dev`, which `cargo tauri dev` starts) and builds them into `dist/`. Talk to Tauri through `window.__TAURI__`.
- **Pure logic goes in `*-logic.ts`** (`agents-logic.ts`, `settings-logic.ts`, `env-logic.ts`). These files export typed functions, touch no DOM and no Tauri, and are tested with Vitest in `ui/tests/`. If you can test something without a browser, it belongs there.
- The views (`app.ts`, `agents.ts`, `settings.ts`) render and handle events. Each begins with a comment saying what it draws and which helpers from `app.ts` it uses.
- **The type checker is strict and has the last word** **[tool: `vp check`]**. Type what crosses a boundary (parameters, state, what `call<T>()` and `listen<T>()` return), and let the rest be inferred. Narrow with a check instead of a cast: an `as` needs a reason the checker can't see.
- Find an element that is always in `index.html` with `need('#id')`, which throws if it's gone, and one that may not be drawn yet with `$<T>('#id')`, which can be null. In event handlers find the element with `closest(event, selector)`. It also works for the mail preview, which is another frame: its elements aren't this window's `HTMLElement`, so an `instanceof` check fails on them.
- Each view keeps its state in one plain object (`settingsState`, `agentState`). Render from state, and don't read state back out of the DOM.

### Safety [review]

- **Every value interpolated into HTML goes through `escapeHtml()`**, including ids, file names, model output and mail. The one exception is HTML that a tested function in a `*-logic.ts` file built and already escaped (`renderMarkdown`).
- Links from content open through `data-href` and the system browser, never by navigating the web view.

### Talking to Rust [review]

- **What Rust sends the UI has a generated type in `ui/rust/`.** A struct the UI receives, as a command's result or an event's payload, derives `ts_rs::TS`, and the ones commands and events return directly also get `#[ts(export)]`. After changing one, run `npm run types` and commit `ui/rust/`; `npm run check` fails while it's out of date **[tool]**. Never edit those files by hand.
- Call Rust through `call(command, args)`. It shows an error toast, so don't show one again yourself.
- Updates the backend pushes arrive as Tauri events. Re-render the affected part only, so typing and focus aren't lost.

### Style [tool + review]

- Oxfmt formats the code: 4 spaces, single quotes, 180 columns **[tool]**.
- Mark a promise you don't wait for with `void`, as in `void call('open_url', …)`: `call()` already shows its error **[tool]**.
- Use `const`, and `let` only when the value is reassigned. Prefer arrow functions, template strings, `?.` and `??`.
- Give buttons `type="button"`, unless they really submit a form.
- Take colours, fonts and radii from the CSS variables in `:root`. Don't hard-code a colour a theme might change.
- Every action you can click has a keyboard path and a context-menu entry where that would feel natural on macOS.
- An `oxlint-disable-next-line` comment always states its reason after `--`.

---

## 7. Dependencies

- Add a crate only when std or the current dependencies can't do the job reasonably. The commit body says why.
- Pin the major version (`"1.1"`, not `"*"`) **[tool: cargo-deny bans wildcards]**.
- Licences must be on the allowlist in `deny.toml` **[tool]**.
- An advisory against a dependency is fixed by upgrading or replacing it, as was done with chrono → jiff. Ignore it in `deny.toml` only with a reason and a date.
- UI tooling (`vite-plus`, which brings Vite, Vitest, Oxlint and Oxfmt) is an exact-pinned `devDependency`. The UI ships only xterm.js (`@xterm/xterm` and `@xterm/addon-fit`), exact-pinned too.
