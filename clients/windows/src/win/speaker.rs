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

struct PlaybackLease<'a> {
    _guard: MutexGuard<'a, ()>,
}

impl Drop for PlaybackLease<'_> {
    fn drop(&mut self) {
        // Keep capture closed while the output buffer and the room tail settle.
        std::thread::sleep(Duration::from_millis(180));
    }
}

fn acquire(request: &Speech) -> Result<Option<PlaybackLease<'_>>, String> {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !request.cancel.load(Ordering::Acquire) {
        match request.playback.try_lock() {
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

fn play(segments: mpsc::Receiver<(u32, Vec<f32>)>, request: &Speech, start: Instant) -> Result<(), String> {
    let _apartment = voice::apartment()?;
    let error = |err| format!("Windows speaker playback failed ({err})");
    let mut lease = None;
    let mut stream = None;
    let mut first = true;
    while !request.cancel.load(Ordering::Acquire) {
        let (rate, samples) = match segments.recv_timeout(Duration::from_millis(15)) {
            Ok(segment) => segment,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
        };
        if request.cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        unsafe {
            if stream.is_none() {
                lease = acquire(request)?;
                if lease.is_none() || request.cancel.load(Ordering::Acquire) {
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
            let gain = f32::from(request.settings.tts_volume) / 100.0;
            let mut written = 0;
            let mut last_write = Instant::now();
            while written < samples.len() && !request.cancel.load(Ordering::Acquire) {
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
                        "event":"playback_started","tts_provider":"kokoro",
                        "first_audio_ms":start.elapsed().as_millis() as u64,
                    }));
                }
            }
        }
    }
    if let Some((client, _, _, _)) = stream.as_ref() {
        let started = Instant::now();
        while !request.cancel.load(Ordering::Acquire) && unsafe { client.0.GetCurrentPadding().map_err(error)? } != 0 {
            if started.elapsed() >= Duration::from_secs(2) {
                return Err("Speaker did not finish playing buffered audio".into());
            }
            std::thread::sleep(Duration::from_millis(5));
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

fn kokoro(model: &sherpa::Synthesizer, request: &Speech, start: Instant) -> Result<(), String> {
    let sid = if request.settings.tts_voice == "bm_lewis" {
        27
    } else {
        26
    };
    let speed = f32::from(request.settings.tts_speed) / 100.0;
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel(1);
        let playback = scope.spawn(move || play(rx, request, start));
        let synthesis = (|| {
            for sentence in segments(&request.text).take(64) {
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
    let Some(_lease) = acquire(request)? else {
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
