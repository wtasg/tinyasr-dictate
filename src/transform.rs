use crate::config::TransformsConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransformResult {
    Text(String),
    UndoLast,
}

/// Apply optional built-in voice commands and ordered literal replacement rules.
pub fn apply_transforms(text: &str, cfg: &TransformsConfig) -> TransformResult {
    if !cfg.enabled {
        return TransformResult::Text(text.to_string());
    }

    if cfg.voice_commands {
        let normalized = text
            .trim()
            .trim_end_matches(['.', '!', '?', ','])
            .trim()
            .to_ascii_lowercase();
        match normalized.as_str() {
            "new line" | "newline" => return TransformResult::Text("\n".to_string()),
            "new paragraph" => return TransformResult::Text("\n\n".to_string()),
            "scratch that" | "undo last" => return TransformResult::UndoLast,
            _ => {}
        }
    }

    let mut out = text.to_string();
    for rule in &cfg.replacements {
        if !rule.from.is_empty() {
            out = out.replace(&rule.from, &rule.to);
        }
    }
    TransformResult::Text(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ReplacementRule;

    #[test]
    fn disabled_transforms_are_noop() {
        let cfg = TransformsConfig::default();
        assert_eq!(
            apply_transforms("new line", &cfg),
            TransformResult::Text("new line".into())
        );
    }

    #[test]
    fn voice_commands_match_case_and_punctuation() {
        let cfg = TransformsConfig {
            enabled: true,
            voice_commands: true,
            replacements: Vec::new(),
        };
        assert_eq!(apply_transforms("New line.", &cfg), TransformResult::Text("\n".into()));
        assert_eq!(
            apply_transforms("  New paragraph! ", &cfg),
            TransformResult::Text("\n\n".into())
        );
        assert_eq!(apply_transforms("Scratch that.", &cfg), TransformResult::UndoLast);
    }

    #[test]
    fn ordered_literal_replacements_apply() {
        let cfg = TransformsConfig {
            enabled: true,
            voice_commands: false,
            replacements: vec![
                ReplacementRule {
                    from: "tiny asr".into(),
                    to: "TinyASR".into(),
                },
                ReplacementRule {
                    from: "TinyASR dictate".into(),
                    to: "tinyasr-dictate".into(),
                },
            ],
        };
        assert_eq!(
            apply_transforms("I use tiny asr dictate daily", &cfg),
            TransformResult::Text("I use tinyasr-dictate daily".into())
        );
    }
}
