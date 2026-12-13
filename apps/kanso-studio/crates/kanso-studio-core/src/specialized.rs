//! Strict RGB input for the local swatch editor.
pub fn rgb(text: &str) -> Option<[u8; 3]> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    if digits.len() != 6 || !digits.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

#[test]
fn accepts_only_complete_rgb_values() {
    assert_eq!(rgb("#0bFA30"), Some([11, 250, 48]));
    assert_eq!(rgb("ffffff"), Some([255; 3]));
    for input in ["", "#123", "#ff00fg", "é1234", "+00000", "#12345678"] {
        assert_eq!(rgb(input), None);
    }
}
