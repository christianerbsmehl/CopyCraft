//! Disc and track codes: catalogue number (MCN) and ISRC.

/// 13 digits with a valid EAN check digit, not all zero.
pub fn is_valid_mcn(code: &str) -> bool {
    let digits: Vec<u32> = code.chars().filter_map(|c| c.to_digit(10)).collect();
    if digits.len() != 13 || code.len() != 13 || digits.iter().all(|&digit| digit == 0) {
        return false;
    }
    let sum: u32 = digits
        .iter()
        .zip([1, 3].into_iter().cycle())
        .map(|(digit, weight)| digit * weight)
        .sum();
    sum.is_multiple_of(10)
}

/// Two letters (country), three letters or digits (owner), seven digits (year and number).
pub fn is_valid_isrc(code: &str) -> bool {
    let bytes = code.as_bytes();
    bytes.len() == 12
        && bytes[..2].iter().all(u8::is_ascii_uppercase)
        && bytes[2..5]
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && bytes[5..].iter().all(u8::is_ascii_digit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcn_needs_its_check_digit() {
        assert!(is_valid_mcn("4006381333931"));
        assert!(!is_valid_mcn("4006381333932"));
        assert!(!is_valid_mcn("0000000000000"));
        assert!(!is_valid_mcn("400638133393"));
        assert!(!is_valid_mcn("40063813339x1"));
    }

    #[test]
    fn isrc_format() {
        assert!(is_valid_isrc("DEA120500017"));
        assert!(!is_valid_isrc("DEA12050001"));
        assert!(!is_valid_isrc("1EA120500017"));
        assert!(!is_valid_isrc("DEA12050001X"));
        assert!(!is_valid_isrc("000000000000"));
    }
}
