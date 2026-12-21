---
name: vixen-saved-data
description: Change anything Vixen saves to disk (config.json and Preferences, projects.json, agents/*.json, spending, histories, the code map) so files from older versions keep loading. Use when adding, renaming, removing or retyping a field or enum variant on a struct that derives Deserialize and is written to disk.
---

# Changing data Vixen saves

People upgrade Vixen and keep their files. A file the new version can't read is not an error the user sees: depending on the file, it is **silently lost**:

| File | Read by | When it doesn't parse |
|---|---|---|
| `config.json` (`Config`, `Preferences`) | `Config::load` via `config::read_or_set_aside` | Moved aside as `config.json.unreadable-<time>`; **every setting goes back to default** |
| `agents/<id>.json` (`Saved` in `agents/mod.rs`) | `AgentManager::new` | Logged and left as it is; **the task disappears** from the list, and leftover folders stop being cleared by themselves |
| `projects.json` | `AgentManager::new` via `config::read_or_set_aside` | Set aside; **every project disappears** from the list |
| Spending ledger | `config::read_or_set_aside` | Set aside; spending starts from zero |

So the rule is: **every change to a saved type comes with a test that parses what the previous version wrote.**

## Adding a field

Give it a default, so a file without it still loads:

- A struct with `#[serde(default)]` on the struct (like `Preferences`) takes the value from its `impl Default`. Set a sensible one there.
- Otherwise put `#[serde(default)]` on the field, or `#[serde(default = "fn_name")]` when the default isn't the type's `Default`.
- Write a `///` comment on the field saying what it's for and what older files get.

Then test an old file. From `config.rs`, when `needs_you_sound` was added:

```rust
#[test]
fn settings_from_before_there_were_two_sounds_keep_theirs_for_finishing() {
    let saved: Preferences = serde_json::from_str(r#"{"sound": "Hero"}"#).unwrap();
    assert_eq!((saved.sound.as_str(), saved.needs_you_sound.as_str()), ("Hero", "ding-ding"));
}
```

Write the JSON by hand as the old version wrote it. Don't build it from the current struct, because then the test can't fail.

## Renaming a field

Keep reading the old name with `#[serde(alias = "old_name")]`, and test a file that uses it.

## Removing a field

Serde ignores unknown fields unless the struct has `#[serde(deny_unknown_fields)]`, so old files keep loading. Check that the struct doesn't deny them.

## Changing a field's type, or what its values mean

Old files still hold the old shape. Either:

- read both shapes with a `deserialize_with` function (`untagged` enum of old and new) and test both, or
- keep the type and fix stale values after loading. `Preferences::repair` does this: a sound Vixen no longer ships goes back to the default instead of failing validation. It returns whether anything changed, so the caller saves.

## Enums

- An enum that is saved uses `#[serde(rename_all = "snake_case")]`. Its variant names are now a file format: don't rename them without an `alias`.
- **Removing a variant breaks every file that holds it.** Keep it and map it to a new one after loading, or read it with `#[serde(other)]` on a fallback variant.
- In a list where one bad entry shouldn't lose the rest, read entries one by one and drop the unreadable ones, as `schedules::readable` does for `Config::schedules`.

## Validation of loaded data

What comes off disk is input like any other: never `unwrap()` or `panic!` on it, and check values that become paths, commands or arguments (`Preferences::validate` rejects a sound named `../../etc/passwd`).

## Writing

Save with `crate::agents::write_atomically(path, &json)`, never `std::fs::write` directly on the real file. It returns why a save failed: pass that on to the user where a command saves (`Config::try_save`), or use `write_atomically_or_log` for saves in the background. A crash halfway through a plain write leaves a file that doesn't parse, with the losses in the table above.

## The UI side

When the saved type is also sent to the UI (`Preferences` is), it derives `ts_rs::TS`. Run `npm run types`, and fill in the new field where `ui/e2e/fake-backend.ts` and `ui/tests/fixtures.ts` build that type. See the `vixen-tauri-command` skill.

## Checklist

- [ ] New fields have a default (`#[serde(default)]` on the struct or field) and a `///` comment
- [ ] A test parses hand-written JSON in the previous version's shape, and checks the values that come out
- [ ] Renames have `#[serde(alias)]`; removed enum variants still read
- [ ] No `deny_unknown_fields` on a struct that lost a field
- [ ] Loaded values are validated, never unwrapped
- [ ] Written with `write_atomically`
- [ ] `npm run types` run if the UI receives it; `npm run check` passes
