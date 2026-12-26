use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError, mpsc};
use std::time::{Duration, Instant};

use serde_json::json;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::Speech::{
    ISpVoice, SPF_ASYNC, SPF_IS_NOT_XML, SPF_PURGEBEFORESPEAK, SPRS_DONE, SPVOICESTATUS, SpVoice,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::{HSTRING, PCWSTR};

use super::{sherpa, voice};
use crate::app::Settings;

pub(super) const TEST_PHRASE: &str = "Good evening. Your assistant is ready.";

pub(super) struct Speech {
    pub settings: Settings,
    pub text: String,
    pub cancel: Arc<AtomicBool>,
    pub playback: Arc<Mutex<()>>,
    pub report: Arc<voice::Reporter<'static>>,
}

type AudioSegment = (u32, Vec<f32>);
const LIVE_RATE: u32 = 24_000;
const LIVE_SEGMENT_SAMPLES: usize = LIVE_RATE as usize / 10;
const LIVE_QUEUE_SEGMENTS: usize = 16;

/// The active Live response. Each request owns its own channel and Stop
/// signal, while both audio modes reuse the same WASAPI output and lock.
pub(super) struct LivePlayback {
    settings: Settings,
    cancel: Arc<AtomicBool>,
    playback: Arc<Mutex<()>>,
    report: Arc<voice::Reporter<'static>>,
    response: Option<(mpsc::SyncSender<AudioSegment>, Arc<AtomicBool>)>,
}

impl LivePlayback {
    pub(super) fn new(
        settings: Settings,
        cancel: Arc<AtomicBool>,
        playback: Arc<Mutex<()>>,
        report: Arc<voice::Reporter<'static>>,
    ) -> Self {
        Self {
            settings,
            cancel,
            playback,
            report,
            response: None,
        }
    }

    pub(super) fn push(&mut self, pcm: &[u8]) -> Result<(), String> {
        if self.cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        if pcm.is_empty() || pcm.len() % 2 != 0 {
            return Err("Live playback needs whole PCM16 samples".into());
        }
        if self.response.is_none() {
            let (tx, rx) = mpsc::sync_channel(LIVE_QUEUE_SEGMENTS);
            let interrupt = Arc::new(AtomicBool::new(false));
            self.response = Some((tx, Arc::clone(&interrupt)));
            let (settings, cancel, playback, report) = (
                self.settings.clone(),
                Arc::clone(&self.cancel),
                Arc::clone(&self.playback),
                Arc::clone(&self.report),
            );
            std::thread::spawn(move || {
                let request = PlaybackRequest {
                    settings: &settings,
                    cancel: &cancel,
                    interrupt: Some(&interrupt),
                    playback: &playback,
                    report: &*report,
                    provider: "gemini-live",
                };
                let result = play(rx, &request, Instant::now());
                if !request.cancelled() {
                    match result {
                        Ok(()) => report(json!({"event": "playback_finished"})),
                        Err(message) => report(json!({"event": "tts_error", "message": message})),
                    }
                }
            });
        }
        let (tx, _) = self.response.as_ref().expect("Live playback channel");
        for bytes in pcm.chunks(LIVE_SEGMENT_SAMPLES * 2) {
            let samples = bytes
                .chunks_exact(2)
                .map(|sample| f32::from(i16::from_le_bytes([sample[0], sample[1]])) / 32768.0)
                .collect();
            if tx.try_send((LIVE_RATE, samples)).is_err() {
                self.interrupt();
                return Err("Live playback could not keep up with the response".into());
            }
        }
        Ok(())
    }

    /// A provider interruption discards only this response; the next Live
    /// response can use a fresh channel with the same request Stop signal.
    pub(super) fn interrupt(&mut self) {
        if let Some((_, flag)) = self.response.take() {
            flag.store(true, Ordering::Release);
        }
    }
}

struct PlaybackRequest<'a> {
    settings: &'a Settings,
    cancel: &'a AtomicBool,
    interrupt: Option<&'a AtomicBool>,
    playback: &'a Mutex<()>,
    report: &'a voice::Reporter<'a>,
    provider: &'static str,
}

impl PlaybackRequest<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire) || self.interrupt.is_some_and(|flag| flag.load(Ordering::Acquire))
    }
}

struct PlaybackLease<'a> {
    _guard: MutexGuard<'a, ()>,
}

impl Drop for PlaybackLease<'_> {
    fn drop(&mut self) {
        // Keep capture closed while the output buffer and the room tail settle.
        std::thread::sleep(Duration::from_millis(180));
    }
}

fn acquire(playback: &Mutex<()>, cancelled: impl Fn() -> bool) -> Result<Option<PlaybackLease<'_>>, String> {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !cancelled() {
        match playback.try_lock() {
            Ok(guard) => return Ok(Some(PlaybackLease { _guard: guard })),
            Err(TryLockError::Poisoned(_)) => return Err("Audio coordinator stopped".into()),
            Err(TryLockError::WouldBlock) if Instant::now() >= deadline => {
                return Err("An active microphone session prevented speech playback".into());
            }
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    Ok(None)
}

struct Output(IAudioClient);

impl Drop for Output {
    fn drop(&mut self) {
        let _ = unsafe { self.0.Stop() };
        let _ = unsafe { self.0.Reset() };
    }
}

fn play(segments: mpsc::Receiver<AudioSegment>, request: &PlaybackRequest<'_>, start: Instant) -> Result<(), String> {
    let _apartment = voice::apartment()?;
    let error = |err| format!("Windows speaker playback failed ({err})");
    let mut lease = None;
    let mut stream = None;
    let mut first = true;
    while !request.cancelled() {
        let (rate, samples) = match segments.recv_timeout(Duration::from_millis(15)) {
            Ok(segment) => segment,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
        };
        if request.cancelled() {
            return Ok(());
        }
        unsafe {
            if stream.is_none() {
                lease = acquire(request.playback, || request.cancelled())?;
                if lease.is_none() || request.cancelled() {
                    return Ok(());
                }
                let devices: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(error)?;
                let device = if request.settings.output_device.is_empty() {
                    devices.GetDefaultAudioEndpoint(eRender, eConsole)
                } else {
                    devices.GetDevice(&HSTRING::from(&request.settings.output_device))
                }
                .map_err(error)?;
                let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(error)?;
                let format = WAVEFORMATEX {
                    wFormatTag: WAVE_FORMAT_PCM as u16,
                    nChannels: 1,
                    nSamplesPerSec: rate,
                    nAvgBytesPerSec: rate * 2,
                    nBlockAlign: 2,
                    wBitsPerSample: 16,
                    cbSize: 0,
                };
                client
                    .Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                        600_000,
                        0,
                        &format,
                        None,
                    )
                    .map_err(error)?;
                let buffer: IAudioRenderClient = client.GetService().map_err(error)?;
                let capacity = client.GetBufferSize().map_err(error)?;
                client.Start().map_err(error)?;
                stream = Some((Output(client), buffer, capacity, rate));
            }
            let (client, buffer, capacity, stream_rate) = stream.as_ref().unwrap();
            if rate != *stream_rate {
                return Err("Speech sample rate changed during playback".into());
            }
            let gain = (f32::from(request.settings.tts_volume) / 100.0) * 1.85;
            let mut written = 0;
            let mut last_write = Instant::now();
            while written < samples.len() && !request.cancelled() {
                let free = capacity.saturating_sub(client.0.GetCurrentPadding().map_err(error)?);
                let frames = (free as usize).min(samples.len() - written);
                if frames == 0 {
                    if last_write.elapsed() > Duration::from_secs(2) {
                        return Err("Speaker stopped accepting samples".into());
                    }
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                let dst = buffer.GetBuffer(frames as u32).map_err(error)?;
                for (i, sample) in samples[written..written + frames].iter().enumerate() {
                    let scaled = (sample * gain * 32767.0).clamp(-32768.0, 32767.0) as i16;
                    ptr_write(dst, i, scaled);
                }
                buffer.ReleaseBuffer(frames as u32, 0).map_err(error)?;
                written += frames;
                last_write = Instant::now();
                if first {
                    first = false;
                    (request.report)(json!({
                        "event":"playback_started","tts_provider":request.provider,
                        "first_audio_ms":start.elapsed().as_millis() as u64,
                    }));
                }
            }
        }
    }
    if let Some((client, _, _, _)) = stream.as_ref() {
        let started = Instant::now();
        while !request.cancelled() && unsafe { client.0.GetCurrentPadding().map_err(error)? } != 0 {
            if started.elapsed() >= Duration::from_secs(2) {
                return Err("Speaker did not finish playing buffered audio".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        // Let the audio hardware drain the final syllable before stopping the stream.
        if !request.cancelled() {
            std::thread::sleep(Duration::from_millis(120));
        }
    }
    drop(stream);
    drop(lease);
    Ok(())
}

unsafe fn ptr_write(dst: *mut u8, index: usize, sample: i16) {
    unsafe { dst.cast::<i16>().add(index).write_unaligned(sample.to_le()) };
}

// Bound a single inference even when a reply has no punctuation.
fn segments(text: &str) -> impl Iterator<Item = &str> {
    let mut remaining = text.trim();
    std::iter::from_fn(move || {
        if remaining.is_empty() {
            return None;
        }
        let mut end = remaining.len();
        let mut space = None;
        for (i, ch) in remaining.char_indices() {
            if ch.is_whitespace() {
                space = Some(i);
            }
            if matches!(ch, '.' | '!' | '?' | '\n')
                && remaining[i + ch.len_utf8()..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace)
            {
                end = i + ch.len_utf8();
                break;
            }
            if i >= 180 {
                end = space.filter(|&s| s > 40).unwrap_or(i);
                break;
            }
        }
        let (head, tail) = remaining.split_at(end);
        remaining = tail.trim_start();
        Some(head.trim())
    })
}

fn number_to_words(n: u64) -> String {
    const ONES: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: [&str; 10] = [
        "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    match n {
        0..=19 => ONES[n as usize].to_string(),
        20..=99 => {
            let t = TENS[(n / 10) as usize];
            let r = n % 10;
            if r == 0 {
                t.to_string()
            } else {
                format!("{t} {}", ONES[r as usize])
            }
        }
        100..=999 => {
            let h = ONES[(n / 100) as usize];
            let r = n % 100;
            if r == 0 {
                format!("{h} hundred")
            } else {
                format!("{h} hundred {}", number_to_words(r))
            }
        }
        _ => {
            let (scale, name) = [
                (1_000_000_000_000_000_000, "quintillion"),
                (1_000_000_000_000_000, "quadrillion"),
                (1_000_000_000_000, "trillion"),
                (1_000_000_000, "billion"),
                (1_000_000, "million"),
                (1_000, "thousand"),
            ]
            .into_iter()
            .find(|(scale, _)| n >= *scale)
            .unwrap();
            let whole = number_to_words(n / scale);
            if n.is_multiple_of(scale) {
                format!("{whole} {name}")
            } else {
                format!("{whole} {name} {}", number_to_words(n % scale))
            }
        }
    }
}

/// Spell out signs and decimal digits before segmenting sentences. A full
/// stop after an integer is still punctuation. Keep leading zeros audible.
fn spell_numbers_for_tts(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if matches!(ch, '-' | '−')
            && chars.peek().is_some_and(char::is_ascii_digit)
            && (out.is_empty() || out.ends_with([' ', '(', '\n']))
        {
            out.push_str("minus ");
            continue;
        }
        if !ch.is_ascii_digit() {
            out.push(ch);
            continue;
        }
        let mut digits = ch.to_string();
        while let Some(n) = chars.next_if(char::is_ascii_digit) {
            digits.push(n);
        }
        if let Ok(n) = digits.parse::<u64>()
            && (!digits.starts_with('0') || digits.len() == 1)
        {
            out.push_str(&number_to_words(n));
        } else {
            out.push_str(
                &digits
                    .bytes()
                    .map(|b| number_to_words((b - b'0') as u64))
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        }
        if chars.peek() == Some(&'.') && chars.clone().nth(1).is_some_and(|c| c.is_ascii_digit()) {
            chars.next();
            out.push_str(" point");
            while let Some(digit) = chars.next_if(char::is_ascii_digit) {
                out.push(' ');
                out.push_str(&number_to_words(digit as u64 - '0' as u64));
            }
        }
        if chars.next_if_eq(&'%').is_some() {
            out.push_str(" percent");
        }
    }
    out
}

#[test]
fn kokoro_numbers_keep_their_sign_point_and_sentence_boundary() {
    assert_eq!(spell_numbers_for_tts("4. 64."), "four. sixty four.");
    assert_eq!(
        spell_numbers_for_tts("Answer: -2.05."),
        "Answer: minus two point zero five."
    );
    assert_eq!(
        spell_numbers_for_tts("12500 and 0.3%"),
        "twelve thousand five hundred and zero point three percent"
    );
    assert_eq!(spell_numbers_for_tts("007"), "zero zero seven");
}

fn kokoro(model: &sherpa::Synthesizer, request: &Speech, start: Instant) -> Result<(), String> {
    let sid = if request.settings.tts_voice == "bm_lewis" {
        27
    } else {
        26
    };
    let speed = f32::from(request.settings.tts_speed) / 100.0;
    let spoken_text = spell_numbers_for_tts(&request.text);
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel(1);
        let playback_request = PlaybackRequest {
            settings: &request.settings,
            cancel: &request.cancel,
            interrupt: None,
            playback: &request.playback,
            report: &*request.report,
            provider: "kokoro",
        };
        let playback = scope.spawn(move || play(rx, &playback_request, start));
        let synthesis = (|| {
            for sentence in segments(&spoken_text).take(64) {
                if request.cancel.load(Ordering::Acquire) {
                    break;
                }
                let audio = model.generate(sentence, sid, speed)?;
                if request.cancel.load(Ordering::Acquire) || tx.send(audio).is_err() {
                    break;
                }
            }
            Ok::<_, String>(())
        })();
        drop(tx);
        playback.join().map_err(|_| "Audio playback worker stopped")??;
        synthesis
    })
}

fn windows_voice(voice: &ISpVoice, request: &Speech, start: Instant) -> Result<(), String> {
    let Some(_lease) = acquire(&request.playback, || request.cancel.load(Ordering::Acquire))? else {
        return Ok(());
    };
    let error = |err| format!("Windows text-to-speech failed ({err})");
    let result = unsafe {
        voice.SetVolume(request.settings.tts_volume).map_err(error)?;
        voice
            .SetRate(((i32::from(request.settings.tts_speed) - 100) / 10).clamp(-10, 10))
            .map_err(error)?;
        voice.Speak(
            &HSTRING::from(&request.text),
            (SPF_ASYNC.0 | SPF_IS_NOT_XML.0) as u32,
            None,
        )
    };
    result.map_err(|err| format!("Windows text-to-speech failed ({err})"))?;
    (request.report)(
        json!({"event":"playback_started","tts_provider":"windows","sapi_submit_ms":start.elapsed().as_millis() as u64}),
    );
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if request.cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
            unsafe { voice.Speak(PCWSTR::null(), (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0) as u32, None) }
                .map_err(|err| format!("Windows speech cancellation failed ({err})"))?;
            return if request.cancel.load(Ordering::Acquire) {
                Ok(())
            } else {
                Err("Windows speech playback timed out".into())
            };
        }
        let mut status = SPVOICESTATUS::default();
        unsafe { voice.GetStatus(&mut status, std::ptr::null_mut()) }.map_err(error)?;
        if status.dwRunningState == SPRS_DONE.0 as u32 {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

pub(super) fn run(rx: mpsc::Receiver<Speech>, warm: bool) {
    let _apartment = voice::apartment();
    let sapi = unsafe { CoCreateInstance::<_, ISpVoice>(&SpVoice, None, CLSCTX_ALL) };
    let root = sherpa::root();
    let load = || sherpa::Synthesizer::load(root.as_deref().ok_or("Local AppData is unavailable")?);
    let warm_start = Instant::now();
    let mut model = if warm { load().ok() } else { None };
    let mut init_ms = model.as_ref().map(|_| warm_start.elapsed().as_millis() as u64);
    while let Ok(request) = rx.recv() {
        if request.cancel.load(Ordering::Acquire) || request.text.trim().is_empty() {
            continue;
        }
        let start = Instant::now();
        if request.settings.tts_engine != "windows" && model.is_none() {
            match load() {
                Ok(loaded) => {
                    init_ms = Some(start.elapsed().as_millis() as u64);
                    model = Some(loaded);
                }
                Err(message) => (request.report)(json!({"event":"tts_fallback","message":message})),
            }
        }
        let native = model.as_ref().filter(|_| request.settings.tts_engine != "windows");
        let result = if let Some(model) = native {
            (request.report)(
                json!({"event":"tts_ready","tts_provider":"kokoro","tts_init_ms":init_ms.take().unwrap_or(0)}),
            );
            kokoro(model, &request, start)
        } else {
            sapi.as_ref()
                .map_err(|err| format!("Windows voice unavailable ({err})"))
                .and_then(|sapi| windows_voice(sapi, &request, start))
        };
        if !request.cancel.load(Ordering::Acquire) {
            if let Err(message) = result {
                (request.report)(json!({"event":"tts_error","message":message}));
            } else {
                (request.report)(json!({"event":"playback_finished"}));
            }
        }
    }
}
