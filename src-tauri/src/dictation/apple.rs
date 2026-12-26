//! macOS's side of dictation: its permission questions, the microphone (`AVAudioEngine`) and its
//! speech recognition (`SFSpeechRecognizer`), always on this Mac. All of dictation's `unsafe` is
//! here. The newer `SpeechAnalyzer` needs macOS 26 and can only be called from Swift.

use super::{Answer, DictationLanguage, Hear, Heard, Listening, Speech, Utterance, closest};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, sel};
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_avf_audio::{AVAudioEngine, AVAudioEngineConfigurationChangeNotification, AVAudioPCMBuffer, AVAudioTime};
use objc2_foundation::{NSBundle, NSError, NSLocale, NSNotification, NSNotificationCenter, NSOperationQueue, NSString};
use objc2_speech::{
    SFSpeechAudioBufferRecognitionRequest, SFSpeechRecognitionResult, SFSpeechRecognitionTask, SFSpeechRecognitionTaskHint, SFSpeechRecognizer,
    SFSpeechRecognizerAuthorizationStatus,
};
use std::panic::AssertUnwindSafe;
use std::ptr::NonNull;
use std::sync::Mutex;

/// What Info.plist must explain, or macOS ends the app when it asks.
pub(super) const USAGE_KEYS: [&str; 2] = ["NSMicrophoneUsageDescription", "NSSpeechRecognitionUsageDescription"];
pub(super) const MICROPHONE_DENIED: &str = "Allow Vixen in System Settings › Privacy & Security › Microphone to dictate.";
pub(super) const SPEECH_DENIED: &str = "Allow Vixen in System Settings › Privacy & Security › Speech Recognition to dictate.";
const NO_MICROPHONE: &str = "Connect a microphone to dictate.";
const STOPPED: &str = "Speech recognition stopped. Start dictation again.";

/// How much sound each piece handed to the recogniser holds, in samples: a small part of a second.
const PIECE: u32 = 1024;

pub(super) struct AppleSpeech;

impl Speech for AppleSpeech {
    fn languages(&self) -> Vec<DictationLanguage> {
        supported_languages()
    }

    fn ask(&self, answer: Answer) {
        let bundle = NSBundle::mainBundle();
        if USAGE_KEYS.iter().any(|key| bundle.objectForInfoDictionaryKey(&NSString::from_str(key)).is_none()) {
            return answer(Err("This build of Vixen can’t use the microphone. Install the released app to dictate.".into()));
        }
        ask_for_microphone(Box::new(move |allowed| match allowed {
            Ok(()) => ask_for_speech(answer),
            Err(refusal) => answer(Err(refusal)),
        }));
    }

    fn listen(&self, language: &str, hear: Hear) -> Result<Box<dyn Listening>, String> {
        let supported = supported_languages();
        let language = if language.is_empty() {
            NSLocale::preferredLanguages().firstObject().and_then(|wanted| closest(&wanted.to_string(), &supported))
        } else {
            supported.iter().find(|offered| offered.id == language)
        };
        let language = language.ok_or("macOS can’t dictate in this language. Pick another in Settings › General.")?;
        let recognizer = recognizer(&language.id).ok_or_else(|| format!("macOS can’t dictate in {} now. Pick another language in Settings › General.", language.name))?;
        // SAFETY: a plain getter.
        if !unsafe { recognizer.supportsOnDeviceRecognition() } {
            return Err(format!("Add {} in System Settings › Keyboard › Dictation, or pick another language in Vixen’s Settings.", language.name));
        }
        let request = request()?;
        let microphone = Microphone::open(&request, &hear)?;
        let task = recognise(&recognizer, &request, hear.clone());
        Ok(Box::new(AppleListening { microphone: Some(microphone), _recognizer: recognizer, request, task, hear }))
    }
}

/// Every language macOS recognises, by name. Which of them it can do on this Mac shows once picked.
fn supported_languages() -> Vec<DictationLanguage> {
    let english = NSLocale::localeWithLocaleIdentifier(&NSString::from_str("en_US"));
    // SAFETY: takes nothing and returns a set of locales.
    let locales = unsafe { SFSpeechRecognizer::supportedLocales() };
    let mut languages: Vec<_> = locales
        .iter()
        .map(|locale| {
            let id = locale.localeIdentifier();
            let name_of = |id: &str| english.localizedStringForLocaleIdentifier(&NSString::from_str(id)).to_string();
            let id = id.to_string().replace('_', "-");
            DictationLanguage { name: language_name(&id, name_of), id }
        })
        .collect();
    languages.sort_by(|one, other| one.name.cmp(&other.name));
    languages
}

/// What to call the language `id`. `name_of` is macOS's name for one, which is empty for Hindi in
/// Latin letters (`hi-IN-translit`).
fn language_name(id: &str, name_of: impl Fn(&str) -> String) -> String {
    let name = match id.strip_suffix("-translit") {
        Some(spoken) => format!("{}, in Latin letters", name_of(spoken)),
        None => name_of(id),
    };
    if name.is_empty() { id.to_string() } else { name }
}

/// The recogniser for one language, and only that one: macOS may offer the keyboard's instead.
fn recognizer(language: &str) -> Option<Retained<SFSpeechRecognizer>> {
    let locale = NSLocale::localeWithLocaleIdentifier(&NSString::from_str(language));
    // SAFETY: a fresh object and a valid locale; the queue is kept by the recogniser.
    let recognizer = unsafe { SFSpeechRecognizer::initWithLocale(SFSpeechRecognizer::alloc(), &locale) }?;
    let given = unsafe { recognizer.locale() }.localeIdentifier().to_string().replace('_', "-");
    // Its answers come on a queue of their own, not on the main thread.
    unsafe { recognizer.setQueue(&NSOperationQueue::new()) };
    (given == language).then_some(recognizer)
}

/// A request that never leaves this Mac.
fn request() -> Result<Retained<SFSpeechAudioBufferRecognitionRequest>, String> {
    // SAFETY: plain setters on an object nothing else has yet.
    unsafe {
        let request = SFSpeechAudioBufferRecognitionRequest::new();
        request.setRequiresOnDeviceRecognition(true);
        request.setShouldReportPartialResults(true);
        request.setTaskHint(SFSpeechRecognitionTaskHint::Dictation);
        // From macOS 13.
        if request.respondsToSelector(sel!(setAddsPunctuation:)) {
            request.setAddsPunctuation(true);
        }
        if request.requiresOnDeviceRecognition() { Ok(request) } else { Err(STOPPED.into()) }
    }
}

fn recognise(recognizer: &SFSpeechRecognizer, request: &SFSpeechAudioBufferRecognitionRequest, hear: Hear) -> Retained<SFSpeechRecognitionTask> {
    let handler = RcBlock::new(move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
        // SAFETY: macOS passes each as nil or as an object that lives through this call.
        let (result, error) = unsafe { (result.as_ref(), error.as_ref()) };
        if let Some(result) = result {
            hear(Heard::Words(utterance(result)));
        }
        if let Some(error) = error {
            hear(Heard::Ended(why_it_ended(&error.domain().to_string(), error.code())));
        } else if result.is_some_and(|result| unsafe { result.isFinal() }) {
            hear(Heard::Ended(None));
        }
    });
    // SAFETY: the handler only touches what it owns, on whichever thread it's called.
    unsafe { recognizer.recognitionTaskWithRequest_resultHandler(request, &handler) }
}

fn utterance(result: &SFSpeechRecognitionResult) -> Utterance {
    // SAFETY: plain getters on a result macOS doesn't change any more.
    unsafe {
        let best = result.bestTranscription();
        let segments = best.segments();
        Utterance {
            text: best.formattedString().to_string(),
            starts_at: segments.firstObject().map_or(0.0, |segment| segment.timestamp()),
            ends_at: segments.lastObject().map_or(0.0, |segment| segment.timestamp() + segment.duration()),
            complete: result.speechRecognitionMetadata().is_some(),
        }
    }
}

/// What to tell the user about an error recognition ended with: nothing when nobody spoke or it was
/// cancelled.
fn why_it_ended(domain: &str, code: isize) -> Option<String> {
    match (domain, code) {
        // 1110: no speech; 209, 216 and 301: cancelled.
        ("kAFAssistantErrorDomain", 209 | 216 | 1110) | ("kLSRErrorDomain", 301) => None,
        ("kLSRErrorDomain", 201) => Some("Switch on Dictation in System Settings › Keyboard, then try again.".into()),
        _ => {
            // Only the error's number: never what was said.
            eprintln!("Speech recognition stopped: {domain} {code}");
            Some(STOPPED.into())
        }
    }
}

struct AppleListening {
    /// None once it's closed.
    microphone: Option<Microphone>,
    /// Kept while its task runs.
    _recognizer: Retained<SFSpeechRecognizer>,
    request: Retained<SFSpeechAudioBufferRecognitionRequest>,
    task: Retained<SFSpeechRecognitionTask>,
    hear: Hear,
}

impl Listening for AppleListening {
    fn finish(&mut self) {
        self.microphone = None;
        // SAFETY: no sound is added after this: the microphone is closed.
        unsafe { self.request.endAudio() };
    }

    fn resume(&mut self) -> Result<(), String> {
        if self.microphone.as_ref().is_some_and(Microphone::is_on) {
            return Ok(());
        }
        // Closed first, so there's never a second one.
        self.microphone = None;
        self.microphone = Some(Microphone::open(&self.request, &self.hear)?);
        Ok(())
    }
}

impl Drop for AppleListening {
    fn drop(&mut self) {
        self.microphone = None;
        // SAFETY: cancelling a task that's done does nothing.
        unsafe { self.task.cancel() };
    }
}

/// The microphone, on for as long as this lives. Its sound goes straight to the recogniser.
struct Microphone {
    engine: Retained<AVAudioEngine>,
    /// Hears that macOS changed the microphone.
    observer: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

impl Microphone {
    fn open(request: &Retained<SFSpeechAudioBufferRecognitionRequest>, hear: &Hear) -> Result<Self, String> {
        // macOS throws exceptions rather than returning errors for a microphone it can't use.
        objc2::exception::catch(AssertUnwindSafe(|| Self::try_open(request.clone(), hear.clone()))).unwrap_or_else(|_| Err(NO_MICROPHONE.into()))
    }

    fn try_open(request: Retained<SFSpeechAudioBufferRecognitionRequest>, hear: Hear) -> Result<Self, String> {
        let listen = RcBlock::new(move |sound: NonNull<AVAudioPCMBuffer>, _: NonNull<AVAudioTime>| {
            // SAFETY: the sound lives through this call; the request takes it on any thread.
            unsafe { request.appendAudioPCMBuffer(sound.as_ref()) };
        });
        let changed = RcBlock::new(move |_: NonNull<NSNotification>| hear(Heard::MicrophoneChanged));
        // SAFETY: the engine is new and only this thread's; both blocks own what they use and are
        // copied by macOS. The tap has the microphone's own format, as it must.
        unsafe {
            let engine = AVAudioEngine::new();
            let input = engine.inputNode();
            let format = input.outputFormatForBus(0);
            if format.sampleRate() <= 0.0 || format.channelCount() == 0 {
                return Err(NO_MICROPHONE.into());
            }
            input.installTapOnBus_bufferSize_format_block(0, PIECE, Some(&format), RcBlock::as_ptr(&listen));
            let sender: &AnyObject = &engine;
            let observer =
                NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(Some(AVAudioEngineConfigurationChangeNotification), Some(sender), None, &changed);
            // Made before starting, so a failed start is closed by `drop` too.
            let microphone = Self { engine, observer };
            microphone.engine.prepare();
            microphone.engine.startAndReturnError().map_err(|_| "macOS couldn’t open the microphone. Check it in System Settings › Sound.")?;
            Ok(microphone)
        }
    }

    fn is_on(&self) -> bool {
        // SAFETY: a plain getter.
        unsafe { self.engine.isRunning() }
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        let observer: &AnyObject = self.observer.as_ref();
        // SAFETY: the observer is the one added above.
        unsafe {
            NSNotificationCenter::defaultCenter().removeObserver(observer);
            self.engine.stop();
        }
        // Without a microphone left macOS may throw here; the engine is stopped and goes away anyway.
        // SAFETY: removing the tap ends its use of the request.
        let _ = objc2::exception::catch(AssertUnwindSafe(|| unsafe { self.engine.inputNode().removeTapOnBus(0) }));
    }
}

fn ask_for_microphone(answer: Answer) {
    // SAFETY: a constant of the framework.
    let Some(sound) = (unsafe { AVMediaTypeAudio }) else { return answer(Err(NO_MICROPHONE.into())) };
    // SAFETY: asks about a valid kind of media; the block owns what it uses.
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(sound) } {
        AVAuthorizationStatus::Authorized => answer(Ok(())),
        AVAuthorizationStatus::NotDetermined => {
            let answer = once(answer);
            let answered = RcBlock::new(move |allowed: Bool| answer(allowed.as_bool(), MICROPHONE_DENIED));
            unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(sound, &answered) };
        }
        _ => answer(Err(MICROPHONE_DENIED.into())),
    }
}

fn ask_for_speech(answer: Answer) {
    // SAFETY: takes nothing; the block below owns what it uses.
    match unsafe { SFSpeechRecognizer::authorizationStatus() } {
        SFSpeechRecognizerAuthorizationStatus::Authorized => answer(Ok(())),
        SFSpeechRecognizerAuthorizationStatus::NotDetermined => {
            let answer = once(answer);
            let answered = RcBlock::new(move |status| answer(status == SFSpeechRecognizerAuthorizationStatus::Authorized, SPEECH_DENIED));
            unsafe { SFSpeechRecognizer::requestAuthorization(&answered) };
        }
        _ => answer(Err(SPEECH_DENIED.into())),
    }
}

/// `answer` as macOS's blocks need it: they could be called twice, though they aren't.
fn once(answer: Answer) -> impl Fn(bool, &str) + Send + Sync {
    let answer = Mutex::new(Some(answer));
    move |allowed, refusal| {
        let answer = answer.lock().unwrap().take();
        if let Some(answer) = answer {
            answer(if allowed { Ok(()) } else { Err(refusal.into()) });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_and_cancelling_are_not_errors_but_dictation_switched_off_is() {
        assert_eq!(why_it_ended("kAFAssistantErrorDomain", 1110), None);
        assert_eq!(why_it_ended("kLSRErrorDomain", 301), None);
        assert!(why_it_ended("kLSRErrorDomain", 201).unwrap().contains("System Settings › Keyboard"));
        assert_eq!(why_it_ended("NSCocoaErrorDomain", 4).as_deref(), Some(STOPPED));
    }

    #[test]
    fn requests_never_leave_this_mac() {
        // SAFETY: a plain getter.
        assert!(unsafe { request().unwrap().requiresOnDeviceRecognition() });
    }

    #[test]
    fn a_program_without_its_reasons_is_refused_rather_than_ended_by_macos() {
        // The tests' own program has no Info.plist, just as a wrongly built Vixen wouldn't.
        let (send, answers) = std::sync::mpsc::channel();
        AppleSpeech.ask(Box::new(move |answer| send.send(answer).unwrap()));
        assert!(answers.recv().unwrap().is_err());
    }

    #[test]
    fn macos_names_the_languages_it_recognises() {
        let languages = supported_languages();
        let dutch = languages.iter().find(|language| language.id == "nl-NL").expect("macOS recognises Dutch");
        assert_eq!(dutch.name, "Dutch (Netherlands)");
        assert!(languages.iter().all(|language| super::super::is_language(&language.id)), "Settings can save each of them");
        assert!(languages.iter().all(|language| !language.name.is_empty()), "none is an empty row in Settings");
    }

    #[test]
    fn a_language_macos_has_no_name_for_still_gets_one() {
        let name_of = |id: &str| if id == "hi-IN" { "Hindi (India)".to_string() } else { String::new() };
        assert_eq!(language_name("hi-IN", name_of), "Hindi (India)");
        assert_eq!(language_name("hi-IN-translit", name_of), "Hindi (India), in Latin letters");
        assert_eq!(language_name("xx-YY", name_of), "xx-YY");
    }
}
