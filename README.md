<p align="center">
  <img src="src-tauri/icons/128x128@2x.png" width="112" height="112" alt="Vixen's icon">
</p>

<h1 align="center">Vixen</h1>

<p align="center">
  <strong>Coding agents, a mail catcher and local services, in one Mac app.</strong>
</p>

<p align="center">
  Hand a task to an agent and keep working. Each agent gets its own git worktree, database,<br>
  inbox and app port, so it never trips over you or the other agents.
</p>

<p align="center">
  <a href="https://github.com/DominiqueSmaele/vixen/releases"><img src="https://img.shields.io/github/v/release/DominiqueSmaele/vixen?include_prereleases&label=download&color=7c5cff" alt="Download"></a>
  <img src="https://img.shields.io/badge/macOS-Apple%20Silicon-111?logo=apple&logoColor=white" alt="macOS on Apple Silicon">
  <img src="https://img.shields.io/badge/status-alpha-f59e0b" alt="Alpha">
  <img src="https://img.shields.io/badge/built%20with-Tauri%20%2B%20Rust-24c8db" alt="Built with Tauri and Rust">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-6b7280" alt="License: MIT"></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/task-dark.png">
    <img src="docs/screenshots/task-light.png" width="880" alt="An agent's finished task in Vixen, with its worktree, app, database, branch and changes beside it">
  </picture>
</p>

> [!NOTE]
> Vixen is in **alpha**. Expect rough edges, and please [open an issue](https://github.com/DominiqueSmaele/vixen/issues) when something breaks or feels wrong.

## What's inside

### 🦊 Agents that work beside you

- **Start a task** from a prompt, a pasted GitHub issue or a Linear ticket, with images and other files if you like.
- **Continue what's there:** paste a pull request's link, or pick a branch, and the task works on that branch instead of a new one.
- **Pick your agent:** Claude Code, or Vixen's own engine on Anthropic, OpenAI, Google Gemini, Mistral, xAI, DeepSeek, Moonshot, Groq, OpenRouter, Ollama or any compatible API.
- **Each task gets its own worktree and branch,** set up the first time the agent changes something, so a quick question costs nothing.
- **Each task gets its own app, too:** a database, a port with a preview, and an inbox for the mail it sends.
- **HTTPS addresses** (off until you switch them on in Settings → Project apps): each task's app also gets an address such as `https://fix-login.localhost:8443`, with subdomains, and each project one of its own, such as `https://shop.localhost:8443`, that runs your checkout whenever Vixen is open. Secure cookies work, and tasks no longer share cookies. Vixen makes the certificate on your Mac, for `.localhost` and `.test` names only, and macOS asks you before trusting it. Without Herd or Valet you can also choose addresses such as `https://fix-login.test`, without a port: macOS asks for your password once, as Vixen then adds `/etc/resolver/test`, and removes it when you turn them off. Names under `.localhost` need macOS 26 or later; on older versions only Chrome and Firefox find them, so apps keep their plain addresses. Sign-in services may want each address registered, and some refuse local names.
- **Teams:** a lead agent splits work between workers, and a reviewer checks it before it's merged. Vixen warns you, and the agents, when their changes conflict, and tasks can wait in a queue to start after another one merges.
- **Safe by default:** commands on Vixen's tools run in a sandbox that keeps writes inside the worktree (Codex uses its own). You set per-project allow and never rules, every turn is a checkpoint you can restore, and each agent has a spending limit.
- **Correct it once:** say “we never edit generated files” and Vixen offers to save that as an instruction of the project, which later tasks follow. Nothing is saved until you click, and you can start one from any message of yours.
- **Work through the night:** a task the Claude limit stops goes on by itself once the limit resets, and queued tasks start then too.
- **Several Claude accounts:** add your other accounts in Settings, and continue a stopped task on one of them.
- **Dictate instead of typing:** talk, and the words appear in the message box to edit and send (<kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>D</kbd>). Your Mac does the listening, without a server.
- **Pick up after a restart:** when Vixen closed while agents worked, one click continues them all.
- **Tasks that start on their own:** on a schedule, or when a GitHub or Linear issue gets a label, someone asks you for a review, Sentry sees a new error, CI fails on the base branch, Dependabot opens an alert, or your app fails on a webhook. They can plan first and wait for your approval.
- **Agents ask when they need a decision:** pick one of their options or write your own answer, and they go on right away.
- **Side questions:** type `/btw` and a question to ask about a task while it works, without interrupting it.
- **Put a task on hold,** or snooze it until this evening, tomorrow or Monday. It keeps its worktree, database and conversation, while its agent and app stop to free memory. A message or news on its pull request brings it back.
- **Review the change** file by file, ticking off what you viewed, with inline comments that go back to the agent, or edit a file yourself right there, then commit, merge or open a pull request. Vixen tells the agent about failed checks and review comments on its pull request. Agents can read and search the issues, pull requests and CI logs of the project's own GitHub repository, and never write there. The task shows the pull request's checks, review and conflicts, with buttons to have the agent fix them. One bar above the task always says where its branch stands and gives the next step: commit and push, create the pull request, or merge it on GitHub at exactly the commit you see. Vixen can archive the task once that's merged on GitHub.
- **See what changed on screen:** when an agent changes how a page looks, it takes pictures before and after, on a desktop, tablet or phone size, and you compare them with a slider.
- **Your app beside the chat:** open a task's app next to its conversation (<kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>B</kbd>) and use it there. Click an element to comment on it, and the agent gets your comment with a picture.
- **A map of your code:** agents look up a project's folders, a file's outline, where something is defined and who uses it, instead of reading whole files. The map is kept per project, shared by all its worktrees, and stays up to date with each agent's changes. It reads Rust, TypeScript, JavaScript, PHP, Python and Go.
- **Runtime context** (off until you switch it on): see what each request to an app Vixen runs did, its queries, log lines, queued jobs, `dump()` output and outgoing HTTP calls, without changing the app. The Requests view (<kbd>⌘</kbd> <kbd>5</kbd>) shows them to you and points out repeated and slow queries; agents read the same for their own app. PHP, Node, Python and Ruby apps report by themselves; any other stack can post to the same endpoint.
- **Built in:** a terminal in the agent's worktree (<kbd>⌘</kbd> <kbd>J</kbd>), a headless browser for agents to try their app as a desktop, tablet or phone shows it and check its accessibility, and a palette to find any task (<kbd>⌘</kbd> <kbd>K</kbd>).
- **Your own coding agents too:** switch on _Use Vixen in your coding agents (MCP)_ in Settings, and Claude Code, Codex and Cursor get Vixen's caught mail, services, webhooks, browser and code map, for the project you're in.

### ✉️ A mail catcher

<img src="docs/screenshots/mail.png" width="880" alt="A caught mail in Vixen, with HTML, Text, Source, Headers, Links and Mail apps tabs">

Point your app's SMTP at `127.0.0.1:2525` and every mail lands in Vixen instead of a real inbox.

- See the HTML at desktop, tablet and phone widths, or the text, source and headers.
- Check every link in a mail, and see which parts common mail apps won't show.
- Get an inbox per project, and send a mail on to a real address when you want to see it there.
- Read caught mail from your tests at `http://127.0.0.1:2580/api/mails`.

### 🗄️ Local services

<img src="docs/screenshots/services.png" width="880" alt="Vixen's Services view with MySQL running and Redis ready to install">

MySQL, PostgreSQL, Redis, Memcached, Meilisearch, Typesense, MongoDB and S3 storage. Vixen installs them with Homebrew and runs them on 127.0.0.1.

- Start and stop each one, or have it start with Vixen. Run several versions side by side.
- Run your own projects' apps too, from Settings → Project apps: PHP, Node, Python, Ruby, Go, a static site, or any command you set. One that's on runs whenever Vixen does, and starts again if it crashes. Each gets a port of its own, a log, and its requests in the Requests view. With HTTPS addresses in use they're all on, until you switch one off.
- Copy the `.env` lines for your project and read the logs.
- Browse databases, open them in TablePlus, Sequel Ace or Postico, and take snapshots you can restore.
- Start each new task with a copy of a snapshot, so agents test on realistic data. Pick one in the project's settings, under App. It's loaded once; after that a copy takes seconds, also of a few GB.
- **Languages:** see every version of PHP, Node, Python, Ruby and Go on your Mac, and install, update and remove Homebrew's. Each project runs on the version its own files ask for, such as `.nvmrc` or `composer.json`, in everything Vixen starts for it; its settings show which that is and let you pick another. Versions from Herd, nvm, mise and other tools are used, never changed. For Homebrew's PHP, set its limits and add Redis, Xdebug, Imagick or PCOV, for what Vixen runs only.

Close the window and Vixen keeps running in the menu bar, with your services and agents still going. Its menu shows how much of your Claude and Codex plans' session and weekly limits is used, and when they reset.

## Install

1. Download the `.dmg` of the newest version from [Releases](https://github.com/DominiqueSmaele/vixen/releases) and drag Vixen to Applications.
2. Open it. Vixen isn't notarized by Apple yet, so macOS stops it the first time. Go to **System Settings → Privacy & Security**, scroll down, and click **Open Anyway** next to Vixen.<br>
   Or, in Terminal: `xattr -dr com.apple.quarantine /Applications/Vixen.app`
3. The setup page shows which agents, projects and tools Vixen found on your Mac.

Vixen updates itself: it looks for a new version every few hours, downloads it in the background and offers to restart into it. Turn that off, or check at once, in **Settings → General**.

It keeps Claude Code, Codex and Gemini up to date too, once a day, each the way you installed it (Claude Code's own updater, npm or Homebrew), and only while no agent, terminal or other app is using it. A copy installed some other way is left to you. Turn that off in the same place.

**You need** a Mac with Apple Silicon and `git`. For agents, use [Claude Code](https://claude.com/claude-code) signed in, or an API key for one of the providers above. For services, you need [Homebrew](https://brew.sh). Pull requests use the [GitHub CLI](https://cli.github.com).

## Privacy

Your code, prompts and keys stay on your Mac. Keys live in the macOS Keychain, and Vixen's servers can only be reached from this Mac.

When you dictate a message, macOS turns your speech into text on your Mac. The sound is never saved or sent anywhere.

To help fix bugs, Vixen sends **error reports** to its makers through [Sentry](https://sentry.io) when it crashes or its window hits an error. Before a report leaves, Vixen strips your computer's name, your home folder and anything that looks like a key. Turn reports off in **Settings → General → Error reports**.

## Build from source

You need Rust (the version in `rust-toolchain.toml` installs itself), Node and the Tauri CLI.

```sh
brew install cargo-deny typos-cli cargo-nextest
cargo install tauri-cli --version "^2"
npm install

cargo tauri dev    # run Vixen with the UI reloading as you edit
npm run check      # lint and every test
npm run dmg        # build the installer
```

`npm run release` builds a release: the installer, and the signed update installed copies download. It needs the updater key (see `scripts/release.sh`) and says what to upload and commit.

The backend is Rust in `src-tauri/src`; the UI is plain TypeScript in `ui/`, with no framework. Before you change code, read [AGENTS.md](AGENTS.md) for the layout and commands, and [STYLE.md](STYLE.md) for the rules.

## License

Vixen is open source under the [MIT License](LICENSE). Copyright © 2026 Dominique Smaele.
