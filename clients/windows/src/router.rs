//! Deterministic routing for requests that need a provider.

#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RemoteRoute<'a> {
    pub(crate) model: &'a str,
    pub(crate) fallback: Option<&'a str>,
}

pub(crate) fn gemini_spec(value: &str, vendor: &str) -> bool {
    value.split_once(':').is_some_and(|(name, model)| {
        name == vendor
            && !model.is_empty()
            && model.len() <= 100
            && model.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
    })
}

fn safe_model_suffix(model: &str, allow_colon: bool) -> bool {
    !model.is_empty()
        && model.len() <= 100
        && !model.contains("..")
        && !model.starts_with('/')
        && !model.ends_with('/')
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._/".contains(&b) || (allow_colon && b == b':'))
}

pub(crate) fn fast_model_spec(value: &str) -> bool {
    if gemini_spec(value, "gemini") {
        return true;
    }
    value.split_once(':').is_some_and(|(name, model)| {
        matches!(name, "nvidia" | "groq" | "openrouter") && safe_model_suffix(model, name == "openrouter")
    })
}

pub(crate) fn fallback_model_spec(value: &str) -> bool {
    fast_model_spec(value)
        || value.split_once(':').is_some_and(|(name, model)| {
            matches!(name, "openai" | "anthropic" | "deepseek") && safe_model_suffix(model, false)
        })
}

#[cfg(test)]
pub(crate) fn remote<'a>(text: &str, primary: &'a str, fast: &'a str) -> RemoteRoute<'a> {
    remote_with_images(text, primary, fast, false)
}

/// Route a remote request, mandatorily keeping any turn with screenshots on
/// `primary` (e.g. `nvidia:nvidia/nemotron-3.5-super-vl-120b-a12b`) so it
/// never hits a text-only fast model (e.g. `bolt-e4b`).
#[cfg(test)]
pub(crate) fn remote_with_images<'a>(text: &str, primary: &'a str, fast: &'a str, has_images: bool) -> RemoteRoute<'a> {
    let default = RemoteRoute {
        model: primary,
        fallback: None,
    };
    if has_images || primary == fast || primary.starts_with("fake:") || !fast_model_spec(fast) {
        return default;
    }
    let text = text.trim();
    if text.len() > 180 || text.contains(['\n', '\r', ';']) {
        return default;
    }
    let text = text.to_ascii_lowercase();
    if [" and ", " then ", " after that ", " followed by "]
        .iter()
        .any(|join| text.contains(join))
    {
        return default;
    }
    if ["what ", "why ", "how ", "when ", "where ", "who ", "explain "]
        .iter()
        .any(|prefix| text.starts_with(prefix))
        || ((text.starts_with("write ") || text.starts_with("type ")) && text.contains(" in "))
    {
        return RemoteRoute {
            model: fast,
            fallback: Some(primary),
        };
    }
    default
}

/// True when `text` is a short self-contained knowledge question that does NOT
/// reference the screen, UI elements, or local desktop actions — so it can be
/// answered directly over text-only HTTPS in ~0.4–1.0s with zero screenshot
/// upload tokens and zero screen-screening 503s.
pub(crate) fn is_text_only_qa(text: &str) -> bool {
    let mut t = text.trim().to_ascii_lowercase();
    loop {
        let stripped = [
            "hey argus,",
            "hey argus",
            "argus,",
            "argus",
            "please",
            "can you",
            "could you",
            "would you",
            "just",
        ]
        .iter()
        .find(|p| t.starts_with(*p) && t[p.len()..].starts_with([' ', ',', '.']))
        .copied();
        let Some(p) = stripped else { break };
        t = t[p.len()..].trim_start_matches([' ', ',', '.']).to_string();
    }
    let t = t.trim_end_matches(['.', '!', '?']).trim();
    if t.is_empty() || t.len() > 200 || t.contains(['\n', '\r', ';']) {
        return false;
    }
    let starts_qa = [
        "what ", "what's ", "whats ", "who ", "who's ", "when ", "where ", "why ", "how ", "which ", "explain ",
        "define ", "tell me ", "give me ",
    ]
    .iter()
    .any(|p| t.starts_with(p));
    if !starts_qa {
        return false;
    }
    let words: Vec<&str> = t
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let screen_words = [
        "screen", "window", "this", "that", "here", "click", "open", "close", "type", "write", "button", "tab", "page",
        "app", "file", "folder", "read", "look", "see", "showing", "cursor", "scroll", "select", "notepad", "chrome",
        "edge",
    ];
    !words.iter().any(|w| screen_words.contains(w))
}

pub(crate) fn needs_desktop_context(text: &str) -> bool {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| {
            matches!(
                w,
                "it" | "this"
                    | "that"
                    | "here"
                    | "there"
                    | "again"
                    | "previous"
                    | "same"
                    | "current"
                    | "window"
                    | "tab"
                    | "continue"
                    | "now"
            )
        })
}

pub(crate) fn turn_summary(text: &str, outcome: &str) -> String {
    use crate::jarvis;
    let intent = if let Some(action) = jarvis::match_fast(text) {
        format!("{:?}", action.kind)
    } else if jarvis::calculate(text).is_some() {
        "Arithmetic".into()
    } else if is_text_only_qa(text) {
        "Question".into()
    } else {
        "Desktop".into()
    };
    format!("{intent} ({outcome})")
}

pub(crate) fn desktop_request(text: &str, foreground: Option<&str>, opened: Option<&str>, turns: &[String]) -> String {
    let recent = turns
        .iter()
        .take(5)
        .rev()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{text}\n[Desktop context only. Foreground: {}. Last opened app: {}. Prior turns: {}.]",
        foreground.unwrap_or("unknown"),
        opened.unwrap_or("unknown"),
        recent
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_only_qa_skips_screen_questions_and_desktop_commands() {
        assert!(is_text_only_qa("What is the capital of Japan?"));
        assert!(is_text_only_qa("Hey Argus, what is the capital of India?"));
        assert!(is_text_only_qa("who invented Python"));
        assert!(is_text_only_qa("Explain quantum computing simply"));
        assert!(is_text_only_qa("What happens when an apple falls?"));
        assert!(!is_text_only_qa("What is on my screen?"));
        assert!(!is_text_only_qa("Click this button"));
        assert!(!is_text_only_qa("Open Notepad"));
        assert!(!is_text_only_qa("Write 1 2 3 in Notepad"));
        assert!(!is_text_only_qa("What does this window say?"));
    }

    #[test]
    fn a_configured_fast_model_routes_short_questions_and_single_app_writes() {
        let fast = "gemini:test-model";
        for text in ["What is the capital of Greece?", "Write 1, 2, 3 in Notepad"] {
            assert_eq!(
                remote(text, "agy:default", fast),
                RemoteRoute {
                    model: fast,
                    fallback: Some("agy:default")
                }
            );
        }
        for text in ["Open Paint and then draw a circle", "Write a note\nThen open Chrome"] {
            assert_eq!(remote(text, "agy:default", fast).model, "agy:default");
        }
    }

    #[test]
    fn missing_configuration_keeps_the_existing_provider_including_the_offline_demo() {
        assert_eq!(remote("What is next?", "agy:default", "").model, "agy:default");
        assert_eq!(remote("What is next?", "fake:demo", "gemini:fast").model, "fake:demo");
        assert!(!gemini_spec("gemini:test\nmode=drive", "gemini"));
        assert!(!gemini_spec("gemini-live:test", "gemini"));
    }

    #[test]
    fn nvidia_fast_model_routes_short_questions_and_rejects_invalid_specs() {
        let fast = "nvidia:meta/llama-3.1-8b-instruct";
        for text in ["What is the capital of Greece?", "Write 1, 2, 3 in Notepad"] {
            assert_eq!(
                remote(text, "agy:default", fast),
                RemoteRoute {
                    model: fast,
                    fallback: Some("agy:default")
                }
            );
        }
        assert_eq!(
            remote("Open Paint and then draw a circle", "agy:default", fast).model,
            "agy:default"
        );
        assert_eq!(remote("What is next?", "fake:demo", fast).model, "fake:demo");

        for invalid in [
            "nvidia:",
            "nvidia:../secret",
            "nvidia:meta/../llama",
            "nvidia:/leading-slash",
            "nvidia:trailing-slash/",
            "nvidia:meta/llama 3",
            "nvidia:meta/llama\nmode=drive",
            "nvidia:meta/llama\x00",
            "gemini:meta/llama-3.1-8b-instruct",
            "openai:gpt-4o-mini",
        ] {
            assert!(!fast_model_spec(invalid), "should reject {invalid:?}");
            assert_eq!(remote("What is next?", "agy:default", invalid).model, "agy:default");
        }
    }

    #[test]
    fn image_turns_always_route_to_primary_vision_model() {
        let primary = "nvidia:nvidia/nemotron-3.5-super-vl-120b-a12b";
        let fast = "nvidia:nvidia/nemotron-3.5-bolt-e4b";
        assert_eq!(
            remote_with_images("What is on screen?", primary, fast, true),
            RemoteRoute {
                model: primary,
                fallback: None
            }
        );
        assert_eq!(
            remote_with_images("What is the capital of France?", primary, fast, false),
            RemoteRoute {
                model: fast,
                fallback: Some(primary)
            }
        );
    }

    #[test]
    fn cloud_first_groq_gpt_oss_and_openrouter_free_specs_are_accepted() {
        assert!(fast_model_spec("groq:openai/gpt-oss-20b"));
        assert!(fast_model_spec("groq:openai/gpt-oss-120b"));
        assert!(fast_model_spec("openrouter:openai/gpt-oss-20b:free"));
        assert!(!fast_model_spec("openai:gpt-4o-mini"));
        assert!(fallback_model_spec("openrouter:nvidia/nemotron-nano-12b-v2-vl:free"));
    }
}
