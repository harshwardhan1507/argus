use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
    decoded_speech: Arc<AtomicBool>,
}

pub(super) struct StreamWorker(SyncSender<Request>);

pub(super) struct Utterance {
    audio: SyncSender<Input>,
    result: Receiver<Result<String, String>>,
    overrun: bool,
    decoded_speech: Arc<AtomicBool>,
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
            let mut model = warm.and_then(|provider| load(provider).ok());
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
                        .is_some_and(|(provider, _, _)| *provider != request.provider)
                    {
                        drop(model.take());
                    }
                    if model.is_none() {
                        model = Some(load(request.provider)?);
                    }
                    let (provider, recognizer, init_ms) = model.as_mut().unwrap();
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
        let decoded_speech = Arc::new(AtomicBool::new(false));
        self.0
            .try_send(Request {
                provider,
                audio: input,
                cancel,
                report,
                result: outcome,
                decoded_speech: decoded_speech.clone(),
            })
            .map_err(|_| "Streaming recognizer is busy or unavailable")?;
        Ok(Utterance {
            audio,
            result,
            overrun: false,
            decoded_speech,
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
        self.decoded_speech.load(Ordering::Acquire)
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
    let mut next_partial = started;
    while !request.cancel.load(Ordering::Acquire) {
        match request.audio.recv_timeout(Duration::from_millis(50)) {
            Ok(Input::Audio(samples)) => {
                stream.accept(&samples, RATE);
                if Instant::now() >= next_partial {
                    let text = stream.text();
                    if !text.is_empty() && text != partial {
                        let mut event = json!({"event":"partial_transcript","text":text});
                        if partial.is_empty() {
                            event["first_partial_ms"] = json!(started.elapsed().as_millis() as u64);
                        }
                        request.decoded_speech.store(true, Ordering::Release);
                        (request.report)(event);
                        partial = text;
                    }
                    next_partial = Instant::now() + Duration::from_millis(120);
                }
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
                    return Ok("Hey JARVIS".into());
                }
            }
            Ok(Input::End) => {
                let detected = stream.accept(&[0.0; 9600]);
                return Ok(if detected { "Hey JARVIS".into() } else { String::new() });
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    Err("Wake detection cancelled".into())
}
