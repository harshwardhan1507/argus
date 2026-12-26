//! Audio-clock endpointing for mono PCM16 from the Windows capture stream.

pub const RATE: u32 = 24_000;
pub const INITIAL_SILENCE_S: u64 = 30;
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
            heard: false,
        }
    }

    pub fn recognizer_heard(&mut self, peak_rms: f64) {
        // A transcript can precede the RMS onset on quiet arrays. Require some
        // measured signal so a hypothesis on silence cannot arm the endpoint.
        if !self.heard && peak_rms >= self.threshold * 0.3 {
            self.heard = true;
            self.threshold *= 0.45;
        }
    }

    pub fn observe(&mut self, rms: f64, frames: u32) -> Endpoint {
        let f = u64::from(frames);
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
            let sustain = (self.threshold * 0.7).max(self.noise_floor * 1.8);
            if rms >= sustain {
                self.silence = 0;
            } else {
                self.silence += f;
                if self.silence >= self.endpoint_frames {
                    return Endpoint::SpeechEnded;
                }
            }
        }
        Endpoint::Continue
    }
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
