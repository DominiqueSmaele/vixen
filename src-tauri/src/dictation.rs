//! Dictation: the user talks, and the words appear in the message box. macOS recognises them on
//! this Mac (`apple.rs`); this file decides when the microphone is on and whose words count.
//!
//! One thread owns the recogniser and handles everything in the order it comes: starts, stops,
//! answers to permission questions and recognised words. That keeps these rules:
//!
//! - Only one recording at a time: a new one closes the old one's microphone before its own opens.
//! - The microphone never opens after a stop, also when the stop came while macOS was still
//!   asking for permission, or overtook its start.
//! - Stopping, cancelling and failing all close the microphone. The window hiding or closing, its
//!   page loading again, and dictation being switched off cancel it here; switching task and
//!   sending the message cancel it from the window.
//! - Every update names its session, and an ended session gives none, so late words can't land
//!   in another message.
//! - Nothing said is saved, logged or sent anywhere but to Vixen's own window.

mod apple;

use serde::Serialize;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

/// How long the last words may take to come once the user stops talking.
const LAST_WORDS_WAIT: Duration = Duration::from_secs(2);
/// How often one recording goes on with another microphone, as when headphones connect.
const MAX_RESUMES: u32 = 5;
/// The longest language identifier taken, in bytes.
const MAX_LANGUAGE: usize = 20;
/// Shown when the thread is gone, which only a bug can cause.
const GONE: &str = "Dictation stopped working. Restart Vixen to use it again.";

/// A language dictation can be in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DictationLanguage {
    /// Such as `nl-BE`.
    pub id: String,
    /// Such as `Dutch (Belgium)`.
    pub name: String,
}

/// What a recording has to say to the message box, as the event `dictation-heard`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DictationHeard {
    /// The recording it's from, as the window named it.
    pub session: String,
    /// Everything said in it so far, which replaces what came before; None leaves it as it is.
    pub text: Option<String>,
    /// The recording is over, and nothing more comes from it.
    pub ended: bool,
    /// Why it ended, when something went wrong.
    pub error: Option<String>,
}

/// What the recogniser hears, or what happens to it.
#[derive(Debug, Clone, PartialEq)]
enum Heard {
    Words(Utterance),
    /// macOS changed the microphone, which stops the recording unless it's resumed.
    MicrophoneChanged,
    /// Recognition is done; the message says why when something went wrong.
    Ended(Option<String>),
}

/// What macOS makes of what is being said. It may still change its mind about all of it.
#[derive(Debug, Clone, Default, PartialEq)]
struct Utterance {
    text: String,
    /// When its first word starts and its last one ends, in seconds. Only true once it's
    /// `complete`: before that macOS makes them up, as a hundredth of a second for each word.
    starts_at: f64,
    ends_at: f64,
    /// A pause ended it: what comes next may leave its words out.
    complete: bool,
}

/// Takes what the recogniser hears, on any thread.
type Hear = Arc<dyn Fn(Heard) + Send + Sync>;
/// Takes the user's answer to the permission questions, on any thread.
type Answer = Box<dyn FnOnce(Result<(), String>) + Send>;

/// Speech recognition as macOS offers it, or a fake in tests. It stays on dictation's thread.
trait Speech {
    /// The languages it knows, by name.
    fn languages(&self) -> Vec<DictationLanguage>;
    /// See that Vixen may use the microphone and recognise speech, asking the user if needed.
    fn ask(&self, answer: Answer);
    /// Open the microphone and recognise on this Mac what's said in `language`; empty is the Mac's own.
    fn listen(&self, language: &str, hear: Hear) -> Result<Box<dyn Listening>, String>;
}

/// An open microphone being listened to. Dropping it closes the microphone and forgets the rest.
trait Listening {
    /// Close the microphone, and still recognise what was said before.
    fn finish(&mut self);
    /// Go on after macOS changed the microphone.
    fn resume(&mut self) -> Result<(), String>;
}

enum Message {
    Start { session: String, language: String, reply: oneshot::Sender<Result<bool, String>> },
    Answered { session: String, answer: Result<(), String> },
    Heard { session: String, heard: Heard },
    Stop { session: String, keep_last_words: bool },
    Cancel,
    Languages(oneshot::Sender<Vec<DictationLanguage>>),
}

/// The app's handle on dictation: it only passes messages to the thread, so it never blocks.
pub struct Dictation {
    messages: Sender<Message>,
}

impl Dictation {
    /// Dictation with macOS's own recogniser; `tell` passes updates on to the window.
    pub fn new(tell: impl Fn(&DictationHeard) + Send + 'static) -> Self {
        Self::with(|| Box::new(apple::AppleSpeech), LAST_WORDS_WAIT, tell)
    }

    /// `speech` is made on the thread it stays on: macOS's objects can't move between threads.
    fn with(speech: impl FnOnce() -> Box<dyn Speech> + Send + 'static, last_words_wait: Duration, tell: impl Fn(&DictationHeard) + Send + 'static) -> Self {
        let (messages, inbox) = channel();
        let own = messages.clone();
        std::thread::spawn(move || Desk { speech: speech(), messages: own, tell: Box::new(tell), last_words_wait, current: None, stopped_early: None }.run(&inbox));
        Self { messages }
    }

    /// Start a recording the window calls `session`, ending any other. Answers once the
    /// microphone is on, or with false when it was stopped before that.
    pub async fn start(&self, session: String, language: String) -> Result<bool, String> {
        let (reply, answer) = oneshot::channel();
        self.messages.send(Message::Start { session, language, reply }).map_err(|_| GONE)?;
        answer.await.map_err(|_| GONE)?
    }

    /// Close the microphone of `session`. With `keep_last_words` what was just said still comes.
    pub fn stop(&self, session: String, keep_last_words: bool) {
        let _ = self.messages.send(Message::Stop { session, keep_last_words });
    }

    /// End whatever recording there is, at once.
    pub fn cancel(&self) {
        let _ = self.messages.send(Message::Cancel);
    }

    pub async fn languages(&self) -> Result<Vec<DictationLanguage>, String> {
        let (reply, answer) = oneshot::channel();
        self.messages.send(Message::Languages(reply)).map_err(|_| GONE)?;
        answer.await.map_err(|_| GONE.into())
    }
}

/// The one recording there can be.
struct Recording {
    session: String,
    stage: Stage,
    transcript: Transcript,
}

enum Stage {
    /// macOS is asking the user for permission; the microphone is off.
    Asking { language: String, reply: oneshot::Sender<Result<bool, String>> },
    /// The microphone is on, or with `until` it's off and the last words may come until then.
    Listening { listening: Box<dyn Listening>, resumes: u32, until: Option<Instant> },
}

/// What runs on dictation's thread.
struct Desk {
    speech: Box<dyn Speech>,
    messages: Sender<Message>,
    tell: Box<dyn Fn(&DictationHeard)>,
    last_words_wait: Duration,
    current: Option<Recording>,
    /// The last recording stopped while there was none by that name: a quick stop can overtake
    /// its start on the way here, and that start must not open the microphone.
    stopped_early: Option<String>,
}

impl Desk {
    fn run(mut self, inbox: &Receiver<Message>) {
        loop {
            let until = match self.current.as_ref().map(|recording| &recording.stage) {
                Some(Stage::Listening { until, .. }) => *until,
                _ => None,
            };
            let message = match until {
                Some(until) => match inbox.recv_timeout(until.saturating_duration_since(Instant::now())) {
                    Ok(message) => Some(message),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match inbox.recv() {
                    Ok(message) => Some(message),
                    Err(_) => return,
                },
            };
            // macOS's objects are let go after each message, not when the thread ends.
            objc2::rc::autoreleasepool(|_| match message {
                Some(message) => self.handle(message),
                None => self.end(None),
            });
        }
    }

    fn handle(&mut self, message: Message) {
        match message {
            Message::Start { session, language, reply } => {
                if self.stopped_early.as_ref() == Some(&session) {
                    let _ = reply.send(Ok(false));
                    return;
                }
                self.end(None);
                self.current = Some(Recording { session: session.clone(), stage: Stage::Asking { language, reply }, transcript: Transcript::default() });
                let messages = self.messages.clone();
                self.speech.ask(Box::new(move |answer| {
                    let _ = messages.send(Message::Answered { session, answer });
                }));
            }
            Message::Answered { session, answer } => self.answered(&session, answer),
            Message::Heard { session, heard } => self.heard(&session, heard),
            Message::Stop { session, keep_last_words } => self.stop(&session, keep_last_words),
            Message::Cancel => self.end(None),
            Message::Languages(reply) => {
                let _ = reply.send(self.speech.languages());
            }
        }
    }

    /// The recording `session`, unless it's over.
    fn recording(&mut self, session: &str) -> Option<&mut Recording> {
        self.current.as_mut().filter(|recording| recording.session == session)
    }

    /// Open the microphone now the user allowed it, if they still want to dictate.
    fn answered(&mut self, session: &str, answer: Result<(), String>) {
        let Some(Recording { session, stage: Stage::Asking { language, reply }, transcript }) =
            self.current.take_if(|recording| recording.session == session && matches!(recording.stage, Stage::Asking { .. }))
        else {
            return;
        };
        let messages = self.messages.clone();
        let named = session.clone();
        let hear: Hear = Arc::new(move |heard| {
            let _ = messages.send(Message::Heard { session: named.clone(), heard });
        });
        let result = answer.and_then(|()| self.speech.listen(&language, hear)).map(|listening| {
            self.current = Some(Recording { session, stage: Stage::Listening { listening, resumes: 0, until: None }, transcript });
            true
        });
        let _ = reply.send(result);
    }

    fn heard(&mut self, session: &str, heard: Heard) {
        let Some(recording) = self.recording(session) else { return };
        match heard {
            Heard::Words(utterance) => {
                let text = Some(recording.transcript.hear(utterance));
                (self.tell)(&DictationHeard { session: session.into(), text, ended: false, error: None });
            }
            Heard::MicrophoneChanged => {
                let Stage::Listening { listening, resumes, until: None } = &mut recording.stage else { return };
                *resumes += 1;
                let result = if *resumes > MAX_RESUMES { Err("The microphone keeps changing. Start dictation again.".into()) } else { listening.resume() };
                if let Err(error) = result {
                    self.end(Some(error));
                }
            }
            Heard::Ended(error) => self.end(error),
        }
    }

    fn stop(&mut self, session: &str, keep_last_words: bool) {
        let last_words_by = Instant::now() + self.last_words_wait;
        let Some(recording) = self.recording(session) else {
            self.stopped_early = Some(session.into());
            return;
        };
        match &mut recording.stage {
            Stage::Listening { listening, until, .. } if keep_last_words => {
                if until.is_none() {
                    listening.finish();
                    *until = Some(last_words_by);
                }
            }
            _ => self.end(None),
        }
    }

    /// End the recording there is, with its microphone, and say so.
    fn end(&mut self, error: Option<String>) {
        let Some(Recording { session, stage, .. }) = self.current.take() else { return };
        match stage {
            Stage::Asking { reply, .. } => {
                let _ = reply.send(Ok(false));
            }
            // Closed before anyone hears it is.
            Stage::Listening { listening, .. } => drop(listening),
        }
        (self.tell)(&DictationHeard { session, text: None, ended: true, error });
    }
}

/// Everything said in one recording. After a pause macOS may start over with only the new words,
/// so the ones before it are kept here.
#[derive(Debug, Default)]
struct Transcript {
    /// What was said before the last pause macOS started over after.
    kept: String,
    /// The last complete utterance, while what came after it seems to say its words again.
    repeated: Option<Utterance>,
    latest: Utterance,
}

impl Transcript {
    /// Take what macOS now makes of it, and give everything said so far.
    fn hear(&mut self, utterance: Utterance) -> String {
        if utterance.text.trim().is_empty() {
            // Recognition can end on an empty result, which takes nothing back.
            if utterance.complete && !self.latest.complete {
                self.latest = Utterance { text: std::mem::take(&mut self.latest.text), complete: true, ..Utterance::default() };
            }
        } else {
            let latest = std::mem::replace(&mut self.latest, utterance);
            if latest.complete {
                if letters(&self.latest.text).starts_with(&letters(&latest.text)) {
                    self.repeated = Some(latest);
                } else {
                    self.kept = joined(&self.kept, &latest.text);
                    self.repeated = None;
                }
            }
            // Whether the same words were really said twice shows once both have their true times.
            let comes_later = |before: &mut Utterance| self.latest.complete && before.ends_at > 0.0 && self.latest.starts_at >= before.ends_at;
            if let Some(before) = self.repeated.take_if(comes_later) {
                self.kept = joined(&self.kept, &before.text);
            }
        }
        joined(&self.kept, &self.latest.text)
    }
}

/// `text` without case, spaces and punctuation, which change as macOS hears more.
fn letters(text: &str) -> String {
    text.chars().filter(|character| character.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Two parts of what was said, with a space between them unless their language uses none.
fn joined(before: &str, after: &str) -> String {
    let (before, after) = (before.trim(), after.trim());
    let spaceless = |character: char| matches!(character, '\u{3000}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}');
    let space = if before.is_empty() || after.is_empty() || before.ends_with(spaceless) { "" } else { " " };
    format!("{before}{space}{after}")
}

/// Whether `id` can be a language's, or empty for the Mac's own.
pub fn is_language(id: &str) -> bool {
    id.len() <= MAX_LANGUAGE && id.chars().all(|character| character.is_ascii_alphanumeric() || character == '-')
}

/// The language and region of an identifier such as `nl-BE` or `zh-Hans-CN`.
fn language_and_region(id: &str) -> (&str, Option<&str>) {
    let mut parts = id.split('-');
    let language = parts.next().unwrap_or_default();
    (language, parts.rfind(|part| part.len() == 2))
}

/// The supported language closest to the Mac's: the same one, or the same language as spoken in
/// the country it's named after (for English, the United States), or else as spoken anywhere.
fn closest<'a>(wanted: &str, supported: &'a [DictationLanguage]) -> Option<&'a DictationLanguage> {
    let (language, region) = language_and_region(wanted);
    let same: Vec<_> = supported.iter().map(|offered| (offered, language_and_region(&offered.id))).filter(|(_, (offered, _))| *offered == language).collect();
    let home = if language == "en" { "US".to_string() } else { language.to_uppercase() };
    let spoken_in = |place: Option<&str>| same.iter().find(|(_, (_, offered))| place.is_some() && *offered == place);
    spoken_in(region).or_else(|| spoken_in(Some(&home))).or(same.first()).map(|(offered, _)| *offered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// What the fake recogniser was asked and is doing.
    #[derive(Default)]
    struct Studio {
        /// Permission questions wait here when `holds_questions` is on.
        questions: Vec<Answer>,
        holds_questions: bool,
        denies: Option<String>,
        refuses_language: Option<String>,
        cannot_resume: bool,
        /// Microphones on now, the most there ever were at once, and how many were opened.
        open: usize,
        most_open: usize,
        opened: Vec<String>,
        resumed: usize,
        /// Where each recording's words go, oldest first.
        ears: Vec<Hear>,
    }

    type Shared = Arc<Mutex<Studio>>;

    struct FakeSpeech(Shared);

    struct FakeListening {
        studio: Shared,
        on: bool,
    }

    impl FakeListening {
        fn close(&mut self) {
            if std::mem::take(&mut self.on) {
                self.studio.lock().unwrap().open -= 1;
            }
        }
    }

    impl Speech for FakeSpeech {
        fn languages(&self) -> Vec<DictationLanguage> {
            offered(&["nl-BE"])
        }

        fn ask(&self, answer: Answer) {
            let mut studio = self.0.lock().unwrap();
            if studio.holds_questions {
                studio.questions.push(answer);
            } else {
                answer(studio.denies.clone().map_or(Ok(()), Err));
            }
        }

        fn listen(&self, language: &str, hear: Hear) -> Result<Box<dyn Listening>, String> {
            let mut studio = self.0.lock().unwrap();
            if let Some(refusal) = &studio.refuses_language {
                return Err(refusal.clone());
            }
            studio.open += 1;
            studio.most_open = studio.most_open.max(studio.open);
            studio.opened.push(language.into());
            studio.ears.push(hear);
            Ok(Box::new(FakeListening { studio: self.0.clone(), on: true }))
        }
    }

    impl Listening for FakeListening {
        fn finish(&mut self) {
            self.close();
        }

        fn resume(&mut self) -> Result<(), String> {
            let mut studio = self.studio.lock().unwrap();
            studio.resumed += 1;
            if studio.cannot_resume { Err("Connect a microphone to dictate.".into()) } else { Ok(()) }
        }
    }

    impl Drop for FakeListening {
        fn drop(&mut self) {
            self.close();
        }
    }

    struct Rig {
        dictation: Dictation,
        studio: Shared,
        told: Arc<Mutex<Vec<DictationHeard>>>,
    }

    impl Rig {
        fn new(studio: Studio) -> Self {
            Self::waiting(studio, Duration::from_secs(60))
        }

        fn waiting(studio: Studio, last_words_wait: Duration) -> Self {
            let studio = Arc::new(Mutex::new(studio));
            let told = Arc::new(Mutex::new(Vec::new()));
            let (shared, log) = (studio.clone(), told.clone());
            let dictation = Dictation::with(move || Box::new(FakeSpeech(shared)), last_words_wait, move |heard| log.lock().unwrap().push(heard.clone()));
            Self { dictation, studio, told }
        }

        async fn start(&self, session: &str) -> Result<bool, String> {
            self.dictation.start(session.into(), "nl-BE".into()).await
        }

        /// Wait until everything sent so far was handled: messages are handled in order.
        async fn settled(&self) {
            self.dictation.languages().await.unwrap();
        }

        /// What recording number `index` hears.
        fn hears(&self, index: usize, heard: Heard) {
            let ear = self.studio.lock().unwrap().ears[index].clone();
            ear(heard);
        }

        fn says(&self, index: usize, text: &str) {
            self.hears(index, Heard::Words(Utterance { text: text.into(), ..Utterance::default() }));
        }

        fn open(&self) -> usize {
            self.studio.lock().unwrap().open
        }

        fn told(&self) -> Vec<DictationHeard> {
            std::mem::take(&mut *self.told.lock().unwrap())
        }
    }

    fn words(session: &str, text: &str) -> DictationHeard {
        DictationHeard { session: session.into(), text: Some(text.into()), ended: false, error: None }
    }

    fn ended(session: &str, error: Option<&str>) -> DictationHeard {
        DictationHeard { session: session.into(), text: None, ended: true, error: error.map(Into::into) }
    }

    fn offered(ids: &[&str]) -> Vec<DictationLanguage> {
        ids.iter().map(|id| DictationLanguage { id: (*id).into(), name: (*id).into() }).collect()
    }

    #[tokio::test]
    async fn words_come_as_they_are_recognised_in_the_chosen_language() {
        let rig = Rig::new(Studio::default());
        assert_eq!(rig.start("a").await, Ok(true));
        rig.says(0, "Hallo");
        rig.says(0, "Hallo wereld");
        rig.settled().await;
        assert_eq!(rig.told(), [words("a", "Hallo"), words("a", "Hallo wereld")]);
        assert_eq!(rig.studio.lock().unwrap().opened, ["nl-BE"]);
    }

    #[tokio::test]
    async fn a_new_recording_closes_the_old_ones_microphone_first() {
        let rig = Rig::new(Studio::default());
        rig.start("a").await.unwrap();
        rig.start("b").await.unwrap();
        rig.says(0, "late");
        rig.says(1, "new");
        rig.settled().await;
        assert_eq!((rig.open(), rig.studio.lock().unwrap().most_open), (1, 1));
        assert_eq!(rig.told(), [ended("a", None), words("b", "new")], "the old one's late words go nowhere");
    }

    #[tokio::test]
    async fn starts_at_the_same_moment_leave_one_microphone_on() {
        let rig = Rig::new(Studio::default());
        let (first, second, third) = tokio::join!(rig.start("a"), rig.start("b"), rig.start("c"));
        assert!([first, second, third].iter().all(Result::is_ok));
        rig.settled().await;
        assert_eq!((rig.open(), rig.studio.lock().unwrap().most_open), (1, 1));
    }

    #[tokio::test]
    async fn stopping_closes_the_microphone_at_once_and_keeps_the_last_words() {
        let rig = Rig::new(Studio::default());
        rig.start("a").await.unwrap();
        rig.dictation.stop("a".into(), true);
        rig.settled().await;
        assert_eq!(rig.open(), 0);
        assert_eq!(rig.told(), [], "it isn't over while the last words are on their way");
        rig.says(0, "the last words");
        rig.hears(0, Heard::Ended(None));
        rig.says(0, "too late");
        rig.settled().await;
        assert_eq!(rig.told(), [words("a", "the last words"), ended("a", None)]);
    }

    #[tokio::test]
    async fn last_words_that_never_come_are_given_up_on() {
        let rig = Rig::waiting(Studio::default(), Duration::from_millis(20));
        rig.start("a").await.unwrap();
        rig.dictation.stop("a".into(), true);
        let deadline = Instant::now() + Duration::from_secs(10);
        while rig.told.lock().unwrap().is_empty() {
            assert!(Instant::now() < deadline, "it never gave up");
            tokio::task::yield_now().await;
        }
        rig.says(0, "too late");
        rig.settled().await;
        assert_eq!(rig.told(), [ended("a", None)]);
    }

    #[tokio::test]
    async fn stopping_without_the_last_words_drops_them() {
        let rig = Rig::new(Studio::default());
        rig.start("a").await.unwrap();
        rig.dictation.stop("a".into(), false);
        rig.says(0, "too late");
        rig.settled().await;
        assert_eq!((rig.open(), rig.told()), (0, vec![ended("a", None)]));
    }

    #[tokio::test]
    async fn sending_right_after_stopping_drops_the_last_words() {
        let rig = Rig::new(Studio::default());
        rig.start("a").await.unwrap();
        rig.dictation.stop("a".into(), true);
        rig.dictation.stop("a".into(), false);
        rig.says(0, "too late");
        rig.settled().await;
        assert_eq!(rig.told(), [ended("a", None)]);
    }

    #[tokio::test]
    async fn the_window_hiding_closes_the_microphone() {
        let rig = Rig::new(Studio::default());
        rig.start("a").await.unwrap();
        rig.dictation.cancel();
        rig.says(0, "too late");
        rig.settled().await;
        assert_eq!((rig.open(), rig.told()), (0, vec![ended("a", None)]));
    }

    #[tokio::test]
    async fn a_stop_for_an_older_recording_leaves_the_new_one_on() {
        let rig = Rig::new(Studio::default());
        rig.start("a").await.unwrap();
        rig.start("b").await.unwrap();
        rig.dictation.stop("a".into(), false);
        rig.settled().await;
        assert_eq!(rig.open(), 1);
    }

    #[tokio::test]
    async fn the_microphone_stays_off_when_the_user_stops_before_answering_macos() {
        for stop in [(|dictation| dictation.stop("a".into(), true)) as fn(&Dictation), |dictation| dictation.stop("a".into(), false), Dictation::cancel] {
            let rig = Rig::new(Studio { holds_questions: true, ..Studio::default() });
            let (started, ()) = tokio::join!(rig.start("a"), async {
                rig.settled().await;
                stop(&rig.dictation);
                rig.settled().await;
                let answer = rig.studio.lock().unwrap().questions.pop().unwrap();
                answer(Ok(()));
            });
            rig.settled().await;
            assert_eq!(started, Ok(false));
            assert_eq!(rig.studio.lock().unwrap().most_open, 0, "it never went on");
        }
    }

    #[tokio::test]
    async fn a_stop_that_overtakes_its_start_keeps_the_microphone_off() {
        let rig = Rig::new(Studio::default());
        rig.dictation.stop("a".into(), false);
        assert_eq!(rig.start("a").await, Ok(false));
        assert_eq!(rig.studio.lock().unwrap().most_open, 0);
        assert_eq!(rig.start("b").await, Ok(true), "the next one is another matter");
    }

    #[tokio::test]
    async fn an_answer_to_an_older_question_does_not_start_the_new_recording() {
        let rig = Rig::new(Studio { holds_questions: true, ..Studio::default() });
        let (first, second, ()) = tokio::join!(rig.start("a"), rig.start("b"), async {
            rig.settled().await;
            let answer = rig.studio.lock().unwrap().questions.remove(0);
            answer(Ok(()));
            rig.settled().await;
            assert_eq!(rig.open(), 0, "only the old question was answered");
            let answer = rig.studio.lock().unwrap().questions.remove(0);
            answer(Ok(()));
        });
        assert_eq!((first, second, rig.open()), (Ok(false), Ok(true), 1));
    }

    #[tokio::test]
    async fn a_denied_permission_says_where_to_allow_it_and_opens_nothing() {
        for (message, pane) in [(apple::MICROPHONE_DENIED, "Microphone"), (apple::SPEECH_DENIED, "Speech Recognition")] {
            assert!(message.contains(&format!("System Settings › Privacy & Security › {pane}")), "{message}");
            let rig = Rig::new(Studio { denies: Some(message.into()), ..Studio::default() });
            assert_eq!(rig.start("a").await, Err(message.into()));
            assert_eq!(rig.studio.lock().unwrap().most_open, 0);
        }
    }

    #[tokio::test]
    async fn a_refused_start_leaves_room_for_the_next() {
        let rig = Rig::new(Studio { refuses_language: Some("Add Dutch first.".into()), ..Studio::default() });
        assert_eq!(rig.start("a").await, Err("Add Dutch first.".into()));
        rig.studio.lock().unwrap().refuses_language = None;
        assert_eq!(rig.start("b").await, Ok(true));
        assert_eq!(rig.open(), 1);
    }

    #[tokio::test]
    async fn failing_recognition_closes_the_microphone_and_says_why() {
        let rig = Rig::new(Studio::default());
        rig.start("a").await.unwrap();
        rig.hears(0, Heard::Ended(Some("It stopped.".into())));
        rig.settled().await;
        assert_eq!((rig.open(), rig.told()), (0, vec![ended("a", Some("It stopped."))]));
    }

    #[tokio::test]
    async fn recording_goes_on_with_another_microphone_but_not_forever() {
        let rig = Rig::new(Studio::default());
        rig.start("a").await.unwrap();
        for _ in 0..MAX_RESUMES {
            rig.hears(0, Heard::MicrophoneChanged);
        }
        rig.settled().await;
        assert_eq!((rig.open(), rig.studio.lock().unwrap().resumed), (1, 5));
        rig.hears(0, Heard::MicrophoneChanged);
        rig.settled().await;
        assert_eq!(rig.open(), 0);
        assert!(rig.told()[0].error.is_some());
    }

    #[tokio::test]
    async fn losing_the_only_microphone_ends_the_recording() {
        let rig = Rig::new(Studio { cannot_resume: true, ..Studio::default() });
        rig.start("a").await.unwrap();
        rig.hears(0, Heard::MicrophoneChanged);
        rig.settled().await;
        assert_eq!((rig.open(), rig.told()), (0, vec![ended("a", Some("Connect a microphone to dictate."))]));
    }

    fn utterance(text: &str, starts_at: f64, ends_at: f64, complete: bool) -> Utterance {
        Utterance { text: text.into(), starts_at, ends_at, complete }
    }

    #[test]
    fn words_macos_changes_its_mind_about_are_replaced() {
        let mut transcript = Transcript::default();
        transcript.hear(utterance("Wreck a nice", 0.0, 0.0, false));
        assert_eq!(transcript.hear(utterance("Recognise speech", 0.0, 0.0, false)), "Recognise speech");
    }

    #[test]
    fn words_from_before_a_pause_stay_when_macos_starts_over() {
        let mut transcript = Transcript::default();
        transcript.hear(utterance("Fix the login.", 0.0, 0.0, true));
        assert_eq!(transcript.hear(utterance("Then", 0.0, 0.0, false)), "Fix the login. Then");
        assert_eq!(transcript.hear(utterance("Then test it", 0.0, 0.0, false)), "Fix the login. Then test it");
        let mut japanese = Transcript::default();
        japanese.hear(utterance("直して。", 0.0, 0.0, true));
        assert_eq!(japanese.hear(utterance("次", 0.0, 0.0, false)), "直して。次");
        let mut timed = Transcript::default();
        timed.hear(utterance("Yes", 0.5, 0.9, true));
        timed.hear(utterance("Yes", 0.0, 0.011, false));
        assert_eq!(timed.hear(utterance("Yes", 4.0, 4.3, true)), "Yes Yes", "the times tell the same word said twice apart");
        assert_eq!(timed.hear(utterance("Go", 0.0, 0.011, false)), "Yes Yes Go");
    }

    /// What macOS 15 gave for a sentence said a second after the microphone opened.
    #[test]
    fn a_sentence_is_not_doubled_when_its_true_times_come() {
        let mut transcript = Transcript::default();
        transcript.hear(utterance("Add", 0.0, 0.011, false));
        transcript.hear(utterance("Add all except larger for for later", 0.0, 0.077, false));
        assert_eq!(transcript.hear(utterance("Add all except larger for later", 0.96, 2.76, true)), "Add all except larger for later");
        assert_eq!(transcript.hear(utterance("", 0.0, 0.0, false)), "Add all except larger for later");
        assert_eq!(transcript.hear(utterance("Then", 0.0, 0.011, false)), "Add all except larger for later Then");
        assert_eq!(transcript.hear(utterance("Then stop", 10.44, 11.28, true)), "Add all except larger for later Then stop");
    }

    #[test]
    fn words_macos_repeats_after_a_pause_are_not_doubled() {
        let mut transcript = Transcript::default();
        transcript.hear(utterance("Fix the login", 0.2, 1.0, true));
        assert_eq!(transcript.hear(utterance("Fix the login. Then test", 0.2, 3.0, false)), "Fix the login. Then test");
        assert_eq!(transcript.hear(utterance("", 0.0, 0.0, true)), "Fix the login. Then test", "an empty last result takes nothing back");
    }

    #[test]
    fn the_macs_language_is_matched_to_the_closest_one_there_is() {
        let supported = offered(&["en-AU", "en-US", "nl-BE", "nl-NL", "sv-SE", "zh-CN", "zh-TW"]);
        let found = |wanted| closest(wanted, &supported).map(|language| language.id.as_str());
        assert_eq!(found("nl-BE"), Some("nl-BE"));
        assert_eq!(found("en-BE"), Some("en-US"));
        assert_eq!(found("nl"), Some("nl-NL"));
        assert_eq!(found("sv-FI"), Some("sv-SE"));
        assert_eq!(found("zh-Hant-TW"), Some("zh-TW"));
        assert_eq!(found("eo"), None);
    }

    #[test]
    fn only_a_language_identifier_is_taken_as_one() {
        assert!(["", "nl-BE", "zh-Hans-CN", "yue-CN"].iter().all(|id| is_language(id)));
        assert!(!["nl_BE", "../../etc", "a-language-that-is-too-long"].iter().any(|id| is_language(id)));
    }

    // ---- What macOS needs from the app --------------------------------------------------------

    /// macOS ends an app that asks for these without saying why.
    #[test]
    fn the_app_tells_macos_why_it_wants_the_microphone_and_speech_recognition() {
        let info = include_str!("../Info.plist");
        for key in apple::USAGE_KEYS {
            let reason = info.split(&format!("<key>{key}</key>")).nth(1).and_then(|rest| rest.split("<string>").nth(1)).and_then(|rest| rest.split("</string>").next());
            assert!(reason.is_some_and(|reason| reason.len() > 20), "{key} needs a reason in Info.plist");
        }
    }

    /// The released app is signed with the hardened runtime, which keeps the microphone silent without it.
    #[test]
    fn the_signed_app_is_entitled_to_the_microphone() {
        let config: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(config["bundle"]["macOS"]["entitlements"], "Entitlements.plist");
        let entitlements: String = include_str!("../Entitlements.plist").split_whitespace().collect();
        assert!(entitlements.contains("<key>com.apple.security.device.audio-input</key><true/>"));
        let release: serde_json::Value = serde_json::from_str(include_str!("../tauri.release.conf.json")).unwrap();
        assert!(release["bundle"]["macOS"].is_null(), "a release would replace the entitlements");
    }
}
