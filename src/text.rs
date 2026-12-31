use tinyasr::Word;

/// Join TinyASR words into readable text, respecting join and paragraph markers.
pub fn join_words(words: &[Word]) -> String {
    let mut out = String::new();
    for w in words {
        if w.text.is_empty() {
            continue;
        }
        let is_break = w.text == "\n" || w.text == "\n\n" || w.join;
        if out.is_empty() || is_break || out.ends_with('\n') {
            out.push_str(&w.text);
        } else {
            out.push(' ');
            out.push_str(&w.text);
        }
    }
    out
}

/// Format committed and partial transcript segments on a single line for terminal display.
pub fn format_inline(committed: &str, partial: &str) -> String {
    let mut combined = String::with_capacity(committed.len() + partial.len() + 1);
    combined.push_str(committed);
    if !partial.is_empty() {
        if !committed.is_empty() && !committed.ends_with([' ', '\n']) {
            combined.push(' ');
        }
        combined.push_str(partial);
    }
    combined.replace('\n', " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str, join: bool) -> Word {
        Word {
            text: text.to_string(),
            start: 0.0,
            end: 0.1,
            join,
        }
    }

    #[test]
    fn join_words_handles_spaces_joins_and_paragraphs() {
        let words = vec![
            w("Hello", false),
            w("world.", false),
            w("\n\n", false),
            w("Next", false),
            w("line", false),
            w("!", true),
        ];
        assert_eq!(join_words(&words), "Hello world.\n\nNext line!");
    }

    #[test]
    fn format_inline_flattens_newlines() {
        assert_eq!(format_inline("Hello\nworld", "now"), "Hello world now");
        assert_eq!(format_inline("Hello ", "now"), "Hello now");
        assert_eq!(format_inline("", "now"), "now");
    }
}
