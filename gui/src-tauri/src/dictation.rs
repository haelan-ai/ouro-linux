// SPDX-License-Identifier: MPL-2.0

//! Dictation: speech to text on this Mac, by macOS's own recognizer, on the
//! device only. The screen records the microphone the person picked and
//! hands its samples here; what is heard comes back as `dictation-heard`
//! events, all of it so far each time, the last marked. No audio leaves
//! this Mac, and the node sees only the text a person sends.

use serde::Serialize;
use tauri::AppHandle;

/// A language the recognizer hears on this Mac without the network.
#[derive(Serialize)]
pub struct Language {
    /// Its locale, such as `en_US`.
    id: String,
    /// Its name in the Mac's own language, such as "English (United States)".
    name: String,
}

/// What one dictation heard so far: all of it, not what was added.
#[derive(Clone, Serialize)]
struct Heard {
    /// The dictation it belongs to, as `dictation_start` numbered it.
    dictation: u64,
    text: String,
    /// The recognizer is done: this is what it heard.
    last: bool,
}

/// Why a dictation stopped short.
#[derive(Clone, Serialize)]
struct Failed {
    dictation: u64,
    reason: String,
}

/// Every language this Mac hears on the device, by name.
#[tauri::command]
pub async fn dictation_languages(app: AppHandle) -> Result<Vec<Language>, String> {
    on_main(&app, mac::languages).await
}

/// Starts hearing `rate` samples a second in `language`, or in the Mac's
/// own language with none; asks the person to allow speech recognition the
/// first time. Returns the dictation's number, which its events carry.
#[tauri::command]
pub async fn dictation_start(app: AppHandle, language: Option<String>, rate: f64) -> Result<u64, String> {
    mac::allowed().await?;
    let handle = app.clone();
    on_main(&app, move || mac::start(handle, language, rate)).await?
}

/// One stretch of the microphone, mono, as numbers between -1 and 1.
#[tauri::command]
pub async fn dictation_hear(app: AppHandle, samples: Vec<f32>) -> Result<(), String> {
    on_main(&app, move || mac::hear(&samples)).await?
}

/// No more audio: the recognizer sends what it heard, marked last.
#[tauri::command]
pub async fn dictation_stop(app: AppHandle) -> Result<(), String> {
    on_main(&app, mac::stop).await
}

/// Runs `work` on the main thread, where the recognizer lives, and waits for it.
async fn on_main<T: Send + 'static>(
    app: &AppHandle,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let (done, answer) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = done.send(work());
    })
    .map_err(|err| err.to_string())?;
    answer
        .await
        .map_err(|_| "the app stopped before dictation answered".to_owned())
}

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::RefCell;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    use block2::RcBlock;
    use objc2::AllocAnyThread;
    use objc2::rc::Retained;
    use objc2_avf_audio::{AVAudioFormat, AVAudioPCMBuffer};
    use objc2_foundation::{NSError, NSLocale, NSString};
    use objc2_speech::{
        SFSpeechAudioBufferRecognitionRequest, SFSpeechRecognitionResult, SFSpeechRecognitionTask,
        SFSpeechRecognizer, SFSpeechRecognizerAuthorizationStatus as Status,
    };
    use tauri::{AppHandle, Emitter};

    use super::{Failed, Heard, Language};

    /// The dictation being heard: kept on the main thread only.
    struct Hearing {
        request: Retained<SFSpeechAudioBufferRecognitionRequest>,
        task: Retained<SFSpeechRecognitionTask>,
        format: Retained<AVAudioFormat>,
        _recognizer: Retained<SFSpeechRecognizer>,
    }

    thread_local! {
        static NOW: RefCell<Option<Hearing>> = const { RefCell::new(None) };
    }

    static COUNT: AtomicU64 = AtomicU64::new(0);

    /// Whether the person allows speech recognition; asks them the first time.
    pub async fn allowed() -> Result<(), String> {
        let status = match unsafe { SFSpeechRecognizer::authorizationStatus() } {
            Status::NotDetermined => ask()
                .await
                .map_err(|_| "macOS didn't answer whether speech recognition is allowed".to_owned())?,
            status => status,
        };
        match status {
            Status::Authorized => Ok(()),
            Status::Denied => Err(
                "Speech recognition is off for this app: System Settings > Privacy & Security > Speech Recognition."
                    .to_owned(),
            ),
            Status::Restricted => Err("Speech recognition is restricted on this Mac.".to_owned()),
            _ => Err("Speech recognition isn't allowed.".to_owned()),
        }
    }

    /// Asks macOS, which asks the person; the block is copied by macOS, so
    /// none is held while waiting.
    fn ask() -> tokio::sync::oneshot::Receiver<Status> {
        let (done, answer) = tokio::sync::oneshot::channel();
        let done = Mutex::new(Some(done));
        let block = RcBlock::new(move |status: Status| {
            if let Some(done) = done.lock().ok().and_then(|mut d| d.take()) {
                let _ = done.send(status);
            }
        });
        unsafe { SFSpeechRecognizer::requestAuthorization(&block) };
        answer
    }

    pub fn languages() -> Vec<Language> {
        let here = NSLocale::currentLocale();
        let mut all: Vec<Language> = unsafe { SFSpeechRecognizer::supportedLocales() }
            .iter()
            .filter_map(|locale| {
                let recognizer = unsafe { SFSpeechRecognizer::initWithLocale(SFSpeechRecognizer::alloc(), &locale) }?;
                if !unsafe { recognizer.supportsOnDeviceRecognition() } {
                    return None;
                }
                let id = locale.localeIdentifier();
                let name = here
                    .localizedStringForLocaleIdentifier(&id)
                    .to_string();
                Some(Language { id: id.to_string(), name })
            })
            .collect();
        all.sort_by(|a, b| a.name.cmp(&b.name));
        all
    }

    pub fn start(app: AppHandle, language: Option<String>, rate: f64) -> Result<u64, String> {
        // One dictation at a time: a new one ends the last.
        if let Some(last) = NOW.with(|now| now.borrow_mut().take()) {
            unsafe { last.task.cancel() };
        }
        let recognizer = match &language {
            Some(id) => {
                let locale = NSLocale::initWithLocaleIdentifier(NSLocale::alloc(), &NSString::from_str(id));
                unsafe { SFSpeechRecognizer::initWithLocale(SFSpeechRecognizer::alloc(), &locale) }
            }
            None => unsafe { SFSpeechRecognizer::init(SFSpeechRecognizer::alloc()) },
        }
        .ok_or("This Mac's speech recognizer doesn't hear that language.")?;
        if !unsafe { recognizer.isAvailable() } {
            return Err("Speech recognition isn't available right now.".to_owned());
        }
        if !unsafe { recognizer.supportsOnDeviceRecognition() } {
            return Err(
                "That language isn't on this Mac for dictation without the network: System Settings > Keyboard > Dictation."
                    .to_owned(),
            );
        }
        let format = unsafe { AVAudioFormat::initStandardFormatWithSampleRate_channels(AVAudioFormat::alloc(), rate, 1) }
            .ok_or("macOS refused the microphone's sample rate.")?;
        let request = unsafe { SFSpeechAudioBufferRecognitionRequest::new() };
        unsafe {
            request.setShouldReportPartialResults(true);
            request.setRequiresOnDeviceRecognition(true);
            request.setAddsPunctuation(true);
        }
        let dictation = COUNT.fetch_add(1, Ordering::Relaxed) + 1;
        let heard = RcBlock::new(move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
            if let Some(result) = unsafe { result.as_ref() } {
                let text = unsafe { result.bestTranscription().formattedString() }.to_string();
                let last = unsafe { result.isFinal() };
                let _ = app.emit("dictation-heard", Heard { dictation, text, last });
            } else if let Some(error) = unsafe { error.as_ref() } {
                let reason = error.localizedDescription().to_string();
                let _ = app.emit("dictation-failed", Failed { dictation, reason });
            }
        });
        let task = unsafe { recognizer.recognitionTaskWithRequest_resultHandler(&request, &heard) };
        NOW.with(|now| {
            *now.borrow_mut() = Some(Hearing { request, task, format, _recognizer: recognizer });
        });
        Ok(dictation)
    }

    pub fn hear(samples: &[f32]) -> Result<(), String> {
        NOW.with(|now| {
            let now = now.borrow();
            let Some(hearing) = now.as_ref() else {
                return Ok(());
            };
            let frames = u32::try_from(samples.len()).map_err(|_| "too many samples at once".to_owned())?;
            let buffer = unsafe {
                AVAudioPCMBuffer::initWithPCMFormat_frameCapacity(AVAudioPCMBuffer::alloc(), &hearing.format, frames)
            }
            .ok_or("macOS couldn't hold the microphone's samples.")?;
            unsafe {
                buffer.setFrameLength(frames);
                // Mono: one channel, its samples one after another.
                let channel = (*buffer.floatChannelData()).as_ptr();
                std::ptr::copy_nonoverlapping(samples.as_ptr(), channel, samples.len());
                hearing.request.appendAudioPCMBuffer(&buffer);
            }
            Ok(())
        })
    }

    pub fn stop() {
        NOW.with(|now| {
            if let Some(hearing) = now.borrow().as_ref() {
                unsafe { hearing.request.endAudio() };
            }
        });
    }
}

#[cfg(not(target_os = "macos"))]
mod mac {
    use super::Language;
    use tauri::AppHandle;

    const ONLY: &str = "Dictation uses macOS's speech recognizer; this isn't a Mac.";

    pub async fn allowed() -> Result<(), String> {
        Err(ONLY.to_owned())
    }
    pub fn languages() -> Vec<Language> {
        Vec::new()
    }
    pub fn start(_: AppHandle, _: Option<String>, _: f64) -> Result<u64, String> {
        Err(ONLY.to_owned())
    }
    pub fn hear(_: &[f32]) -> Result<(), String> {
        Err(ONLY.to_owned())
    }
    pub fn stop() {}
}
