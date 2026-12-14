//! Transliteration for export names (ADR-021 B12 amendment, item 4). `slugify` runs every title and
//! group name through [`transliterate`] before its ASCII filter, so a Ukrainian title becomes a
//! readable leaf (`переранжування` → `pereranzhuvannia`) instead of the fallback `job`.
//!
//! The tables, pinned:
//! - **Ukrainian** by the national table of 2010 (Cabinet of Ministers Resolution No. 55, 27 Jan
//!   2010). Five letters have a second form: є ye/ie, ї yi/i, й y/i, ю yu/iu, я ya/ia — the first at
//!   a **word start**, the second elsewhere. A word starts at the start of the text or after a
//!   character that is neither a letter nor an apostrophe, so a digit starts a word (`4я` → `4ya`)
//!   and an apostrophe does not (`Знам'янка` → `znamianka`). `зг` is `zgh` (г after з is `gh`), so it
//!   never reads as `zh` (ж). The soft sign ь and the apostrophes (U+0027, U+2019, U+02BC) are
//!   **deleted**, not turned into a separator.
//! - **Russian-only letters**: ы y, э e, ё io, ъ deleted (the shared letters keep their Ukrainian
//!   values: г h, и y, е e).
//! - **Sub- and superscript digits** → the digits (`(DMF)₂` → `(DMF)2`).
//! - **Greek** letters → their English names (α alpha … ω omega, final ς sigma, and the micro sign µ
//!   U+00B5 mu).
//!
//! Upper-case letters map like their lower-case ones (the output is lower case; `slugify` lowercases
//! anyway). Every other character passes through unchanged, for `slugify`'s filter to turn into a
//! separator — this function makes no promise about its output's alphabet; `slugify` does.

/// The apostrophes the Ukrainian table deletes: ASCII `'`, the right single quote `’`, the modifier
/// letter apostrophe `ʼ`.
const APOSTROPHES: [char; 3] = ['\u{0027}', '\u{2019}', '\u{02BC}'];

/// `text` with every Cyrillic, Greek and sub-/superscript-digit character replaced per the module's
/// tables; everything else unchanged.
pub fn transliterate(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut previous: Option<char> = None;
    for ch in text.chars() {
        let word_start = previous.is_none_or(|p| !p.is_alphabetic() && !APOSTROPHES.contains(&p));
        let after_z = previous.is_some_and(|p| p == 'з' || p == 'З');
        match map_char(ch, word_start, after_z) {
            Some(mapped) => out.push_str(mapped),
            None => out.push(ch),
        }
        previous = Some(ch);
    }
    out
}

/// The replacement for one character, or `None` to keep it. `""` deletes it.
fn map_char(ch: char, word_start: bool, after_z: bool) -> Option<&'static str> {
    if APOSTROPHES.contains(&ch) {
        return Some("");
    }
    let lower = ch.to_lowercase().next().unwrap_or(ch);
    let either = |start: &'static str, inside: &'static str| Some(if word_start { start } else { inside });
    match lower {
        // Ukrainian (2010 national table).
        'а' => Some("a"),
        'б' => Some("b"),
        'в' => Some("v"),
        'г' => Some(if after_z { "gh" } else { "h" }),
        'ґ' => Some("g"),
        'д' => Some("d"),
        'е' => Some("e"),
        'є' => either("ye", "ie"),
        'ж' => Some("zh"),
        'з' => Some("z"),
        'и' => Some("y"),
        'і' => Some("i"),
        'ї' => either("yi", "i"),
        'й' => either("y", "i"),
        'к' => Some("k"),
        'л' => Some("l"),
        'м' => Some("m"),
        'н' => Some("n"),
        'о' => Some("o"),
        'п' => Some("p"),
        'р' => Some("r"),
        'с' => Some("s"),
        'т' => Some("t"),
        'у' => Some("u"),
        'ф' => Some("f"),
        'х' => Some("kh"),
        'ц' => Some("ts"),
        'ч' => Some("ch"),
        'ш' => Some("sh"),
        'щ' => Some("shch"),
        'ь' => Some(""),
        'ю' => either("yu", "iu"),
        'я' => either("ya", "ia"),
        // Russian-only letters.
        'ы' => Some("y"),
        'э' => Some("e"),
        'ё' => Some("io"),
        'ъ' => Some(""),
        // Greek (lower-cased above, so Δ is δ); the micro sign is its own code point.
        'α' => Some("alpha"),
        'β' => Some("beta"),
        'γ' => Some("gamma"),
        'δ' => Some("delta"),
        'ε' => Some("epsilon"),
        'ζ' => Some("zeta"),
        'η' => Some("eta"),
        'θ' => Some("theta"),
        'ι' => Some("iota"),
        'κ' => Some("kappa"),
        'λ' => Some("lambda"),
        'μ' | 'µ' => Some("mu"),
        'ν' => Some("nu"),
        'ξ' => Some("xi"),
        'ο' => Some("omicron"),
        'π' => Some("pi"),
        'ρ' => Some("rho"),
        'σ' | 'ς' => Some("sigma"),
        'τ' => Some("tau"),
        'υ' => Some("upsilon"),
        'φ' => Some("phi"),
        'χ' => Some("chi"),
        'ψ' => Some("psi"),
        'ω' => Some("omega"),
        // Superscript and subscript digits.
        '⁰' | '₀' => Some("0"),
        '¹' | '₁' => Some("1"),
        '²' | '₂' => Some("2"),
        '³' | '₃' => Some("3"),
        '⁴' | '₄' => Some("4"),
        '⁵' | '₅' => Some("5"),
        '⁶' | '₆' => Some("6"),
        '⁷' | '₇' => Some("7"),
        '⁸' | '₈' => Some("8"),
        '⁹' | '₉' => Some("9"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_five_letters_with_two_forms_take_the_first_at_a_word_start() {
        assert_eq!(transliterate("яма зая"), "yama zaia");
        assert_eq!(transliterate("юшка крюк"), "yushka kriuk");
        assert_eq!(transliterate("єнот моє"), "yenot moie");
        assert_eq!(transliterate("їжак мої"), "yizhak moi");
        assert_eq!(transliterate("йод мій"), "yod mii");
        assert_eq!(transliterate("4я"), "4ya", "a digit is not a letter: я after it starts a word");
        assert_eq!(transliterate("Я-Ю"), "ya-yu", "upper case, and after a hyphen");
    }

    #[test]
    fn apostrophes_and_the_soft_sign_are_deleted_and_do_not_start_a_word() {
        for apostrophe in ['\'', '’', 'ʼ'] {
            assert_eq!(transliterate(&format!("Знам{apostrophe}янка")), "znamianka", "{apostrophe:?}");
        }
        assert_eq!(transliterate("сіль"), "sil");
        assert_eq!(transliterate("сьюзі"), "siuzi", "ь is a letter: ю after it is inside the word");
    }

    #[test]
    fn zgh_and_the_rest_of_the_table() {
        assert_eq!(transliterate("Згорани розгон"), "zghorany rozghon");
        assert_eq!(transliterate("абвгґдежзиіклмнопрстуфхцчшщ"), "abvhgdezhzyiklmnoprstufkhtschshshch");
        assert_eq!(transliterate("ыэёъ"), "yeio");
    }

    #[test]
    fn greek_and_sub_superscript_digits() {
        assert_eq!(transliterate("αβγδΔπσςμµω"), "alphabetagammadeltadeltapisigmasigmamumuomega");
        assert_eq!(transliterate("H₂O ⁰¹²³⁴⁵⁶⁷⁸⁹ ₀₁₂₃₄₅₆₇₈₉"), "H2O 0123456789 0123456789");
    }

    #[test]
    fn everything_else_passes_through() {
        assert_eq!(transliterate("TI·K⁺(DMF)-H16 a/b→c"), "TI·K⁺(DMF)-H16 a/b→c");
    }
}
