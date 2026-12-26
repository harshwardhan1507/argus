use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windows::Win32::Foundation::{CloseHandle, HANDLE, POINT, PROPERTYKEY};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, STGM_READ,
};
use windows::Win32::System::JobObjects::AssignProcessToJobObject;
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
use windows::core::{GUID, HSTRING};

use crate::app::{self, Settings};
use crate::voice_capture::{
    Endpoint, INITIAL_SILENCE_S, MAX_CAPTURE_S, PASSIVE_CYCLE_S, RATE, RumbleFilter, Vad, speech_like,
};

pub(super) type Pointer = Option<[f64; 2]>;
pub(super) type Reporter<'a> = dyn Fn(Value) + Send + Sync + 'a;
pub(super) type ChunkSink<'a> = dyn FnMut(&[u8]) -> Result<(), String> + 'a;

pub(super) struct Apartment;

pub(super) fn apartment() -> Result<Apartment, String> {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|err| format!("Audio COM initialization failed ({err})"))?;
    Ok(Apartment)
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct Capture(IAudioClient);

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = unsafe { self.0.Stop() };
    }
}

fn device_name(device: &IMMDevice) -> Result<String, windows::core::Error> {
    let name = PROPERTYKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };
    unsafe {
        let mut value = device.OpenPropertyStore(STGM_READ)?.GetValue(&name)?;
        let string = PropVariantToStringAlloc(&value);
        let _ = PropVariantClear(&mut value);
        let string = string?;
        let result = string.to_string();
        CoTaskMemFree(Some(string.0.cast()));
        Ok(result?)
    }
}

pub(super) fn devices(flow: EDataFlow) -> Result<Vec<Value>, windows::core::Error> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _apartment = Apartment;
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let collection = devices.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        let mut inputs = Vec::new();
        for index in 0..collection.GetCount()? {
            let device = collection.Item(index)?;
            let id = device.GetId()?;
            let name = device_name(&device).unwrap_or_else(|_| "Recording device".into());
            let string = id.to_string();
            CoTaskMemFree(Some(id.0.cast()));
            inputs.push(json!({"id": string?, "name": name}));
        }
        Ok(inputs)
    }
}

pub(super) fn pointer() -> Pointer {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }
        .ok()
        .map(|_| [point.x as f64, point.y as f64])
}

pub(super) fn record(
    settings: &Settings,
    automatic: bool,
    background: bool,
    waiting_for_command: bool,
    wake_only: bool,
    finish: Receiver<Pointer>,
    cancel: &AtomicBool,
    report: &Reporter<'_>,
    mut stream: Option<&mut super::streaming::Utterance>,
    mut live_chunks: Option<&mut ChunkSink<'_>>,
) -> Result<Option<(Vec<u8>, Pointer, bool)>, String> {
    let error = |stage| move |err: windows::core::Error| format!("Microphone {stage} failed ({err})");
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(error("COM initialization"))?;
        let _apartment = Apartment;
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(error("enumeration"))?;
        let device = if settings.input_device.is_empty() {
            devices.GetDefaultAudioEndpoint(eCapture, eConsole)
        } else {
            devices.GetDevice(&HSTRING::from(&settings.input_device))
        }
        .map_err(|e| {
            format!("Selected microphone unavailable ({e}). Reconnect it or select a device in Voice Diagnostics.")
        })?;
        let name = device_name(&device).unwrap_or_else(|_| "Windows default recording device".into());
        report(json!({"event":"microphone_detected", "device":name}));
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(error("activation"))?;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                1_000_000,
                0,
                &format,
                None,
            )
            .map_err(error("shared PCM initialization"))?;
        let capture: IAudioCaptureClient = client.GetService().map_err(error("buffer initialization"))?;
        if cancel.load(Ordering::Acquire) {
            return Ok(None);
        }
        client.Start().map_err(error("start"))?;
        let _capture = Capture(client);
        report(json!({"event":"recording_started", "rate":RATE, "channels":1, "format":"PCM16"}));

        let started = Instant::now();
        let mut last_packet = started;
        let mut last_report = started;
        let mut pcm = Vec::new();
        let mut vad = Vad::new(settings.vad_sensitivity, settings.endpoint_ms);
        let mut filter = settings.reduce_rumble.then(RumbleFilter::default);
        let max_bytes = MAX_CAPTURE_S as usize * RATE as usize * 2;
        let mut endpoint = Endpoint::Continue;
        let mut peak = 0.0f64;
        let mut peak_rms = 0.0f64;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Ok(None);
            }
            let release = match finish.recv_timeout(Duration::from_millis(16)) {
                Ok(point) => Some(point),
                Err(RecvTimeoutError::Disconnected) => return Ok(None),
                Err(RecvTimeoutError::Timeout) => None,
            };
            while pcm.len() < max_bytes && capture.GetNextPacketSize().map_err(error("packet delivery"))? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .map_err(error("buffer read"))?;
                let bytes = (frames as usize * 2).min(max_bytes - pcm.len());
                let offset = pcm.len();
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    pcm.resize(offset + bytes, 0);
                } else {
                    pcm.extend_from_slice(std::slice::from_raw_parts(data, bytes));
                }
                capture.ReleaseBuffer(frames).map_err(error("buffer release"))?;
                if bytes == 0 {
                    continue;
                }
                last_packet = Instant::now();
                if offset == 0 {
                    report(json!({"event":"first_audio_frame"}));
                }
                if let Some(filter) = filter.as_mut() {
                    filter.process(&mut pcm[offset..]);
                }
                if let Some(sink) = live_chunks.as_deref_mut() {
                    if cancel.load(Ordering::Acquire) {
                        return Ok(None);
                    }
                    sink(&pcm[offset..])?;
                }
                let mut sum_sq = 0.0;
                for pair in pcm[offset..].chunks_exact(2) {
                    let sample = f64::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0;
                    peak = peak.max(sample.abs());
                    sum_sq += sample * sample;
                }
                let rms = (sum_sq / (bytes / 2) as f64).sqrt();
                let was_heard = vad.heard;
                peak_rms = peak_rms.max(rms);
                if automatic && !wake_only && stream.as_ref().is_some_and(|stream| stream.heard_speech()) {
                    vad.recognizer_heard(peak_rms);
                    // Slowly forget early loud speech so a quieter tail can continue.
                    peak_rms *= 0.94_f64.powf((bytes / 2) as f64 / f64::from(RATE));
                }
                endpoint = vad.observe(rms, (bytes / 2) as u32);
                if let Some(stream) = stream.as_deref_mut() {
                    if wake_only || !background || waiting_for_command || was_heard {
                        stream.push(&pcm[offset..]);
                    } else if vad.heard {
                        // Quiet initial syllables can precede the RMS onset by
                        // several hundred milliseconds on a microphone array.
                        let start = offset.saturating_sub(RATE as usize * 2 * 12 / 10);
                        stream.push(&pcm[start..]);
                    }
                }
                if !was_heard && vad.heard {
                    report(json!({"event":"speech_onset"}));
                }
                if last_report.elapsed() >= Duration::from_millis(90) {
                    report(
                        json!({"event":"audio_level", "frames":pcm.len() / 2, "rms":rms, "peak":peak,
                        "clipping":peak >= 32767.0 / 32768.0, "speech":vad.heard}),
                    );
                    last_report = last_packet;
                }
            }
            let end = if release.is_some() {
                Some("manual")
            } else if automatic
                && !wake_only
                && (endpoint == Endpoint::SpeechEnded
                    || stream.as_ref().is_some_and(|s| s.stable_for(settings.endpoint_ms)))
            {
                Some("end_of_speech")
            } else if pcm.len() >= max_bytes || started.elapsed() >= Duration::from_secs(MAX_CAPTURE_S) {
                Some("capture_limit")
            } else {
                None
            };
            if let Some(reason) = end {
                report(
                    json!({"event":"recording_ended", "reason":reason, "frames":pcm.len() / 2,
                    "peak":peak, "clipping":peak >= 32767.0 / 32768.0, "speech":vad.heard}),
                );
                if reason == "capture_limit" && background {
                    report(json!({"event":"listen_idle"}));
                    return Ok(None);
                }
                if reason == "capture_limit" {
                    return Err("Microphone recording reached the 45-second limit. Try a shorter request.".into());
                }
                let heard = vad.heard && speech_like(&pcm);
                return Ok(Some((pcm, release.unwrap_or_else(pointer), heard)));
            }
            if last_packet.elapsed() >= Duration::from_secs(3) {
                return Err(
                    "Microphone stopped delivering audio frames. Check Windows Sound > Input and reconnect the device."
                        .into(),
                );
            }
            let idle_seconds = if waiting_for_command {
                8
            } else if background {
                PASSIVE_CYCLE_S
            } else {
                INITIAL_SILENCE_S
            };
            if automatic
                && !wake_only
                && started.elapsed() >= Duration::from_secs(idle_seconds)
                && (!vad.heard || stream.as_ref().is_some_and(|s| !s.heard_speech()))
            {
                report(json!({"event":"listen_idle"}));
                return Ok(None);
            }
            if wake_only && started.elapsed() >= Duration::from_secs(PASSIVE_CYCLE_S) {
                report(json!({"event":"listen_idle"}));
                return Ok(None);
            }
        }
    }
}

pub(super) fn speech_worker(
    settings: &Settings,
    action: &str,
    pcm: Vec<u8>,
    cancel: &AtomicBool,
    report: &Reporter<'_>,
) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (python, _) = app::brain_launch(&exe, &settings.model, &|k| std::env::var(k).ok(), &|p| p.exists())
        .ok_or("Speech runtime unavailable. Reinstall Freefall or set FREEFALL_PYTHON.")?;
    let mut command = Command::new(python);
    command
        .args([
            "-I",
            "-B",
            "-m",
            "freefall.audio.windows_voice",
            &settings.stt,
            action,
            &settings.model,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000);
    if action == "ai" {
        if let Some(env) = app::key_env(&settings.model)
            && let Some(key) = super::app::read_key(env)
        {
            command.env(env, key);
        }
    }
    let job = super::app::kill_on_close_job()?;
    let result = command.spawn();
    let mut child = match result {
        Ok(child) => child,
        Err(error) => {
            let _ = unsafe { CloseHandle(job) };
            return Err(format!("Could not start the speech diagnostics worker ({error})"));
        }
    };
    if let Err(error) = unsafe { AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())) } {
        let _ = unsafe { CloseHandle(job) };
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("Could not supervise the speech diagnostics worker ({error})"));
    }
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let status = std::thread::scope(|scope| {
        scope.spawn(move || drop(stdin.write_all(&pcm)));
        scope.spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(event) = serde_json::from_str::<Value>(&line) {
                    report(event);
                }
            }
        });
        let status = loop {
            if cancel.load(Ordering::Acquire) {
                break Ok(None);
            }
            match child.try_wait() {
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                result => break result,
            }
        };
        let _ = unsafe { CloseHandle(job) };
        let _ = child.wait();
        status
    })
    .map_err(|e| format!("Speech diagnostics worker failed ({e})"))?;
    if status.is_some_and(|status| !status.success()) {
        return Err("Speech diagnostics worker exited unexpectedly".into());
    }
    Ok(())
}
