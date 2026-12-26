//! Audio-clock endpointing for mono PCM16 from the Windows capture stream.

pub const RATE: u32 = 24_000;
pub const INITIAL_SILENCE_S: u64 = 5;
pub const PASSIVE_CYCLE_S: u64 = 30;
pub const MAX_CAPTURE_S: u64 = 45;

#[derive(Debug, PartialEq)]
pub enum Endpoint {
    Continue,
    SpeechEnded,
}

pub struct Vad {
    threshold: f64,
    endpoint_frames: u64,
    above: u64,
    silence: u64,
    noise_floor: f64,
    noise_samples: u64,
    steady_rms: f64,
    steady_frames: u64,
    speech_peak: f64,
    resumed: u64,
    pub heard: bool,
}

impl Vad {
    pub fn new(sensitivity: u32, endpoint_ms: u32) -> Self {
        Self {
            threshold: 0.014 * 0.16f64.powf(sensitivity.min(100) as f64 / 100.0),
            endpoint_frames: u64::from(endpoint_ms) * u64::from(RATE) / 1000,
            above: 0,
            silence: 0,
            noise_floor: 0.0,
            noise_samples: 0,
            steady_rms: 0.0,
            steady_frames: 0,
            speech_peak: 0.0,
            resumed: 0,
            heard: false,
        }
    }

    pub fn recognizer_heard(&mut self, peak_rms: f64) {
        // A transcript can precede the RMS onset on quiet arrays. Require some
        // measured signal so a hypothesis on silence cannot arm the endpoint.
        // Use the relative floor only after a local recognizer independently
        // identified speech. Do not let an isolated click calibrate the room.
        self.speech_peak = peak_rms;
        if !self.heard && peak_rms >= (self.threshold * 0.3).max(self.noise_floor * 1.8) {
            self.heard = true;
            self.threshold *= 0.45;
        }
    }

    pub fn observe(&mut self, rms: f64, frames: u32) -> Endpoint {
        let f = u64::from(frames);
        if f == 0 {
            return Endpoint::Continue;
        }
        // A steady fan can be above the absolute onset threshold. Once the
        // level has stayed nearly constant for 400 ms, count that interval
        // towards the pause. A new syllable immediately breaks this run.
        if rms > 0.0 && (self.steady_rms * 0.75..=self.steady_rms * 1.25).contains(&rms) {
            self.steady_frames += f;
            self.steady_rms = self.steady_rms * 0.95 + rms * 0.05;
        } else {
            self.steady_frames = f;
            self.steady_rms = rms;
        }
        if self.steady_frames >= u64::from(RATE) * 2 / 5 && self.steady_rms > 0.0 {
            self.noise_floor = self.steady_rms.min(self.threshold * 5.0);
            if self.heard && rms < self.noise_floor * 1.8 {
                self.silence = self.silence.max(self.steady_frames.saturating_sub(f));
            }
        }
        if !self.heard {
            // Adaptively calibrate ambient room/fan noise floor during the first ~300 ms
            // before speech onset (ignoring loud speech frames so immediate speech still triggers).
            if self.noise_samples < u64::from(RATE) * 3 / 10 && rms < self.threshold * 1.15 {
                let total = self.noise_samples + f;
                self.noise_floor = (self.noise_floor * self.noise_samples as f64 + rms * f as f64) / total as f64;
                self.noise_samples = total;
            }
            let onset = self.threshold.max(self.noise_floor * 2.2);
            self.above = if rms >= onset { self.above + f } else { 0 };
            if self.above >= u64::from(RATE) / 20 {
                self.heard = true;
            }
        } else {
            // Laptop automatic gain control can lift background RMS by an
            // order of magnitude after a loud syllable. Use both a relative
            // speech level and the ambient floor, and debounce brief spikes.
            let sustain = (self.threshold * 0.7)
                .max(self.noise_floor * 1.8)
                .max(self.speech_peak * 0.28);
            self.resumed = if rms >= sustain { self.resumed + f } else { 0 };
            self.silence += f;
            if self.resumed >= u64::from(RATE) * 3 / 100 {
                self.silence = 0;
            } else if self.silence >= self.endpoint_frames && self.resumed == 0 {
                return Endpoint::SpeechEnded;
            }
        }
        Endpoint::Continue
    }
}

/// Final safeguard before decoding a command. One isolated tap or stationary
/// noise can arm RMS endpointing, but should never reach a provider. Use
/// 10 ms windows so the result is independent of the audio driver's packets.
pub fn speech_like(pcm: &[u8]) -> bool {
    let mut levels = pcm
        .chunks_exact(RATE as usize / 50)
        .map(|frame| {
            let energy = frame
                .chunks_exact(2)
                .map(|b| {
                    let x = f64::from(i16::from_le_bytes([b[0], b[1]]));
                    x * x
                })
                .sum::<f64>();
            (energy / (frame.len() / 2) as f64).sqrt()
        })
        .collect::<Vec<_>>();
    if levels.len() < 7 {
        return false;
    }
    let index = levels.len() / 5;
    let noise = *levels.select_nth_unstable_by(index, f64::total_cmp).1;
    let threshold = (noise * 1.8).max(12.0);
    levels.iter().filter(|rms| **rms > threshold).take(6).count() == 6
}

/// Discard empty hypotheses, sound labels and isolated hesitation sounds.
/// Never trim words out of real commands, especially dictated text.
pub fn empty_transcript(text: &str) -> bool {
    let text = text.trim().to_ascii_lowercase();
    text.split_whitespace().all(|token| {
        let word = token.trim_matches(|c: char| c.is_ascii_punctuation() && !"[]()_".contains(c));
        !word.chars().any(char::is_alphanumeric)
            || matches!(
                word,
                "um" | "uh" | "hmm" | "erm" | "[blank_audio]" | "[silence]" | "[noise]" | "(noise)" | "[music]"
            )
    })
}

/// A 75 Hz high-pass filter for DC offset and low-frequency microphone rumble.
/// Optional because it does not remove competing voices or broadband noise.
#[derive(Default)]
pub struct RumbleFilter {
    previous_input: f32,
    previous_output: f32,
}

impl RumbleFilter {
    pub fn process(&mut self, pcm: &mut [u8]) {
        const ALPHA: f32 = RATE as f32 / (RATE as f32 + 2.0 * std::f32::consts::PI * 75.0);
        for frame in pcm.chunks_exact_mut(2) {
            let input = f32::from(i16::from_le_bytes([frame[0], frame[1]]));
            let output = ALPHA * (self.previous_output + input - self.previous_input);
            self.previous_input = input;
            self.previous_output = output;
            let filtered = output.round().clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
            frame.copy_from_slice(&filtered.to_le_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_and_filler_only_transcripts_never_start_a_turn() {
        for text in [
            "",
            " .?! ",
            "…",
            "[BLANK_AUDIO]",
            "[silence].",
            "[Noise] (noise)",
            "Uh, um...",
            "Hmm.",
        ] {
            assert!(empty_transcript(text), "{text}");
        }
        for text in ["write uh", "cancel", "go to sleep", "1 + 2", "हैलो", "noise"] {
            assert!(!empty_transcript(text), "{text}");
        }
    }

    #[test]
    fn loud_stationary_fan_and_taps_do_not_become_commands() {
        let mut vad = Vad::new(65, 850);
        let mut endpoint = Endpoint::Continue;
        let mut fan = Vec::new();
        for i in 0..85 {
            let amp = 400 + i % 37;
            for n in 0..240 {
                let sample = if n % 2 == 0 { amp as i16 } else { -(amp as i16) };
                fan.extend_from_slice(&sample.to_le_bytes());
            }
            endpoint = vad.observe(f64::from(amp) / 32768.0, 240);
        }
        assert_eq!(endpoint, Endpoint::SpeechEnded);
        assert!(!speech_like(&fan));
        let mut tap = vec![0; 2 * RATE as usize];
        assert!(!speech_like(&tap));
        assert!(!speech_like(&[]));
        tap[240..1200].fill(80);
        assert!(!speech_like(&tap));
        tap[1200..6000].fill(70);
        assert!(speech_like(&tap));
    }

    #[test]
    fn automatic_gain_and_a_short_spike_do_not_extend_the_pause() {
        let mut vad = Vad::new(65, 850);
        vad.observe(0.1, 2400);
        vad.recognizer_heard(0.12);
        for n in 0..84 {
            let rms = if n == 65 {
                0.08
            } else if n % 2 == 0 {
                0.02
            } else {
                0.011
            };
            assert_eq!(vad.observe(rms, 240), Endpoint::Continue);
        }
        assert_eq!(vad.observe(0.016, 240), Endpoint::SpeechEnded);
    }

    #[test]
    fn exact_endpoint_is_measured_from_last_syllable_in_audio_frames() {
        let mut vad = Vad::new(65, 850);
        vad.observe(0.07, 2400);
        assert_eq!(vad.observe(0.0, 20160), Endpoint::Continue);
        assert_eq!(vad.observe(0.0, 240), Endpoint::SpeechEnded);
    }

    #[test]
    fn ambient_fan_noise_does_not_keep_endpoint_open() {
        let mut vad = Vad::new(65, 850);
        // 250 ms of steady fan noise at 0.004 RMS (above static sustain threshold ~0.003).
        assert_eq!(vad.observe(0.004, RATE / 4), Endpoint::Continue);
        assert!(!vad.heard);
        // Loud speech onset triggers heard.
        assert_eq!(vad.observe(0.04, RATE / 10), Endpoint::Continue);
        assert!(vad.heard);
        // Back to steady fan noise -> ends cleanly after 850 ms instead of hanging 20s.
        assert_eq!(vad.observe(0.004, RATE * 9 / 10), Endpoint::SpeechEnded);
    }

    #[test]
    fn a_partial_can_arm_the_endpoint_for_quiet_speech() {
        let mut vad = Vad::new(65, 550);
        vad.recognizer_heard(0.0002);
        assert!(!vad.heard);
        vad.recognizer_heard(0.002);
        assert!(vad.heard);
        assert_eq!(vad.observe(0.002, RATE / 2), Endpoint::Continue);
        assert_eq!(vad.observe(0.0, RATE * 55 / 100), Endpoint::SpeechEnded);
    }

    #[test]
    fn rumble_filter_rejects_dc_and_preserves_voice_band() {
        let mut dc = [2000_i16; 2400]
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .collect::<Vec<_>>();
        RumbleFilter::default().process(&mut dc);
        assert_eq!(&dc[4700..], &[0; 100]);

        let mut tone = (0..2400)
            .map(|i| {
                let phase = i as f32 * 2.0 * std::f32::consts::PI * 1000.0 / RATE as f32;
                (16000.0 * phase.sin() as f64) as i16
            })
            .flat_map(|x| x.to_le_bytes())
            .collect::<Vec<_>>();
        RumbleFilter::default().process(&mut tone);
        let peak = tone
            .chunks_exact(2)
            .map(|p| i16::from_le_bytes([p[0], p[1]]).abs())
            .max()
            .unwrap();
        assert!(peak > 14500);
    }

    #[test]
    fn speech_at_start_and_a_natural_pause_dont_end_capture() {
        let mut vad = Vad::new(65, 1100);
        assert_eq!(vad.observe(0.006, 1200), Endpoint::Continue);
        assert!(vad.heard);
        assert_eq!(vad.observe(0.0, RATE / 2), Endpoint::Continue);
        assert_eq!(vad.observe(0.004, 1200), Endpoint::Continue);
        assert_eq!(vad.observe(0.0, RATE), Endpoint::Continue);
        assert_eq!(vad.observe(0.0, RATE / 10), Endpoint::SpeechEnded);
    }

    #[test]
    fn single_short_impulse_does_not_start_speech() {
        let mut vad = Vad::new(65, 1100);
        for _ in 0..10 {
            vad.observe(0.1, 240);
            vad.observe(0.0, 240);
        }
        assert!(!vad.heard);
    }
}
