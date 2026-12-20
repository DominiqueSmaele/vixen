---
name: vixen-tauri-command
description: Add or change a Tauri command in Vixen (Rust in src-tauri/src/main.rs, called from the UI with call()). Use when the UI needs a new action or data from Rust, or when a command's arguments or result change.
---

# Adding or changing a Tauri command in Vixen

A command touches Rust, the generated types, the UI and two kinds of tests. When any of them is missing, `npm run check` fails, or the UI-in-a-browser tests break later. Do every step.

## 1. The logic goes in its module, not in `main.rs`

Write the behaviour as a method on the manager that owns it (`AgentManager` in `agents/`, `Config` in `config.rs`, and so on), returning `Result<T, String>`. Error messages are full sentences for the user, saying what to do next: they show up in a toast as they are.

Test it there, in the module's `#[cfg(test)] mod tests`, or in `agents/tests.rs` when it goes through `AgentManager`. Use the existing fakes (`TestRepo`, fake `claude`, fake `gh`, `MockApi`). Name the test as a behaviour sentence.

## 2. The command in `main.rs` is thin

Read the arguments, call the manager, return. Put a `///` line above it saying what the user gets. For example (`main.rs`):

```rust
/// A project's code as a graph: its files, their definitions, and which import which.
#[tauri::command]
async fn code_graph(manager: State<'_, Arc<AgentManager>>, project_id: String) -> Result<code_map::graph::CodeGraph, String> {
    manager.code_graph(&project_id).await
}
```

- Arguments are owned (`String`, not `&str`). `needless_pass_by_value` is allowed for that reason.
- An `async` command that takes `State` writes it as `State<'_, …>`.
- Don't hold a `std::sync::Mutex` guard across `.await`. Copy out what you need in a block, as `test_phone` does, then await.
- **Register it** in `tauri::generate_handler![…]` near the bottom of `main.rs`. A command that isn't registered fails only when it's called.

## 3. What it returns has a generated type

A struct or enum the command returns, or an event sends, derives `Serialize` and `ts_rs::TS` and gets `#[ts(export)]`. Enums use `#[serde(rename_all = "snake_case")]`. Then:

```sh
npm run types     # regenerates ui/rust/; never edit those files by hand
```

Commit `ui/rust/` with the change. `npm run check` fails while it's out of date.

## 4. The UI calls it through `call()`

```ts
import type { CodeGraph } from './rust/CodeGraph';
const graph = await call<CodeGraph>('code_graph', { projectId });
```

- **Argument names are camelCase in TypeScript** (`projectId` for Rust's `project_id`). Tauri converts them. `ui/tests/commands.test.ts` checks that every command the UI calls exists in `main.rs`, is registered, and gets exactly the arguments it takes.
- `call()` already shows an error toast and still rejects. Don't show another one. A call you don't wait for is written `void call(…)`.
- Logic you can test without a DOM (turning the result into rows, sorting, labels) goes in a `*-logic.ts` file with a Vitest test in `ui/tests/`. Every value put into HTML goes through `escapeHtml()`.

## 5. The browser tests' fake backend answers it

`ui/e2e/fake-backend.ts` stands in for Rust in `npm run test:ui`, and throws `The test backend has no answer for …` for a command it doesn't know.

- A command that returns data: add a `case` in `invoke()` that returns a realistic value.
- A command that changes something and returns nothing: add its name to the `quiet` set.
- When a type in `ui/rust/` gains a field, fill it in wherever the fake backend and `ui/tests/fixtures.ts` build that type. The type checker points to them.

When the command drives a UI flow that might not work on the first try (several steps, layout, focus), add a test to `ui/e2e/app.e2e.ts`.

## 6. Before you commit

```sh
npm run fmt
npm run check
```

Both must pass without silencing a lint. Commit the Rust, `ui/rust/`, the UI and the tests together, as one feature.

## Checklist

- [ ] Logic and its test in the module; the command in `main.rs` only delegates
- [ ] Registered in `generate_handler!`
- [ ] Return types derive `ts_rs::TS` with `#[ts(export)]`; `npm run types` run and `ui/rust/` committed
- [ ] UI calls it with `call()` and camelCase arguments
- [ ] `fake-backend.ts` answers it (a `case` or `quiet`); fixtures updated for new fields
- [ ] Error messages are sentences for the user
- [ ] `npm run check` passes
