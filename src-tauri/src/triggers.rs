//! Tasks that start when something happens: a GitHub or Linear issue gets a label, someone asks for
//! a review, Sentry sees a new error, CI fails on the base branch, Dependabot warns about a
//! package, or the project's app fails on a webhook. Vixen looks every few minutes, so it needs no
//! public address, and what happened while it was closed starts its task when it's back.
//!
//! What always holds:
//! - An issue, review request or error starts at most one task per trigger. It's saved as started
//!   before its task is, so neither a restart nor a second look starts another. A review asked for
//!   again after it was given is a new request.
//! - A workflow that keeps failing is one failure, whatever commits come meanwhile: only once it
//!   passed can it fail anew. So is an address that keeps failing on webhooks, and a webhook the
//!   service sends again; a replay starts nothing, nor does a webhook to a task's own app.
//! - What was there already when a trigger was made, switched on or pointed elsewhere starts
//!   nothing: the first look that succeeds only notes it. Webhooks tell by when they came.
//! - A look or a start that fails loses nothing: the next look tries again.
//! - A trigger that was switched off, changed or removed while Vixen looked starts nothing. `round`
//!   tells: it goes up with each such change, and everything a look does checks it under the lock.
//! - A trigger starts at most `daily_limit` tasks a day. The rest wait for the next day.
//! - What people outside a GitHub project wrote starts no task, and Vixen gives it to no agent,
//!   unless the user allows it. An agent can still read it itself, as with `gh`.

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::clock::{Stamp, today};
use crate::config::Config;

/// How often Vixen looks for something new.
const INTERVAL: std::time::Duration = std::time::Duration::from_mins(2);
/// The most tasks a day a trigger can be set to start.
const MAX_DAILY: u32 = 100;
/// How many started items are remembered beyond those a look still finds.
const REMEMBERED: usize = 1_000;

/// What starts a trigger's tasks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum When {
    /// An open issue of the project's GitHub repository has the label.
    GithubIssue,
    /// The user is asked to review a pull request of the project's GitHub repository.
    GithubReview,
    /// An open Linear issue has the label.
    LinearIssue,
    /// Sentry sees an error for the first time.
    SentryError,
    /// A workflow fails on the branch the project's tasks start from.
    FailedCi,
    /// Dependabot opens an alert on the project's GitHub repository.
    DependabotAlert,
    /// The project's own app fails on a webhook Vixen caught, or doesn't answer.
    FailedWebhook,
}

/// How bad a Dependabot alert is, as GitHub rates it, mildest first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Low,
    Medium,
    #[default]
    High,
    Critical,
}

/// What the user picked for a trigger; an empty id makes a new one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct TriggerInput {
    pub id: String,
    pub name: String,
    pub project_id: String,
    pub prompt: String,
    pub when: When,
    /// The label an issue needs; unused for reviews and errors.
    #[serde(default)]
    pub label: String,
    /// The Sentry project, as `organization/project`; unused for the others.
    #[serde(default)]
    pub sentry_project: String,
    /// The mildest Dependabot alert that starts a task; unused for the others.
    #[serde(default)]
    pub severity: Severity,
    /// Only webhooks whose path contains this; empty for all, and unused for the others.
    #[serde(default)]
    pub webhook_path: String,
    /// Also start for what people outside the GitHub project wrote.
    #[serde(default)]
    pub outsiders: bool,
    /// The task plans first, and changes nothing until the user approves the plan.
    #[serde(default)]
    pub plan_first: bool,
    /// The most tasks it starts in a day.
    pub daily_limit: u32,
    pub on: bool,
}

/// A trigger as it's saved: what the user picked, and how far it got.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trigger {
    #[serde(flatten)]
    pub picked: TriggerInput,
    /// When it was made, switched on or pointed elsewhere last. Older errors start nothing.
    pub since: Stamp,
    /// Goes up when it's switched on or pointed elsewhere, so a look from before does nothing.
    #[serde(default)]
    pub round: u64,
    /// What was there already has been noted, so what's new from now on starts tasks.
    #[serde(default)]
    armed: bool,
    /// What it started a task for, or was there before it.
    #[serde(default)]
    seen: Vec<String>,
    /// The day `started_today` counts, as `2026-12-15`.
    #[serde(default)]
    day: String,
    #[serde(default)]
    started_today: u32,
    #[serde(default)]
    last_run: Option<Stamp>,
    /// Why the last look or start failed.
    #[serde(default)]
    last_error: Option<String>,
    /// How many wait for the next day.
    #[serde(default)]
    waiting: u32,
    /// How many were left alone because someone outside the project wrote them.
    #[serde(default)]
    left_alone: u32,
}

/// A trigger as the screen shows it.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct TriggerView {
    #[serde(flatten)]
    picked: TriggerInput,
    /// When it last started a task.
    last_run: Option<Stamp>,
    last_error: Option<String>,
    waiting: u32,
    left_alone: u32,
}

/// One thing a look found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    /// The same at every look. For a failure it's `<what fails>:<number>`, numbered as they came,
    /// and may be a newer one of those `covers` takes for the same. A webhook's ends in
    /// `:<content>`, which a webhook that's sent again shares.
    pub id: String,
    /// Where it is, for the agent: a link, or a caught webhook's id.
    pub url: String,
    /// For a failure: the number of the last time before it that the same thing passed, or 0.
    pub passed: u64,
    /// For a webhook: the number of the last time this very one passed, or 0.
    pub passed_itself: u64,
}

/// Whether `item` is what was noted as `seen`, or a failure that goes on since then.
fn covers(when: When, seen: &str, item: &Item) -> bool {
    if seen == item.id {
        return true;
    }
    if !matches!(when, When::FailedCi | When::FailedWebhook) {
        return false;
    }
    let parts = |id: &str| -> Option<(String, u64, Option<String>)> {
        let mut parts = id.split(':');
        Some((parts.next()?.to_string(), parts.next()?.parse().ok()?, parts.next().map(str::to_string)))
    };
    let (Some((what, number, content)), Some((fails, _, sent))) = (parts(seen), parts(&item.id)) else { return false };
    (what == fails && item.passed < number) || (content.is_some() && content == sent && item.passed_itself < number)
}

/// What a look found, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub items: Vec<Item>,
    /// How many were left out because someone outside the project wrote them.
    pub left_alone: u32,
}

/// Where triggers look and start their tasks: the agents, or a fake in tests.
pub trait Watcher: Send + Sync {
    /// Everything that matches the trigger now, started before or not.
    fn look(&self, trigger: &Trigger) -> impl Future<Output = Result<Found, String>> + Send;
    /// What the agent reads about `item` after the trigger's prompt.
    fn describe(&self, trigger: &Trigger, item: &Item) -> impl Future<Output = String> + Send;
    /// Start a task on the trigger's prompt and `about`.
    fn start(&self, trigger: &Trigger, about: &str) -> impl Future<Output = Result<(), String>> + Send;
}

/// The triggers that read back, leaving out any that don't, such as one a newer Vixen saved.
pub fn readable<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<Trigger>, D::Error> {
    let saved = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(saved.into_iter().filter_map(|trigger| serde_json::from_value(trigger).ok()).collect())
}

/// Whether `text` is an organization and a project as Sentry names them in addresses.
fn is_sentry_project(text: &str) -> bool {
    let slug = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    text.split_once('/').is_some_and(|(organization, project)| slug(organization) && slug(project))
}

impl TriggerInput {
    /// A trigger needs a project that's still there to run, but one whose project was removed
    /// can still be switched off.
    pub fn check_project(&self, exists: bool) -> Result<(), String> {
        if self.on && !exists {
            return Err("Pick a project for the trigger.".into());
        }
        Ok(())
    }

    /// As it's saved: trimmed, and without what its kind doesn't use.
    fn tidy(mut self) -> Self {
        for text in [&mut self.name, &mut self.prompt, &mut self.label, &mut self.sentry_project, &mut self.webhook_path] {
            *text = text.trim().to_string();
        }
        if !matches!(self.when, When::GithubIssue | When::LinearIssue) {
            self.label.clear();
        }
        if self.when != When::SentryError {
            self.sentry_project.clear();
        }
        if self.when != When::FailedWebhook {
            self.webhook_path.clear();
        }
        if self.when != When::DependabotAlert {
            self.severity = Severity::default();
        }
        if !matches!(self.when, When::GithubIssue | When::GithubReview) {
            self.outsiders = false;
        }
        self
    }

    fn validate(&self) -> Result<(), String> {
        if self.name.is_empty() || self.name.chars().count() > 60 {
            return Err("Give the trigger a name of up to 60 characters.".into());
        }
        if self.prompt.is_empty() || self.prompt.chars().count() > 20_000 {
            return Err("A trigger needs a prompt, of up to 20,000 characters.".into());
        }
        let needs_label = matches!(self.when, When::GithubIssue | When::LinearIssue);
        // GitHub reads a comma as several labels.
        if needs_label && (self.label.is_empty() || self.label.chars().count() > 100 || self.label.contains(',')) {
            return Err("Write the one label an issue needs, such as agent.".into());
        }
        if self.when == When::SentryError && !is_sentry_project(&self.sentry_project) {
            return Err("Write the Sentry project as organization/project, such as acme/shop.".into());
        }
        if self.webhook_path.chars().count() > 200 {
            return Err("Write at most 200 characters of the webhook's path, such as /webhooks/stripe.".into());
        }
        if !(1..=MAX_DAILY).contains(&self.daily_limit) {
            return Err(format!("Pick between 1 and {MAX_DAILY} tasks a day."));
        }
        Ok(())
    }

    /// Whether both look for the same things in the same place.
    fn looks_like(&self, other: &Self) -> bool {
        let place = |input: &Self| {
            let texts = [input.project_id.clone(), input.label.to_lowercase(), input.sentry_project.clone(), input.webhook_path.clone()];
            (input.when, texts, input.severity, input.outsiders)
        };
        place(self) == place(other)
    }
}

impl Trigger {
    /// Whether a task was started for `item`, or it was there before the trigger.
    fn knows(&self, item: &Item) -> bool {
        self.seen.iter().any(|seen| covers(self.picked.when, seen, item))
    }

    pub fn view(&self) -> TriggerView {
        TriggerView { picked: self.picked.clone(), last_run: self.last_run, last_error: self.last_error.clone(), waiting: self.waiting, left_alone: self.left_alone }
    }

    /// The first message of a task it starts, with what it reads about the item.
    pub fn message(&self, about: &str) -> String {
        format!("{}\n\n{about}", self.picked.prompt)
    }
}

/// Add or change a trigger. One that's switched on or looks elsewhere begins anew, so what's
/// there already starts nothing.
pub fn save(triggers: &mut Vec<Trigger>, input: TriggerInput) -> Result<(), String> {
    let mut input = input.tidy();
    input.validate()?;
    if input.id.is_empty() {
        input.id = new_id();
        triggers.push(begun(input, 1, None));
    } else {
        let kept = triggers.iter_mut().find(|trigger| trigger.picked.id == input.id).ok_or("That trigger is gone. Close this and make it again.")?;
        if (input.on && !kept.picked.on) || !input.looks_like(&kept.picked) {
            *kept = begun(input, kept.round + 1, Some(kept));
        } else {
            kept.picked = input;
        }
    }
    triggers.sort_by_key(|trigger| trigger.picked.name.to_lowercase());
    Ok(())
}

/// A trigger that has yet to look. The tasks `before` it was changed still count for today.
fn begun(picked: TriggerInput, round: u64, before: Option<&Trigger>) -> Trigger {
    Trigger {
        picked,
        since: Stamp::now(),
        round,
        armed: false,
        seen: Vec::new(),
        day: before.map(|before| before.day.clone()).unwrap_or_default(),
        started_today: before.map_or(0, |before| before.started_today),
        last_run: before.and_then(|before| before.last_run),
        last_error: None,
        waiting: 0,
        left_alone: 0,
    }
}

/// The saved trigger `looked` was copied from, if it's still on and looks for the same.
fn current<'a>(config: &'a mut Config, looked: &Trigger) -> Option<&'a mut Trigger> {
    config.triggers.iter_mut().find(|trigger| trigger.picked.id == looked.picked.id && trigger.round == looked.round && trigger.picked.on)
}

/// Take in what a look found, and give what's new. The first look only notes what's there.
fn observe(config: &Mutex<Config>, looked: &Trigger, found: &Found) -> Vec<Item> {
    let mut config = config.lock().unwrap();
    let Some(trigger) = current(&mut config, looked) else { return Vec::new() };
    let when = trigger.picked.when;
    let is_there = |id: &String| found.items.iter().any(|item| covers(when, id, item));
    let before = (trigger.armed, trigger.seen.clone());
    if trigger.picked.when == When::GithubReview {
        // Older versions of Vixen only noted the pull request: that was the request there is now.
        for seen in trigger.seen.iter_mut().filter(|seen| !seen.contains(':')) {
            if let Some(item) = found.items.iter().find(|item| item.id.split(':').next() == Some(seen.as_str())) {
                seen.clone_from(&item.id);
            }
        }
    }
    if trigger.armed {
        if trigger.picked.when == When::GithubReview {
            // Not known by when it was asked: gone means reviewed, so asking again is a new
            // request. One that is known stays noted, as a pull request closed and opened again
            // still has the request it had.
            trigger.seen.retain(|id| is_there(id) || !matches!(id.split_once(':'), None | Some((_, "0"))));
        }
        let mut spare = trigger.seen.len().saturating_sub(REMEMBERED);
        trigger.seen.retain(|id| {
            let forget = spare > 0 && !is_there(id);
            spare -= usize::from(forget);
            !forget
        });
    } else if when == When::FailedWebhook {
        // Only those from after the trigger began are found, so none was there already.
        trigger.armed = true;
    } else {
        trigger.armed = true;
        trigger.seen = found.items.iter().map(|item| item.id.clone()).collect();
    }
    let mut fresh: Vec<Item> = Vec::new();
    for item in &found.items {
        // What an earlier one of this look starts for, too.
        if !trigger.knows(item) && !fresh.iter().any(|earlier| covers(when, &earlier.id, item)) {
            fresh.push(item.clone());
        }
    }
    if before != (trigger.armed, trigger.seen.clone()) {
        config.save();
    }
    fresh
}

/// How claiming an item went.
enum Claim {
    /// It's this look's to start, for the trigger as it's saved now.
    Taken(Box<Trigger>),
    /// The day's tasks are used up.
    Full,
    /// The trigger was switched off, changed or removed, or the item was started already.
    Gone,
    /// It couldn't be saved, so starting it could start it twice.
    Unsaved(String),
}

/// Mark `item` as started, before its task is.
fn claim(config: &Mutex<Config>, looked: &Trigger, item: &Item, today: &str) -> Claim {
    let mut config = config.lock().unwrap();
    let Some(trigger) = current(&mut config, looked).filter(|trigger| !trigger.knows(item)) else { return Claim::Gone };
    if trigger.day != today {
        trigger.day = today.to_string();
        trigger.started_today = 0;
    }
    if trigger.started_today >= trigger.picked.daily_limit {
        return Claim::Full;
    }
    trigger.started_today += 1;
    trigger.seen.push(item.id.clone());
    let taken = trigger.clone();
    if let Err(error) = config.try_save() {
        give_back(&mut config, looked, item);
        return Claim::Unsaved(error);
    }
    Claim::Taken(Box::new(taken))
}

/// An item whose task didn't start is new again.
fn give_back(config: &mut Config, looked: &Trigger, item: &Item) {
    if let Some(trigger) = config.triggers.iter_mut().find(|trigger| trigger.picked.id == looked.picked.id && trigger.round == looked.round) {
        trigger.seen.retain(|id| *id != item.id);
        trigger.started_today = trigger.started_today.saturating_sub(1);
    }
}

/// Look once for one trigger, and start tasks for what's new. True when its row changed.
async fn look_for(config: &Mutex<Config>, looked: &Trigger, watcher: &impl Watcher) -> bool {
    let (mut error, mut waiting, mut started) = (None, 0, false);
    let mut left_alone = looked.left_alone;
    match watcher.look(looked).await {
        Err(why) => (error, waiting) = (Some(why), looked.waiting),
        Ok(found) => {
            left_alone = found.left_alone;
            let fresh = observe(config, looked, &found);
            for (index, item) in fresh.iter().enumerate() {
                let day = today();
                // Read first: once it's claimed, nothing slow comes between that and the start.
                let about = watcher.describe(looked, item).await;
                let trigger = match claim(config, looked, item, &day) {
                    Claim::Taken(trigger) => trigger,
                    Claim::Gone => break,
                    Claim::Full => {
                        waiting = u32::try_from(fresh.len() - index).unwrap_or(u32::MAX);
                        break;
                    }
                    Claim::Unsaved(why) => {
                        error = Some(why);
                        break;
                    }
                };
                let result = watcher.start(&trigger, &about).await;
                let mut config = config.lock().unwrap();
                match result {
                    Ok(()) => {
                        started = true;
                        if let Some(trigger) = config.triggers.iter_mut().find(|trigger| trigger.picked.id == looked.picked.id) {
                            trigger.last_run = Some(Stamp::now());
                        }
                    }
                    Err(why) => {
                        give_back(&mut config, looked, item);
                        error = Some(why);
                    }
                }
                config.save();
                if error.is_some() {
                    break;
                }
            }
        }
    }
    let mut config = config.lock().unwrap();
    let Some(trigger) = current(&mut config, looked) else { return started };
    if (&trigger.last_error, trigger.waiting, trigger.left_alone) == (&error, waiting, left_alone) {
        return started;
    }
    (trigger.last_error, trigger.waiting, trigger.left_alone) = (error, waiting, left_alone);
    config.save();
    true
}

/// Look once for every trigger that's on, or only those of one kind, one after another. True when
/// any row changed.
pub(crate) async fn look_for_all(config: &Mutex<Config>, watcher: &impl Watcher, only: Option<When>) -> bool {
    let is_wanted = |trigger: &&Trigger| trigger.picked.on && only.is_none_or(|when| trigger.picked.when == when);
    let on: Vec<Trigger> = config.lock().unwrap().triggers.iter().filter(is_wanted).cloned().collect();
    let mut changed = false;
    for trigger in on {
        changed |= look_for(config, &trigger, watcher).await;
    }
    changed
}

/// What has triggers look before their next time.
#[derive(Clone, Default)]
pub struct Wakes {
    /// A trigger was saved.
    pub saved: Arc<Notify>,
    /// An app failed on a webhook. Only triggers on that look: nobody asks a service sooner.
    pub webhook_failed: Arc<Notify>,
}

/// Look every `INTERVAL` for as long as Vixen runs, and at once when `wakes` says so. Calls
/// `changed` when the screen has something new to show.
pub fn watch(config: Arc<Mutex<Config>>, watcher: impl Watcher + 'static, wakes: Wakes, changed: impl Fn() + Send + 'static) {
    tauri::async_runtime::spawn(async move { keep_looking(&config, &watcher, &wakes, changed).await });
}

async fn keep_looking(config: &Mutex<Config>, watcher: &impl Watcher, wakes: &Wakes, changed: impl Fn() + Send) {
    let mut next = tokio::time::Instant::now();
    loop {
        let only = tokio::select! {
            () = tokio::time::sleep_until(next) => None,
            () = wakes.saved.notified() => None,
            () = wakes.webhook_failed.notified() => Some(When::FailedWebhook),
        };
        if look_for_all(config, watcher, only).await {
            changed();
        }
        // Webhooks that keep failing don't put off the others.
        if only.is_none() {
            next = tokio::time::Instant::now() + INTERVAL;
        }
    }
}

fn new_id() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_nanos()).unwrap_or_default();
    format!("trigger-{nanos:x}")
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    /// What there is to find, and the tasks started for it.
    #[derive(Default)]
    struct Fake {
        there: Mutex<Vec<String>>,
        /// The last time before them that what fails passed.
        passed: AtomicU64,
        started: Mutex<Vec<String>>,
        /// The kinds that were looked for, in order.
        looked: Mutex<Vec<When>>,
        look_fails: Mutex<Option<String>>,
        start_fails: Mutex<Option<String>>,
        /// Done while a look is under way, as when the user edits the trigger meanwhile.
        meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    }

    impl Fake {
        fn has(&self, ids: &[&str]) {
            *self.there.lock().unwrap() = ids.iter().map(ToString::to_string).collect();
        }

        fn started(&self) -> Vec<String> {
            std::mem::take(&mut *self.started.lock().unwrap())
        }
    }

    impl Watcher for Fake {
        async fn look(&self, trigger: &Trigger) -> Result<Found, String> {
            self.looked.lock().unwrap().push(trigger.picked.when);
            tokio::task::yield_now().await;
            if let Some(error) = self.look_fails.lock().unwrap().clone() {
                return Err(error);
            }
            Ok(Found {
                items: self
                    .there
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|id| Item { id: id.clone(), url: format!("u/{id}"), passed: self.passed.load(Ordering::Relaxed), passed_itself: 0 })
                    .collect(),
                left_alone: 0,
            })
        }

        async fn describe(&self, _: &Trigger, item: &Item) -> String {
            tokio::task::yield_now().await;
            if let Some(change) = self.meanwhile.lock().unwrap().take() {
                change();
            }
            item.url.clone()
        }

        async fn start(&self, trigger: &Trigger, about: &str) -> Result<(), String> {
            tokio::task::yield_now().await;
            if let Some(error) = self.start_fails.lock().unwrap().clone() {
                return Err(error);
            }
            self.started.lock().unwrap().push(trigger.message(about));
            Ok(())
        }
    }

    fn input(when: When) -> TriggerInput {
        TriggerInput {
            id: String::new(),
            name: "Fix bugs".into(),
            project_id: "shop".into(),
            prompt: "Fix it.".into(),
            when,
            label: "agent".into(),
            sentry_project: "acme/shop".into(),
            severity: Severity::High,
            webhook_path: String::new(),
            outsiders: false,
            plan_first: true,
            daily_limit: 5,
            on: true,
        }
    }

    /// A saved config with one trigger, in a folder of its own.
    fn config(name: &str, picked: TriggerInput) -> (Arc<Mutex<Config>>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("vixen-triggers-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let mut config = Config::load(&path);
        save(&mut config.triggers, picked).unwrap();
        config.save();
        (Arc::new(Mutex::new(config)), path)
    }

    /// The saved trigger, with `change` made by the user.
    fn edit(config: &Mutex<Config>, change: impl FnOnce(&mut TriggerInput)) {
        let mut config = config.lock().unwrap();
        let mut input = config.triggers[0].picked.clone();
        change(&mut input);
        save(&mut config.triggers, input).unwrap();
    }

    fn row(config: &Mutex<Config>) -> TriggerView {
        config.lock().unwrap().triggers[0].view()
    }

    #[tokio::test]
    async fn only_what_comes_after_the_first_look_starts_a_task_and_only_once_also_after_a_restart() {
        let (config, path) = config("once", input(When::GithubIssue));
        let fake = Fake::default();
        fake.has(&["1", "2"]);
        look_for_all(&config, &fake, None).await;
        assert_eq!(fake.started(), Vec::<String>::new(), "what was there already starts nothing");

        fake.has(&["1", "2", "3"]);
        assert!(look_for_all(&config, &fake, None).await);
        assert_eq!(fake.started(), ["Fix it.\n\nu/3"]);
        assert!(row(&config).last_run.is_some());
        assert!(!look_for_all(&config, &fake, None).await, "nothing new to show");

        let restarted = Mutex::new(Config::load(&path));
        fake.has(&["1", "2", "3", "4"]);
        look_for_all(&restarted, &fake, None).await;
        assert_eq!(fake.started(), ["Fix it.\n\nu/4"], "what came while Vixen was closed starts, and nothing twice");

        // Its label taken off and put back.
        fake.has(&[]);
        look_for_all(&restarted, &fake, None).await;
        fake.has(&["4"]);
        look_for_all(&restarted, &fake, None).await;
        assert_eq!(fake.started(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn two_looks_at_once_start_one_task() {
        let (config, _) = config("two-looks", input(When::GithubIssue));
        let fake = Fake::default();
        look_for_all(&config, &fake, None).await;
        fake.has(&["1"]);
        tokio::join!(look_for_all(&config, &fake, None), look_for_all(&config, &fake, None));
        assert_eq!(fake.started().len(), 1);

        // Both found it new before either claimed it.
        fake.has(&["1", "2"]);
        let looked = config.lock().unwrap().triggers[0].clone();
        let item = Item { id: "2".into(), url: "u/2".into(), ..Item::default() };
        assert!(matches!(claim(&config, &looked, &item, "2026-12-25"), Claim::Taken(_)));
        assert!(matches!(claim(&config, &looked, &item, "2026-12-25"), Claim::Gone));
    }

    #[tokio::test]
    async fn a_failed_look_or_start_is_said_and_tried_again() {
        let (config, _) = config("fails", input(When::LinearIssue));
        let fake = Fake::default();
        *fake.look_fails.lock().unwrap() = Some("No network.".into());
        fake.has(&["1"]);
        assert!(look_for_all(&config, &fake, None).await);
        assert_eq!(row(&config).last_error.as_deref(), Some("No network."));
        *fake.look_fails.lock().unwrap() = None;
        look_for_all(&config, &fake, None).await;
        assert_eq!((fake.started().len(), row(&config).last_error), (0, None), "a look that failed didn't count as the first");

        fake.has(&["1", "2", "3"]);
        *fake.start_fails.lock().unwrap() = Some("The project is gone.".into());
        look_for_all(&config, &fake, None).await;
        assert_eq!(row(&config).last_error.as_deref(), Some("The project is gone."));
        assert_eq!(config.lock().unwrap().triggers[0].started_today, 0, "what didn't start doesn't count");
        *fake.start_fails.lock().unwrap() = None;
        look_for_all(&config, &fake, None).await;
        assert_eq!(fake.started(), ["Fix it.\n\nu/2", "Fix it.\n\nu/3"]);
        assert_eq!(row(&config).last_error, None);
    }

    #[tokio::test]
    async fn nothing_starts_when_it_cant_be_saved_as_started() {
        let (config, path) = config("unsaved", input(When::GithubIssue));
        let fake = Fake::default();
        look_for_all(&config, &fake, None).await;
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path.parent().unwrap(), "a file in the folder's place").unwrap();
        fake.has(&["1"]);
        look_for_all(&config, &fake, None).await;
        assert_eq!(fake.started(), Vec::<String>::new());
        assert!(row(&config).last_error.is_some());

        std::fs::remove_file(path.parent().unwrap()).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        look_for_all(&config, &fake, None).await;
        assert_eq!(fake.started().len(), 1);
    }

    #[tokio::test]
    async fn a_trigger_switched_off_changed_or_removed_during_a_look_starts_nothing() {
        type Change = fn(&Mutex<Config>);
        let changes: [(&str, Change); 3] = [
            ("off", |config| edit(config, |input| input.on = false)),
            ("changed", |config| edit(config, |input| input.label = "other".into())),
            ("removed", |config| config.lock().unwrap().triggers.clear()),
        ];
        for (name, change) in changes {
            let (config, _) = config(&format!("meanwhile-{name}"), input(When::GithubIssue));
            let fake = Fake::default();
            look_for_all(&config, &fake, None).await;
            fake.has(&["1", "2"]);
            let edited = config.clone();
            *fake.meanwhile.lock().unwrap() = Some(Box::new(move || change(&edited)));
            look_for_all(&config, &fake, None).await;
            assert_eq!(fake.started(), Vec::<String>::new(), "{name}");
        }
    }

    #[tokio::test]
    async fn switched_on_again_or_pointed_elsewhere_it_begins_anew_and_a_new_prompt_doesnt() {
        let (config, _) = config("anew", input(When::GithubIssue));
        let fake = Fake::default();
        look_for_all(&config, &fake, None).await;

        edit(&config, |input| input.on = false);
        fake.has(&["1"]);
        look_for_all(&config, &fake, None).await;
        edit(&config, |input| input.on = true);
        look_for_all(&config, &fake, None).await;
        assert_eq!(fake.started(), Vec::<String>::new(), "what came while it was off is left alone");

        edit(&config, |input| input.label = "bug".into());
        fake.has(&["1", "7"]);
        look_for_all(&config, &fake, None).await;
        assert_eq!(fake.started(), Vec::<String>::new(), "so is what already had the other label");

        edit(&config, |input| input.prompt = "Look into it.".into());
        fake.has(&["1", "7", "8"]);
        look_for_all(&config, &fake, None).await;
        assert_eq!(fake.started(), ["Look into it.\n\nu/8"]);
    }

    #[tokio::test]
    async fn a_day_has_a_most_and_the_rest_wait_for_the_next() {
        let (config, _) = config("daily", TriggerInput { daily_limit: 2, ..input(When::SentryError) });
        let fake = Fake::default();
        look_for_all(&config, &fake, None).await;
        fake.has(&["1", "2", "3", "4"]);
        look_for_all(&config, &fake, None).await;
        assert_eq!((fake.started().len(), row(&config).waiting), (2, 2));
        look_for_all(&config, &fake, None).await;
        assert_eq!(fake.started().len(), 0);
        // Switching it off and on doesn't give it more.
        edit(&config, |input| input.on = false);
        edit(&config, |input| input.on = true);
        assert_eq!(config.lock().unwrap().triggers[0].started_today, 2);

        look_for_all(&config, &fake, None).await;
        fake.has(&["1", "2", "3", "4", "5"]);
        config.lock().unwrap().triggers[0].day = "2020-01-01".into();
        look_for_all(&config, &fake, None).await;
        assert_eq!((fake.started(), row(&config).waiting), (vec!["Fix it.\n\nu/5".to_string()], 0));
    }

    #[tokio::test]
    async fn a_review_asked_for_again_starts_another_task() {
        let (config, _) = config("review", input(When::GithubReview));
        let fake = Fake::default();
        look_for_all(&config, &fake, None).await;
        for there in [&["7"][..], &["7"], &[], &["7"]] {
            fake.has(there);
            look_for_all(&config, &fake, None).await;
        }
        assert_eq!(fake.started().len(), 2);
    }

    #[tokio::test]
    async fn a_pull_request_closed_and_opened_again_doesnt_start_its_review_twice() {
        let (config, _) = config("review-reopened", input(When::GithubReview));
        let fake = Fake::default();
        look_for_all(&config, &fake, None).await;
        for there in [&["7:100"][..], &["7:100"], &[], &["7:100"]] {
            fake.has(there);
            look_for_all(&config, &fake, None).await;
        }
        assert_eq!(fake.started().len(), 1);
        // Without knowing when it was asked, one that was gone is a new request.
        for there in [&["8:0"][..], &[], &["8:0"]] {
            fake.has(there);
            look_for_all(&config, &fake, None).await;
        }
        assert_eq!(fake.started().len(), 2);
    }

    #[tokio::test]
    async fn a_review_asked_for_again_between_two_looks_starts_another_task() {
        let (config, _) = config("review-between", input(When::GithubReview));
        let fake = Fake::default();
        look_for_all(&config, &fake, None).await;
        for there in [&["7:100"][..], &["7:100"], &["7:200"], &["7:200"]] {
            fake.has(there);
            look_for_all(&config, &fake, None).await;
        }
        assert_eq!(fake.started().len(), 2);
        // Noted by a Vixen that only knew the pull request: that request was started.
        config.lock().unwrap().triggers[0].seen = vec!["7".into()];
        look_for_all(&config, &fake, None).await;
        assert!(fake.started().is_empty());
        assert_eq!(config.lock().unwrap().triggers[0].seen, ["7:200"]);
    }

    #[tokio::test]
    async fn a_workflow_that_stays_red_starts_one_task_until_it_passed_and_fails_again() {
        let (config, path) = config("ci", input(When::FailedCi));
        let fake = Fake::default();
        fake.has(&["7:100"]);
        look_for_all(&config, &fake, None).await;
        fake.has(&["7:110"]);
        look_for_all(&config, &fake, None).await;
        assert_eq!(fake.started(), Vec::<String>::new(), "it was red when the trigger was made");

        // It passed between two looks, and failed again.
        fake.passed.store(120, Ordering::Relaxed);
        fake.has(&["7:130"]);
        tokio::join!(look_for_all(&config, &fake, None), look_for_all(&config, &fake, None));
        assert_eq!(fake.started(), ["Fix it.\n\nu/7:130"]);

        // More commits while it's red, seen by a look from before and one after a restart.
        let (looked, newer) = (config.lock().unwrap().triggers[0].clone(), Item { id: "7:140".into(), url: String::new(), passed: 120, passed_itself: 0 });
        assert!(matches!(claim(&config, &looked, &newer, "2026-12-25"), Claim::Gone));
        let restarted = Mutex::new(Config::load(&path));
        fake.has(&["7:140"]);
        look_for_all(&restarted, &fake, None).await;
        // The run it started for is being retried, so an older failure is the newest there is.
        fake.has(&["7:125"]);
        look_for_all(&restarted, &fake, None).await;
        assert_eq!(fake.started(), Vec::<String>::new());

        // The run it started for passed on a retry, and a later one fails.
        fake.passed.store(130, Ordering::Relaxed);
        fake.has(&["7:150"]);
        *fake.start_fails.lock().unwrap() = Some("The disk is full.".into());
        look_for_all(&restarted, &fake, None).await;
        *fake.start_fails.lock().unwrap() = None;
        fake.has(&["7:160"]);
        look_for_all(&restarted, &fake, None).await;
        assert_eq!(fake.started(), ["Fix it.\n\nu/7:160"], "a start that failed is tried again, once");
        fake.has(&["7:160", "8:155"]);
        look_for_all(&restarted, &fake, None).await;
        assert_eq!(fake.started(), ["Fix it.\n\nu/8:155"], "another workflow is another failure");
    }

    #[tokio::test]
    async fn the_alerts_a_repository_had_start_nothing_also_once_milder_ones_count() {
        let (config, path) = config("alerts", input(When::DependabotAlert));
        let fake = Fake::default();
        // Alerts are off at first: switched on later, what GitHub finds then was there already.
        *fake.look_fails.lock().unwrap() = Some("Dependabot alerts are off.".into());
        look_for_all(&config, &fake, None).await;
        *fake.look_fails.lock().unwrap() = None;
        let many: Vec<String> = (1..=80).map(|number| number.to_string()).collect();
        fake.has(&many.iter().map(String::as_str).collect::<Vec<_>>());
        look_for_all(&config, &fake, None).await;
        edit(&config, |input| input.severity = Severity::Low);
        fake.has(&["80", "81", "82"]);
        look_for_all(&config, &fake, None).await;
        assert_eq!(fake.started(), Vec::<String>::new());

        // Fixed, then opened again by GitHub, which keeps its number.
        let restarted = Mutex::new(Config::load(&path));
        fake.has(&["83"]);
        look_for_all(&restarted, &fake, None).await;
        fake.has(&["80", "83"]);
        look_for_all(&restarted, &fake, None).await;
        assert_eq!(fake.started(), ["Fix it.\n\nu/83"]);
    }

    #[tokio::test]
    async fn a_failed_webhook_starts_its_task_at_once_without_asking_any_service_sooner() {
        let (config, _) = config("webhook-wake", input(When::FailedWebhook));
        save(&mut config.lock().unwrap().triggers, TriggerInput { name: "Issues".into(), ..input(When::GithubIssue) }).unwrap();
        let (fake, wakes) = (Arc::new(Fake::default()), Wakes::default());
        let (watched, watcher, woken) = (config.clone(), fake.clone(), wakes.clone());
        let looking = tokio::spawn(async move { keep_looking(&watched, &*watcher, &woken, || ()).await });
        let wait_until = |count: usize| {
            let fake = fake.clone();
            async move {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
                while fake.looked.lock().unwrap().len() < count {
                    assert!(std::time::Instant::now() < deadline, "never looked");
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            }
        };
        wait_until(2).await;
        fake.has(&["a-broke:5:x"]);
        wakes.webhook_failed.notify_one();
        wait_until(3).await;
        wakes.webhook_failed.notify_one();
        wait_until(4).await;
        looking.abort();
        let mut looked = fake.looked.lock().unwrap().clone();
        assert_eq!(looked.split_off(2), [When::FailedWebhook; 2], "only webhooks were looked for again");
        assert_eq!(fake.started(), ["Fix it.\n\nu/a-broke:5:x"]);
    }

    #[test]
    fn a_webhook_sent_again_is_known_wherever_it_fails_until_it_passed_itself() {
        let item = |id: &str, passed: u64, passed_itself: u64| Item { id: id.into(), passed, passed_itself, ..Item::default() };
        let known = |item: &Item| covers(When::FailedWebhook, "a-broke:50:x", item);
        assert!(known(&item("a-broke:60:y", 40, 0)), "the address still fails");
        assert!(!known(&item("a-broke:60:y", 55, 0)), "the address passed in between");
        assert!(!known(&item("a-silent:60:y", 40, 0)), "the app being off is something else");
        assert!(known(&item("a-silent:60:x", 55, 0)), "but not for a webhook that had its task");
        assert!(!known(&item("a-broke:60:x", 55, 55)), "unless that webhook passed in between");
        assert!(!covers(When::GithubReview, "7:50", &item("7:60", 0, 0)));
    }

    #[test]
    fn remembers_enough_and_never_forgets_what_is_still_there() {
        let (config, _) = config("remember", input(When::GithubIssue));
        let ids: Vec<String> = (0..REMEMBERED + 5).map(|id| id.to_string()).collect();
        {
            let mut config = config.lock().unwrap();
            config.triggers[0].armed = true;
            config.triggers[0].seen = ids;
        }
        let looked = config.lock().unwrap().triggers[0].clone();
        let found = Found { items: vec![Item { id: "0".into(), url: String::new(), ..Item::default() }], left_alone: 0 };
        assert!(observe(&config, &looked, &found).is_empty());
        let config = config.lock().unwrap();
        let seen = &config.triggers[0].seen;
        assert!(seen.len() == REMEMBERED && seen[0] == "0" && seen[1] == "6", "{:?}", &seen[..3]);
    }

    #[test]
    fn refuses_what_cant_work_and_drops_what_its_kind_doesnt_use() {
        let refused = |change: fn(&mut TriggerInput), when: When| {
            let mut picked = input(when);
            change(&mut picked);
            save(&mut Vec::new(), picked).unwrap_err()
        };
        assert!(refused(|input| input.name = " ".into(), When::GithubIssue).contains("name"));
        assert!(refused(|input| input.prompt.clear(), When::GithubIssue).contains("prompt"));
        assert!(refused(|input| input.label = "a,b".into(), When::GithubIssue).contains("label"));
        assert!(refused(|input| input.label.clear(), When::LinearIssue).contains("label"));
        for bad in ["shop", "acme/", "acme/shop/../x", "acme/shop?x=1"] {
            let picked = TriggerInput { sentry_project: bad.into(), ..input(When::SentryError) };
            assert!(save(&mut Vec::new(), picked).unwrap_err().contains("organization/project"), "{bad}");
        }
        assert!(refused(|input| input.daily_limit = 0, When::SentryError).contains("between 1 and 100"));
        assert!(refused(|input| input.id = "gone".into(), When::GithubIssue).contains("is gone"));

        let mut saved = Vec::new();
        save(&mut saved, TriggerInput { outsiders: true, ..input(When::SentryError) }).unwrap();
        assert_eq!((saved[0].picked.label.as_str(), saved[0].picked.outsiders), ("", false));
        let unused = TriggerInput { severity: Severity::Low, webhook_path: "/a".into(), ..input(When::FailedCi) };
        save(&mut saved, unused).unwrap();
        assert_eq!((saved[1].picked.severity, saved[1].picked.webhook_path.as_str()), (Severity::High, ""));
        assert!(refused(|input| input.webhook_path = "x".repeat(201), When::FailedWebhook).contains("path"));
        assert!(input(When::GithubIssue).check_project(false).is_err());
        assert!(TriggerInput { on: false, ..input(When::GithubIssue) }.check_project(false).is_ok());
    }
}
