#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpecialWord {
    Infinity,
    NotANumber,
}

pub(crate) fn split_sign(text: &str) -> (bool, &str) {
    if let Some(rest) = text.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = text.strip_prefix('+') {
        (false, rest)
    } else {
        (false, text)
    }
}

pub(crate) fn special_word(unsigned_text: &str) -> Option<SpecialWord> {
    if unsigned_text.eq_ignore_ascii_case("infinity") || unsigned_text.eq_ignore_ascii_case("inf") {
        Some(SpecialWord::Infinity)
    } else if unsigned_text.eq_ignore_ascii_case("nan") {
        Some(SpecialWord::NotANumber)
    } else {
        None
    }
}
