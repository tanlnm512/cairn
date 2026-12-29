//! Environment variable readers.

pub(crate) fn env_value(key: &str) -> Option<String> {
    std::env::var_os(key).map(|v| v.to_string_lossy().into_owned())
}

/// The affirmative env values: 1/true/yes/on, case-insensitive and trimmed.
fn env_flag_value(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// True when `key` is set to an affirmative value: 1/true/yes/on.
pub fn env_flag(key: &str) -> bool {
    env_value(key).is_some_and(|value| env_flag_value(&value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_flag_value_accepts_the_affirmative_spellings() {
        for value in ["1", "true", "TRUE", "Yes", " on ", "ON"] {
            assert!(env_flag_value(value), "{value:?}");
        }
        for value in ["", " ", "0", "false", "no", "off", "y", "enabled"] {
            assert!(!env_flag_value(value), "{value:?}");
        }
    }
}
