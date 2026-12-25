//! `learning/feedback/turkish-letters.ts`: Turkish letters read as their ASCII ones.
//!
//! One code unit in, one code unit out, so an index found in the folded text points at the same
//! place in the original.

/// `foldTurkishLetters(text)`.
pub fn fold_turkish_letters(text: &str) -> String {
    text.chars()
        .map(|letter| match letter {
            'ı' => 'i',
            'İ' => 'I',
            'ş' => 's',
            'Ş' => 'S',
            'ğ' => 'g',
            'Ğ' => 'G',
            'ü' => 'u',
            'Ü' => 'U',
            'ö' => 'o',
            'Ö' => 'O',
            'ç' => 'c',
            'Ç' => 'C',
            other => other,
        })
        .collect()
}
