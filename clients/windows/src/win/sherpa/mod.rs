mod abi;

use std::ffi::{CStr, CString, c_char};
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};

use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LoadLibraryExW,
};
use windows::core::{HSTRING, PCSTR};

use abi::*;

pub(super) const VERSION: &str = "2.0.4";
pub(super) const ZIPFORMER: &str = "sherpa:zipformer";
pub(super) const NEMOTRON: &str = "sherpa:nemotron";

pub(super) fn provider(requested: &str) -> Option<&'static str> {
    match requested {
        NEMOTRON => Some(NEMOTRON),
        ZIPFORMER => Some(ZIPFORMER),
        "windows-speech:auto" => Some(
            if root().is_some_and(|path| path.join("nemotron/encoder.onnx").is_file()) {
                NEMOTRON
            } else {
                ZIPFORMER
            },
        ),
        _ => None,
    }
}

struct Dll(HMODULE);

impl Drop for Dll {
    fn drop(&mut self) {
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

macro_rules! load_api {
    ($name:ident { $( $member:ident : ($($arg:ty),*) $(-> $ret:ty)? = $symbol:literal ),+ $(,)? }) => {
        struct $name {
            $($member: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)+
            _dll: Dll,
        }

        impl $name {
            fn load(root: &Path) -> Result<Self, String> {
                let dll = open_dll(root)?;
                Ok(Self {
                    $($member: unsafe {
                        // The exact DLL version and C layouts are pinned.
                        let proc = GetProcAddress(dll.0, PCSTR(concat!($symbol, "\0").as_ptr()))
                            .ok_or(concat!("Missing Sherpa function ", $symbol))?;
                        std::mem::transmute::<_, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(proc)
                    },)+
                    _dll: dll,
                })
            }
        }
    };
}

load_api!(AsrApi {
    create: (*const OnlineRecognizerConfig) -> *const OnlineRecognizer = "SherpaOnnxCreateOnlineRecognizer",
    destroy: (*const OnlineRecognizer) = "SherpaOnnxDestroyOnlineRecognizer",
    stream: (*const OnlineRecognizer) -> *const OnlineStream = "SherpaOnnxCreateOnlineStream",
    drop_stream: (*const OnlineStream) = "SherpaOnnxDestroyOnlineStream",
    accept: (*const OnlineStream, i32, *const f32, i32) = "SherpaOnnxOnlineStreamAcceptWaveform",
    ready: (*const OnlineRecognizer, *const OnlineStream) -> i32 = "SherpaOnnxIsOnlineStreamReady",
    decode: (*const OnlineRecognizer, *const OnlineStream) = "SherpaOnnxDecodeOnlineStream",
    result: (*const OnlineRecognizer, *const OnlineStream) -> *const c_char = "SherpaOnnxGetOnlineStreamResultAsJson",
    drop_result: (*const c_char) = "SherpaOnnxDestroyOnlineStreamResultJson",
    finish: (*const OnlineStream) = "SherpaOnnxOnlineStreamInputFinished",
    set_option: (*const OnlineStream, *const c_char, *const c_char) = "SherpaOnnxOnlineStreamSetOption",
});

load_api!(TtsApi {
    create: (*const OfflineTtsConfig) -> *const SherpaOnnxOfflineTts = "SherpaOnnxCreateOfflineTts",
    destroy: (*const SherpaOnnxOfflineTts) = "SherpaOnnxDestroyOfflineTts",
    generate: (*const SherpaOnnxOfflineTts, *const c_char, *const SherpaOnnxGenerationConfig,
        SherpaOnnxGeneratedAudioProgressCallbackWithArg, *mut std::ffi::c_void)
        -> *const SherpaOnnxGeneratedAudio = "SherpaOnnxOfflineTtsGenerateWithConfig",
    drop_audio: (*const SherpaOnnxGeneratedAudio) = "SherpaOnnxDestroyOfflineTtsGeneratedAudio",
});

pub(super) fn root() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
        .join("Freefall")
        .join("speech");
    path.is_absolute().then_some(path)
}

fn open_dll(root: &Path) -> Result<Dll, String> {
    let path = root.join("runtime").join("sherpa-onnx-c-api.dll");
    let h = unsafe {
        LoadLibraryExW(
            &HSTRING::from(path.as_os_str()),
            None,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        )
    }
    .map_err(|err| format!("Sherpa speech pack unavailable ({err}). Run Install-SpeechPack.ps1."))?;
    let dll = Dll(h);
    unsafe {
        let version = GetProcAddress(dll.0, PCSTR(c"SherpaOnnxGetVersionStr".as_ptr().cast()))
            .ok_or("Sherpa DLL does not report its version")?;
        let version = std::mem::transmute::<_, unsafe extern "C" fn() -> *const c_char>(version)();
        if version.is_null() || CStr::from_ptr(version).to_bytes() != VERSION.as_bytes() {
            return Err(format!("Sherpa speech pack requires runtime {VERSION}"));
        }
    }
    Ok(dll)
}

fn model_file(root: &Path, name: &str) -> Result<CString, String> {
    let path = root.join(name);
    if !path.is_file() {
        return Err(format!("Speech model file is missing: {}", path.display()));
    }
    CString::new(path.to_str().ok_or("Speech path is not UTF-8")?).map_err(|_| "Invalid speech model path".into())
}

pub(super) struct Recognizer {
    api: AsrApi,
    model: NonNull<OnlineRecognizer>,
    is_nemotron: bool,
}

impl Recognizer {
    pub(super) fn load(root: &Path, provider: &str) -> Result<Self, String> {
        let is_nemotron = provider == NEMOTRON;
        let dir = if is_nemotron { "nemotron" } else { "zipformer" };
        let mut rec = Self::load_model(root, &root.join(dir))?;
        rec.is_nemotron = is_nemotron;
        Ok(rec)
    }

    fn load_model(root: &Path, model_dir: &Path) -> Result<Self, String> {
        let api = AsrApi::load(root)?;
        let encoder = model_file(model_dir, "encoder.onnx")?;
        let decoder = model_file(model_dir, "decoder.onnx")?;
        let joiner = model_file(model_dir, "joiner.onnx")?;
        let tokens = model_file(model_dir, "tokens.txt")?;
        // Zero-initialized fields use the upstream C API defaults.
        let mut config: OnlineRecognizerConfig = unsafe { std::mem::zeroed() };
        config.feat_config = FeatureConfig {
            sample_rate: 16_000,
            feature_dim: 80,
        };
        config.model_config.transducer = OnlineTransducerModelConfig {
            encoder: encoder.as_ptr(),
            decoder: decoder.as_ptr(),
            joiner: joiner.as_ptr(),
        };
        config.model_config.tokens = tokens.as_ptr();
        config.model_config.provider = c"cpu".as_ptr();

        config.model_config.num_threads = 2;
        config.decoding_method = c"greedy_search".as_ptr();
        let model = NonNull::new(unsafe { (api.create)(&config).cast_mut() })
            .ok_or("Sherpa could not initialize the recognition model")?;
        let is_nemotron = model_dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("nemotron"));
        Ok(Self {
            api,
            model,
            is_nemotron,
        })
    }

    pub(super) fn stream(&self) -> Result<Stream<'_>, String> {
        let stream = NonNull::new(unsafe { (self.api.stream)(self.model.as_ptr()).cast_mut() })
            .ok_or("Sherpa could not create a recognition stream")?;
        if self.is_nemotron {
            unsafe {
                (self.api.set_option)(
                    stream.as_ptr(),
                    c"language".as_ptr(),
                    c"en".as_ptr(),
                );
            }
        }
        Ok(Stream {
            recognizer: self,
            stream,
            decoded: false,
        })
    }
}

impl Drop for Recognizer {
    fn drop(&mut self) {
        unsafe { (self.api.destroy)(self.model.as_ptr()) };
    }
}

pub(super) struct Stream<'a> {
    recognizer: &'a Recognizer,
    stream: NonNull<OnlineStream>,
    decoded: bool,
}

impl Stream<'_> {
    pub(super) fn accept(&mut self, samples: &[f32], rate: u32) {
        unsafe {
            (self.recognizer.api.accept)(
                self.stream.as_ptr(),
                rate as i32,
                samples.as_ptr(),
                samples.len() as i32,
            )
        };
        self.decode();
    }

    fn decode(&mut self) {
        let api = &self.recognizer.api;
        let (model, stream) = (self.recognizer.model.as_ptr(), self.stream.as_ptr());
        unsafe {
            while (api.ready)(model, stream) != 0 {
                (api.decode)(model, stream);
                self.decoded = true;
            }
        }
    }

    pub(super) fn text(&self) -> String {
        if !self.decoded {
            return String::new();
        }
        let api = &self.recognizer.api;
        unsafe {
            let result = (api.result)(self.recognizer.model.as_ptr(), self.stream.as_ptr());
            if result.is_null() {
                return String::new();
            }
            let text = serde_json::from_slice::<serde_json::Value>(CStr::from_ptr(result).to_bytes())
                .ok()
                .and_then(|v| v["text"].as_str().map(|t| t.trim().to_owned()))
                .unwrap_or_default();
            (api.drop_result)(result);
            text
        }
    }

    pub(super) fn finish(mut self) -> String {
        // The encoder needs lookahead for its final chunk. Avoid dropping the final
        // syllable when push-to-talk is released without trailing silence.
        // 400 ms (9600 samples at 24 kHz) covers 2.5x Nemotron's 160 ms chunk without
        // adding 800 ms of tail padding latency to every local turn.
        let tail = if self.recognizer.is_nemotron { 9600 } else { 19200 };
        self.accept(&[0.0; 19200][..tail], 24_000);
        unsafe { (self.recognizer.api.finish)(self.stream.as_ptr()) };
        self.decode();
        self.text()
    }
}

impl Drop for Stream<'_> {
    fn drop(&mut self) {
        unsafe { (self.recognizer.api.drop_stream)(self.stream.as_ptr()) };
    }
}

pub(super) struct Synthesizer {
    api: TtsApi,
    model: NonNull<SherpaOnnxOfflineTts>,
}

impl Synthesizer {
    pub(super) fn load(root: &Path) -> Result<Self, String> {
        let api = TtsApi::load(root)?;
        let dir = root.join("kokoro");
        let model = model_file(&dir, "model.onnx")?;
        let voices = model_file(&dir, "voices.bin")?;
        let tokens = model_file(&dir, "tokens.txt")?;
        let lexicon = model_file(&dir, "lexicon-gb-en.txt")?;
        let mut config: OfflineTtsConfig = unsafe { std::mem::zeroed() };
        config.model.num_threads = 2;
        config.model.provider = c"cpu".as_ptr();
        config.model.kokoro.model = model.as_ptr();
        config.model.kokoro.voices = voices.as_ptr();
        config.model.kokoro.tokens = tokens.as_ptr();
        config.model.kokoro.lexicon = lexicon.as_ptr();
        config.max_num_sentences = 1;
        let model =
            NonNull::new(unsafe { (api.create)(&config).cast_mut() }).ok_or("Sherpa could not initialize Kokoro")?;
        Ok(Self { api, model })
    }

    pub(super) fn generate(&self, text: &str, sid: i32, speed: f32) -> Result<(u32, Vec<f32>), String> {
        let text = CString::new(text).map_err(|_| "Invalid text for speech synthesis")?;
        let mut config: SherpaOnnxGenerationConfig = unsafe { std::mem::zeroed() };
        config.sid = sid;
        config.speed = speed;
        config.silence_scale = 0.35;
        unsafe {
            let audio = (self.api.generate)(self.model.as_ptr(), text.as_ptr(), &config, None, ptr::null_mut());
            let Some(audio) = audio.as_ref() else {
                return Err("Kokoro returned no audio".into());
            };
            let result = if audio.n > 0 && audio.n <= 2_880_000 && audio.sample_rate > 0 && !audio.samples.is_null() {
                Ok((
                    audio.sample_rate as u32,
                    std::slice::from_raw_parts(audio.samples, audio.n as usize).to_vec(),
                ))
            } else {
                Err("Kokoro returned invalid audio".into())
            };
            (self.api.drop_audio)(audio);
            result
        }
    }
}

impl Drop for Synthesizer {
    fn drop(&mut self) {
        unsafe { (self.api.destroy)(self.model.as_ptr()) };
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    // The installer is optional. These tests run real inference against its
    // pinned model files when explicitly requested on an x64 Windows machine.
    #[test]
    #[ignore = "requires installed speech pack and PCM fixtures"]
    fn speech_pack_benchmark() {
        let root = root().unwrap();
        let fixture_dir = PathBuf::from(std::env::var_os("FREEFALL_SPEECH_FIXTURES").unwrap());
        for alternative in [false, true] {
            let model_dir = root.join(if alternative { "nemotron" } else { "zipformer" });
            if alternative && !model_dir.is_dir() {
                continue;
            }
            let started = Instant::now();
            let model = Recognizer::load_model(&root, &model_dir).unwrap();
            eprintln!("{model_dir:?} init={:?}", started.elapsed());
            for name in [
                "en_open_type",
                "en_fast",
                "en_stop",
                "silence",
                "notepad",
                "wake",
                "hindi",
                "math",
                "india",
                "newtab",
                "close",
                "write",
                "go_to_sleep",
                "fan",
                "tap",
            ] {
                let Ok(pcm) = std::fs::read(fixture_dir.join(format!("{name}.pcm"))) else {
                    assert!(!matches!(name, "en_open_type" | "en_fast" | "en_stop" | "silence"));
                    continue;
                };
                let started = Instant::now();
                let mut stream = model.stream().unwrap();
                let mut first = None;
                for (i, chunk) in pcm.chunks(4800).enumerate() {
                    let samples = chunk
                        .chunks_exact(2)
                        .map(|p| f32::from(i16::from_le_bytes([p[0], p[1]])) / 32768.0)
                        .collect::<Vec<_>>();
                    stream.accept(&samples, 24_000);
                    if first.is_none() && !stream.text().is_empty() {
                        first = Some((i + 1) * 100);
                    }
                }
                let flush = Instant::now();
                let words = stream.finish();
                eprintln!(
                    "{name}: {words:?} partial_audio_ms={first:?} compute={:?} flush={:?}",
                    started.elapsed(),
                    flush.elapsed()
                );
                if name == "silence" {
                    assert!(words.is_empty());
                }
            }
        }
        let wake = WakeModel::load(&root).unwrap();
        for name in ["wake", "notepad", "silence"] {
            let pcm = std::fs::read(fixture_dir.join(format!("{name}.pcm"))).unwrap();
            let mut stream = wake.stream().unwrap();
            let mut detected = false;
            for chunk in pcm.chunks(2400) {
                let samples = chunk
                    .chunks_exact(2)
                    .map(|p| f32::from(i16::from_le_bytes([p[0], p[1]])) / 32768.0)
                    .collect::<Vec<_>>();
                if stream.accept(&samples) {
                    detected = true;
                    break;
                }
            }
            detected |= stream.accept(&[0.0; 9600]);
            eprintln!("Wake fixture {name}: {detected}");
            assert_eq!(detected, name == "wake");
        }
        let started = Instant::now();
        let model = Synthesizer::load(&root).unwrap();
        eprintln!("Kokoro init={:?}", started.elapsed());
        for sid in [26, 27, 26] {
            let started = Instant::now();
            let (rate, audio) = model.generate("Good evening.", sid, 1.0).unwrap();
            let peak = audio.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
            eprintln!(
                "Kokoro {sid}: {:?}, {} frames at {rate} Hz, peak {peak}",
                started.elapsed(),
                audio.len()
            );
            assert_eq!(rate, 24_000);
            assert!(audio.len() > 12_000 && peak > 0.05);
            assert!(audio.iter().all(|s| s.is_finite()));
        }
    }

    #[test]
    #[ignore = "requires local nemotron speech pack and Layer C PCM fixtures"]
    fn layer_c_five_commands_nemotron() {
        let root = root().unwrap();
        let fixture_dir = PathBuf::from(std::env::var_os("ARGUS_LAYER_C_FIXTURES").unwrap());
        let model = Recognizer::load(&root, NEMOTRON).unwrap();
        assert!(model.is_nemotron);
        for (name, active_exe, active_site, expected_kind, expected_target_sub) in [
            ("open_notepad", None, None, crate::jarvis::ActionKind::Launch, "notepad"),
            (
                "write_hello_world",
                Some("notepad"),
                None,
                crate::jarvis::ActionKind::Write,
                "hello world",
            ),
            ("open_calculator", None, None, crate::jarvis::ActionKind::Launch, "calc"),
            (
                "calc_25_times_8",
                Some("calculatorapp"),
                None,
                crate::jarvis::ActionKind::CalculatorInput,
                "25*8",
            ),
            (
                "close_calculator",
                Some("calculatorapp"),
                None,
                crate::jarvis::ActionKind::CloseActive,
                "",
            ),
            ("open_chrome", None, None, crate::jarvis::ActionKind::Launch, "chrome"),
            (
                "search_youtube",
                Some("chrome"),
                None,
                crate::jarvis::ActionKind::OpenUrl,
                "youtube.com/results?search_query=React+tutorials",
            ),
            (
                "youtube_inpage_search",
                Some("chrome"),
                Some("youtube"),
                crate::jarvis::ActionKind::UiControl(crate::jarvis::UiControlOp::TypeInField {
                    field: "visible search field".into(),
                    text: "React tutorials".into(),
                }),
                "",
            ),
            (
                "select_video_result",
                Some("chrome"),
                Some("youtube"),
                crate::jarvis::ActionKind::UiControl(crate::jarvis::UiControlOp::ClickOrdinal {
                    ordinal: 1,
                    kind_hint: "video".into(),
                }),
                "",
            ),
            (
                "pause_video",
                Some("chrome"),
                Some("youtube"),
                crate::jarvis::ActionKind::Media(crate::jarvis::MediaCommand::Pause),
                "",
            ),
            ("scroll_down", Some("chrome"), None, crate::jarvis::ActionKind::ScrollDown, ""),
            ("scroll_more", Some("chrome"), None, crate::jarvis::ActionKind::ScrollMore, ""),
            ("close_tab", Some("chrome"), None, crate::jarvis::ActionKind::CloseTab, ""),
            ("next_tab", Some("chrome"), None, crate::jarvis::ActionKind::NextTab, ""),
            (
                "return_notepad",
                Some("chrome"),
                None,
                crate::jarvis::ActionKind::SwitchWindow,
                "",
            ),
        ] {
            let pcm_path = fixture_dir.join(format!("{name}.pcm"));
            if !pcm_path.exists() {
                continue;
            }
            let pcm = std::fs::read(&pcm_path).unwrap();
            let started = Instant::now();
            let mut stream = model.stream().unwrap();
            let mut first_partial_ms = None;
            let mut fast_partial_ms = None;
            for (i, chunk) in pcm.chunks(4800).enumerate() {
                let samples = chunk
                    .chunks_exact(2)
                    .map(|p| f32::from(i16::from_le_bytes([p[0], p[1]])) / 32768.0)
                    .collect::<Vec<_>>();
                stream.accept(&samples, 24_000);
                let partial = stream.text();
                if first_partial_ms.is_none() && !partial.is_empty() {
                    first_partial_ms = Some((i + 1) * 100);
                }
                if fast_partial_ms.is_none() && crate::jarvis::is_fast_complete_partial(&partial) {
                    fast_partial_ms = Some((i + 1) * 100);
                }
            }
            let flush = Instant::now();
            let text = stream.finish();
            let flush_ms = flush.elapsed().as_millis();
            let total_ms = started.elapsed().as_millis();
            let action = crate::jarvis::match_fast_with_context(&text, active_exe, active_site)
                .unwrap_or_else(|| panic!("{name}: expected local route match for transcript {text:?}"));
            eprintln!(
                "LAYER_C {name}: transcript={text:?} kind={:?} target={:?} first_partial_audio_ms={first_partial_ms:?} fast_partial_audio_ms={fast_partial_ms:?} flush_ms={flush_ms} total_ms={total_ms}",
                action.kind, action.target
            );
            assert_eq!(action.kind, expected_kind, "{name}: {text:?}");
            if !expected_target_sub.is_empty() {
                assert!(
                    action
                        .target
                        .to_ascii_lowercase()
                        .contains(&expected_target_sub.to_ascii_lowercase()),
                    "{name}: expected target containing {expected_target_sub:?}, got {:?}",
                    action.target
                );
            }
        }
    }
}

load_api!(WakeApi {
    create: (*const KeywordSpotterConfig) -> *const KeywordSpotter = "SherpaOnnxCreateKeywordSpotter",
    destroy: (*const KeywordSpotter) = "SherpaOnnxDestroyKeywordSpotter",
    stream: (*const KeywordSpotter) -> *const OnlineStream = "SherpaOnnxCreateKeywordStream",
    drop_stream: (*const OnlineStream) = "SherpaOnnxDestroyOnlineStream",
    accept: (*const OnlineStream, i32, *const f32, i32) = "SherpaOnnxOnlineStreamAcceptWaveform",
    ready: (*const KeywordSpotter, *const OnlineStream) -> i32 = "SherpaOnnxIsKeywordStreamReady",
    decode: (*const KeywordSpotter, *const OnlineStream) = "SherpaOnnxDecodeKeywordStream",
    result: (*const KeywordSpotter, *const OnlineStream) -> *const KeywordResult = "SherpaOnnxGetKeywordResult",
    drop_result: (*const KeywordResult) = "SherpaOnnxDestroyKeywordResult",
});

pub(super) const WAKE: &str = "sherpa:wake";

pub(super) struct WakeModel {
    api: WakeApi,
    model: NonNull<KeywordSpotter>,
}

impl WakeModel {
    pub(super) fn load(root: &Path) -> Result<Self, String> {
        let api = WakeApi::load(root)?;
        let root = root.join("wake");
        let encoder = model_file(&root, "encoder.onnx")?;
        let decoder = model_file(&root, "decoder.onnx")?;
        let joiner = model_file(&root, "joiner.onnx")?;
        let tokens = model_file(&root, "tokens.txt")?;
        let keywords = model_file(&root, "keywords.txt")?;
        let mut config: KeywordSpotterConfig = unsafe { std::mem::zeroed() };
        config.feat_config = FeatureConfig {
            sample_rate: 16_000,
            feature_dim: 80,
        };
        config.model_config.transducer = OnlineTransducerModelConfig {
            encoder: encoder.as_ptr(),
            decoder: decoder.as_ptr(),
            joiner: joiner.as_ptr(),
        };
        config.model_config.tokens = tokens.as_ptr();
        config.model_config.provider = c"cpu".as_ptr();
        config.model_config.num_threads = 1;
        config.keywords_file = keywords.as_ptr();
        config.max_active_paths = 4;
        config.keywords_score = 1.5;
        config.keywords_threshold = 0.25;
        config.num_trailing_blanks = 1;
        let model = NonNull::new(unsafe { (api.create)(&config).cast_mut() })
            .ok_or("Could not initialize the Hey JARVIS detector")?;
        Ok(Self { api, model })
    }

    pub(super) fn stream(&self) -> Result<WakeStream<'_>, String> {
        let stream = NonNull::new(unsafe { (self.api.stream)(self.model.as_ptr()).cast_mut() })
            .ok_or("Could not create a wake-word stream")?;
        Ok(WakeStream {
            parent: self,
            stream,
            peak: 0.0,
            normalized: Vec::new(),
        })
    }
}

impl Drop for WakeModel {
    fn drop(&mut self) {
        unsafe { (self.api.destroy)(self.model.as_ptr()) };
    }
}

pub(super) struct WakeStream<'a> {
    parent: &'a WakeModel,
    stream: NonNull<OnlineStream>,
    peak: f32,
    normalized: Vec<f32>,
}

impl WakeStream<'_> {
    pub(super) fn accept(&mut self, samples: &[f32]) -> bool {
        let api = &self.parent.api;
        let (model, stream) = (self.parent.model.as_ptr(), self.stream.as_ptr());
        // Compensate for quiet far-field microphones without changing the PCM
        // used by the endpoint detector or command recognizer.
        let peak = samples.iter().map(|x| x.abs()).fold(0.0, f32::max);
        self.peak = peak.max(self.peak * 0.995);
        let gain = (0.25 / self.peak.max(0.01)).clamp(1.0, 8.0);
        self.normalized.clear();
        self.normalized
            .extend(samples.iter().map(|x| (x * gain).clamp(-1.0, 1.0)));
        unsafe {
            (api.accept)(stream, 24_000, self.normalized.as_ptr(), self.normalized.len() as i32);
            while (api.ready)(model, stream) != 0 {
                (api.decode)(model, stream);
                if let Some(result) = (api.result)(model, stream).as_ref() {
                    let found = !result.keyword.is_null() && !CStr::from_ptr(result.keyword).to_bytes().is_empty();
                    (api.drop_result)(result);
                    if found {
                        return true;
                    }
                }
            }
        }
        false
    }
}

impl Drop for WakeStream<'_> {
    fn drop(&mut self) {
        unsafe { (self.parent.api.drop_stream)(self.stream.as_ptr()) };
    }
}
