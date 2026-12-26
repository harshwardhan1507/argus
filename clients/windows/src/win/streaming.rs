use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

use serde_json::json;

use super::{sherpa, voice::Reporter};
use crate::voice_capture::RATE;

enum Input {
    Audio(Vec<f32>),
    End,
}

struct Request {
    provider: &'static str,
    audio: Receiver<Input>,
    cancel: Arc<AtomicBool>,
    report: Arc<Reporter<'static>>,
    result: SyncSender<Result<String, String>>,
    stable_frames: Arc<AtomicU64>,
    fast_complete: Arc<AtomicBool>,
}

pub(super) struct StreamWorker(SyncSender<Request>);

pub(super) struct Utterance {
    audio: SyncSender<Input>,
    result: Receiver<Result<String, String>>,
    overrun: bool,
    stable_frames: Arc<AtomicU64>,
    fast_complete: Arc<AtomicBool>,
}

impl StreamWorker {
    pub(super) fn new(warm: Option<&'static str>) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Request>(1);
        std::thread::spawn(move || {
            let root = sherpa::root();
            let load = |provider| {
                let start = Instant::now();
                let model = sherpa::Recognizer::load(root.as_deref().ok_or("Local AppData is unavailable")?, provider)?;
                Ok::<_, String>((provider, model, start.elapsed().as_millis() as u64))
            };
            let load_preferred = |provider| match load(provider) {
                Err(_) if provider == sherpa::NEMOTRON => load(sherpa::ZIPFORMER),
                result => result,
            };
            let mut model = warm.and_then(|provider| load_preferred(provider).ok().map(|engine| (provider, engine)));
            let mut wake = None;
            while let Ok(request) = rx.recv() {
                if request.cancel.load(Ordering::Acquire) {
                    continue;
                }
                let outcome = (|| {
                    if request.provider == sherpa::WAKE {
                        if wake.is_none() {
                            wake = Some(sherpa::WakeModel::load(
                                root.as_deref().ok_or("Local AppData is unavailable")?,
                            )?);
                        }
                        (request.report)(json!({"event":"wake_ready"}));
                        return detect_wake(wake.as_ref().unwrap(), &request);
                    }
                    if model
                        .as_ref()
                        .is_some_and(|(provider, _)| *provider != request.provider)
                    {
                        drop(model.take());
                    }
                    if model.is_none() {
                        model = Some((request.provider, load_preferred(request.provider)?));
                    }
                    let (_, (provider, recognizer, init_ms)) = model.as_mut().unwrap();
                    if *provider != request.provider {
                        (request.report)(json!({"event":"recognition_failed","provider":request.provider,
                            "message":"Nemotron unavailable. Using local Zipformer."}));
                    }
                    (request.report)(json!({
                        "event":"recognition_ready", "provider":provider,
                        "stt_init_ms":std::mem::take(init_ms)
                    }));
                    recognize(recognizer, &request)
                })();
                let _ = request.result.send(outcome);
            }
        });
        Self(tx)
    }

    pub(super) fn begin(
        &self,
        provider: &'static str,
        cancel: Arc<AtomicBool>,
        report: Arc<Reporter<'static>>,
    ) -> Result<Utterance, String> {
        // Approximately two seconds of WASAPI packets. Overflow invalidates this
        // stream. Capture continues so the offline fallback has complete PCM.
        let (audio, input) = mpsc::sync_channel(192);
        let (outcome, result) = mpsc::sync_channel(1);
        let stable_frames = Arc::new(AtomicU64::new(0));
        let fast_complete = Arc::new(AtomicBool::new(false));
        self.0
            .try_send(Request {
                provider,
                audio: input,
                cancel,
                report,
                result: outcome,
                stable_frames: stable_frames.clone(),
                fast_complete: fast_complete.clone(),
            })
            .map_err(|_| "Streaming recognizer is busy or unavailable")?;
        Ok(Utterance {
            audio,
            result,
            overrun: false,
            stable_frames,
            fast_complete,
        })
    }
}

impl Clone for StreamWorker {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl Utterance {
    pub(super) fn heard_speech(&self) -> bool {
        self.stable_frames.load(Ordering::Acquire) != 0
    }

    /// Some microphone drivers raise the gain as soon as speech stops.
    /// Count stable *decoded* audio rather than wall time: a slow decoder,
    /// a blocked microphone or a queued packet cannot fake an endpoint.
    /// Closed local commands endpoint quickly (~320 ms), while open-ended
    /// dictation or search queries wait for the full configured endpoint.
    pub(super) fn stable_for(&self, endpoint_ms: u32) -> bool {
        let min_ms = if self.fast_complete.load(Ordering::Acquire) {
            endpoint_ms.min(320)
        } else {
            endpoint_ms.max(600)
        };
        self.stable_frames.load(Ordering::Acquire).saturating_sub(1)
            >= u64::from(min_ms) * u64::from(RATE) / 1000
    }

    pub(super) fn push(&mut self, pcm: &[u8]) {
        if self.overrun {
            return;
        }
        let mut samples = Vec::with_capacity(pcm.len() / 2);
        for pair in pcm.chunks_exact(2) {
            samples.push(f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0);
        }
        // Never wait for the inference thread from the microphone thread.
        if let Err(error) = self.audio.try_send(Input::Audio(samples)) {
            self.overrun = matches!(error, mpsc::TrySendError::Full(_));
        }
    }

    pub(super) fn finish(self, cancel: &AtomicBool) -> Result<String, String> {
        if self.overrun {
            return Err("Streaming recognizer fell behind microphone capture".into());
        }
        if let Err(mpsc::TrySendError::Full(_)) = self.audio.try_send(Input::End) {
            return Err("Streaming recognizer queue was full at the end of speech".into());
        }
        drop(self.audio);
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err("Recognition cancelled".into());
            }
            match self.result.recv_timeout(Duration::from_millis(25)) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Disconnected) => return Err("Streaming recognizer stopped".into()),
                Err(RecvTimeoutError::Timeout) if Instant::now() >= deadline => {
                    return Err("Streaming recognizer did not finish in four seconds".into());
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

fn recognize(model: &sherpa::Recognizer, request: &Request) -> Result<String, String> {
    let mut stream = model.stream()?;
    let started = Instant::now();
    let mut partial = String::new();
    let mut last_change = 0u64;
    let mut decoded = 0u64;
    let mut next_partial = 0u64;
    while !request.cancel.load(Ordering::Acquire) {
        match request.audio.recv_timeout(Duration::from_millis(50)) {
            Ok(Input::Audio(samples)) => {
                stream.accept(&samples, RATE);
                decoded += samples.len() as u64;
                if decoded >= next_partial {
                    let text = stream.text();
                    if text != partial {
                        last_change = decoded;
                        request
                            .fast_complete
                            .store(crate::jarvis::is_fast_complete_partial(&text), Ordering::Release);
                    }
                    if !text.is_empty() && text != partial {
                        let mut event = json!({"event":"partial_transcript","text":text});
                        if partial.is_empty() {
                            event["first_partial_ms"] = json!(started.elapsed().as_millis() as u64);
                        }
                        (request.report)(event);
                    }
                    partial = text;
                    next_partial = decoded + u64::from(RATE) / 12;
                }
                let stable = if partial.is_empty() {
                    0
                } else {
                    1 + decoded - last_change
                };
                request.stable_frames.store(stable, Ordering::Release);
            }
            Ok(Input::End) => return Ok(stream.finish()),
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    Err("Recognition cancelled".into())
}

fn detect_wake(model: &sherpa::WakeModel, request: &Request) -> Result<String, String> {
    let mut stream = model.stream()?;
    while !request.cancel.load(Ordering::Acquire) {
        match request.audio.recv_timeout(Duration::from_millis(50)) {
            Ok(Input::Audio(samples)) => {
                if stream.accept(&samples) {
                    (request.report)(json!({"event":"wake_detected"}));
                    return Ok("Argus wake up".into());
                }
            }
            Ok(Input::End) => {
                let detected = stream.accept(&[0.0; 9600]);
                return Ok(if detected {
                    "Argus wake up".into()
                } else {
                    String::new()
                });
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    Err("Wake detection cancelled".into())
}
