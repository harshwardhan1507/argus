//! One opt-in Gemini Live voice turn. The transport carries audio only.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use freefall_client_core::protocol::{BrainEvent, Speaker};
use freefall_client_core::session::Client;
use freefall_client_core::transport::WsTransport;
use serde_json::json;

use crate::app::Settings;
use crate::win::{speaker, voice};

enum CaptureEvent {
    Audio(Vec<u8>),
    End(Result<bool, String>),
}

pub(super) fn run(
    client: &mut Client<WsTransport>,
    settings: &Settings,
    cancel: Arc<AtomicBool>,
    playback: Arc<Mutex<()>>,
    report: Arc<voice::Reporter<'static>>,
) -> Result<(), String> {
    client.start_live(&settings.live_model, settings.speak)?;
    let connect_at = Instant::now();
    loop {
        if client.poll_user().is_err() || client.stopped() || cancel.load(Ordering::Acquire) {
            return Err("Live voice interrupted".into());
        }
        if connect_at.elapsed() >= Duration::from_secs(20) {
            return Err("Gemini Live did not start within 20 seconds".into());
        }
        match client.pump(Duration::from_millis(40))? {
            Some(BrainEvent::LiveState(state)) if state.on => {
                if state.audio_rate != Some(crate::voice_capture::RATE)
                    || state.provider.as_deref() != Some(settings.live_model.as_str())
                {
                    return Err("Live provider or audio rate did not match the approved configuration".into());
                }
                break;
            }
            Some(BrainEvent::LiveState(state)) => {
                return Err(state.error.unwrap_or_else(|| "Gemini Live stopped".into()));
            }
            Some(BrainEvent::Error(e)) => return Err(e.message),
            _ => {}
        }
    }

    report(json!({"event":"live_ready"}));
    let capture_stop = Arc::new(AtomicBool::new(false));
    let (send, capture) = mpsc::sync_channel(32);
    let mut speaker = speaker::LivePlayback::new(settings.clone(), cancel.clone(), playback.clone(), report.clone());
    let capture_thread = std::thread::spawn({
        let settings = settings.clone();
        let cancel = capture_stop.clone();
        let report = report.clone();
        move || {
            let result = (|| {
                let start = Instant::now();
                let _guard = loop {
                    if cancel.load(Ordering::Acquire) {
                        return Ok(false);
                    }
                    if let Ok(guard) = playback.try_lock() {
                        break guard;
                    }
                    if start.elapsed() >= Duration::from_secs(3) {
                        return Err("Speaker was busy; Live microphone was not started".into());
                    }
                    std::thread::sleep(Duration::from_millis(10));
                };
                let (_finish, release) = mpsc::channel();
                let mut sink = |pcm: &[u8]| {
                    send.try_send(CaptureEvent::Audio(pcm.to_vec()))
                        .map_err(|_| "Gemini Live could not keep up with the microphone stream".to_string())
                };
                voice::record(
                    &settings,
                    true,
                    false,
                    false,
                    false,
                    release,
                    &cancel,
                    &*report,
                    None,
                    Some(&mut sink),
                )
                .map(|capture| capture.is_some_and(|(_, _, heard)| heard))
            })();
            let _ = send.send(CaptureEvent::End(result));
        }
    });

    let result = (|| {
        let started = Instant::now();
        let mut response_wait = None;
        let mut responding = false;
        while !cancel.load(Ordering::Acquire) && !client.stopped() {
            client.poll_user()?;
            if client.stopped() {
                break;
            }
            for _ in 0..8 {
                match capture.try_recv() {
                    Ok(CaptureEvent::Audio(pcm)) if !responding => client.send_live_audio(&pcm)?,
                    Ok(CaptureEvent::End(result)) if !responding => {
                        if !result? {
                            return Err("No speech detected for Gemini Live".into());
                        }
                        // A short tail lets server VAD close the utterance even
                        // when local endpointing ended first.
                        let silence = [0u8; 4800];
                        for _ in 0..10 {
                            client.send_live_audio(&silence)?;
                        }
                        response_wait = Some(Instant::now());
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            let event = client.pump(Duration::from_millis(20))?;
            if let Some(pcm) = client.take_live_voice() {
                responding = true;
                capture_stop.store(true, Ordering::Release);
                speaker.push(&pcm)?;
            }
            match event {
                Some(BrainEvent::LiveActivity(activity)) if activity.who == Speaker::Agent => {
                    if activity.interrupted == Some(true) {
                        speaker.interrupt();
                        return Err("Gemini Live response was interrupted".into());
                    }
                    if activity.active {
                        responding = true;
                        capture_stop.store(true, Ordering::Release);
                    } else {
                        return Ok(());
                    }
                }
                Some(BrainEvent::LiveTranscript(transcript)) if transcript.is_final == Some(true) => {
                    let name = if transcript.role == Speaker::User {
                        "live_transcript"
                    } else {
                        "live_reply"
                    };
                    report(json!({"event": name, "text": transcript.text}));
                }
                Some(BrainEvent::LiveState(state)) if !state.on => {
                    return Err(state.error.unwrap_or_else(|| "Gemini Live disconnected".into()));
                }
                Some(BrainEvent::Error(e)) => return Err(e.message),
                _ => {}
            }
            if started.elapsed() >= Duration::from_secs(70)
                || response_wait.is_some_and(|t| !responding && t.elapsed() >= Duration::from_secs(15))
            {
                return Err("Gemini Live response timed out".into());
            }
        }
        Err("Live voice interrupted".into())
    })();

    capture_stop.store(true, Ordering::Release);
    drop(capture);
    // Capture can be inside a Windows audio call. Do not hold the transport
    // or the next request hostage to a driver that is slow to return.
    if capture_thread.is_finished() {
        let _ = capture_thread.join();
    }
    if result.is_err() {
        speaker.interrupt();
    }
    if !cancel.load(Ordering::Acquire) {
        let _ = client.stop_live();
    }
    result
}
