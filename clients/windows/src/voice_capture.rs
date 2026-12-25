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
    pub heard: bool,
}

impl Vad {
    pub fn new(sensitivity: u32, endpoint_ms: u32) -> Self {
        Self {
            threshold: 0.014 * 0.16f64.powf(sensitivity.min(100) as f64 / 100.0),
            endpoint_frames: u64::from(endpoint_ms) * u64::from(RATE) / 1000,
            above: 0,
            silence: 0,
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
        let frames = u64::from(frames);
        if !self.heard {
            self.above = if rms >= self.threshold { self.above + frames } else { 0 };
            self.heard = self.above >= u64::from(RATE) / 20;
        } else if rms >= self.threshold * 0.7 {
            self.silence = 0;
        } else {
            self.silence += frames;
            if self.silence >= self.endpoint_frames {
                return Endpoint::SpeechEnded;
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
