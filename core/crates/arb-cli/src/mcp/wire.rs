use serde_json::Value;

/// Deserialize a wire frame while preserving exact 64-bit integers, including decimal and
/// exponent notation. Serde's ordinary JSON representation remains unchanged for other IPC.
/// Numbers left in floating representation must never be coerced into integer arguments.
pub(super) fn parse_wire_json(text: &str) -> serde_json::Result<Value> {
    use std::sync::LazyLock;
    static TOKENS: LazyLock<regex_lite::Regex> = LazyLock::new(|| {
        regex_lite::Regex::new(r#""(?:[^"\\]|\\.)*"|-?[0-9][0-9eE.+-]*"#).expect("JSON tokens")
    });
    let mut canonical = String::new();
    let mut copied = 0;
    for token in TOKENS.find_iter(text) {
        let raw = token.as_str();
        if raw.starts_with('"') || (raw != "-0" && !raw.contains(['.', 'e', 'E'])) {
            continue;
        }
        // Validate the original spelling before replacing it. IgnoredAny skips the JSON
        // number lexically, so no f64 conversion or exponent-sized allocation is involved.
        serde_json::from_str::<serde::de::IgnoredAny>(raw)?;
        if let Some(integer) = decimal_integer(raw) {
            canonical.push_str(&text[copied..token.start()]);
            canonical.push_str(&integer.to_string());
            copied = token.end();
        }
    }
    if copied == 0 {
        return serde_json::from_str(text);
    }
    canonical.push_str(&text[copied..]);
    serde_json::from_str(&canonical)
}

/// Converts a validated decimal spelling only if its mathematical value is an integer in
/// i64 or u64. Strip trailing zeroes before applying the exponent to avoid intermediate overflow.
fn decimal_integer(raw: &str) -> Option<i128> {
    let digits = raw.strip_prefix('-').unwrap_or(raw);
    let (mantissa, exponent) = digits.split_once(['e', 'E']).unwrap_or((digits, "0"));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let coefficient = format!("{whole}{fraction}");
    let significant = coefficient.trim_start_matches('0');
    if significant.is_empty() {
        return Some(0);
    }
    let digits = significant.trim_end_matches('0');
    let trailing = significant.len() - digits.len();
    let zeros = i128::from(exponent.parse::<i64>().ok()?) + i128::try_from(trailing).ok()?
        - i128::try_from(fraction.len()).ok()?;
    if zeros < 0 || i128::try_from(digits.len()).ok()? + zeros > 20 {
        return None;
    }
    let magnitude = digits.parse::<i128>().ok()? * 10_i128.pow(u32::try_from(zeros).ok()?);
    let signed = if raw.starts_with('-') {
        -magnitude
    } else {
        magnitude
    };
    (i128::from(i64::MIN)..=i128::from(u64::MAX))
        .contains(&signed)
        .then_some(signed)
}
