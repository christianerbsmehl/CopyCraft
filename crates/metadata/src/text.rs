pub(crate) const LONGEST_TEXT: usize = 500;

/// Cuts long text and takes out what does not belong into a single line.
pub(crate) fn clean(text: &str) -> String {
    // Such characters could turn or hide other text in a window or a file name.
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    let text = text.chars().take(LONGEST_TEXT).filter(|&c| !hidden(c));
    text.collect()
}
