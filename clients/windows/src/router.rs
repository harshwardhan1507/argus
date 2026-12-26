//! Deterministic routing for requests that need a provider.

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

pub(crate) fn fast_model_spec(value: &str) -> bool {
    if gemini_spec(value, "gemini") {
        return true;
    }
    value.split_once(':').is_some_and(|(name, model)| {
        name == "nvidia"
            && !model.is_empty()
            && model.len() <= 100
            && !model.contains("..")
            && !model.starts_with('/')
            && !model.ends_with('/')
            && model.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._/".contains(&b))
    })
}

pub(crate) fn remote<'a>(text: &str, primary: &'a str, fast: &'a str) -> RemoteRoute<'a> {
    let default = RemoteRoute {
        model: primary,
        fallback: None,
    };
    if primary == fast || primary.starts_with("fake:") || !fast_model_spec(fast) {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
