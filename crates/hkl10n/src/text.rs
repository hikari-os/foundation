// SPDX-License-Identifier: MPL-2.0

//! Text: normalization, case mapping and grapheme clusters. These use only
//! compiled-in data, so they work without the system data file.

use icu_casemap::CaseMapper;
use icu_locale_core::LanguageIdentifier;
use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use icu_segmenter::GraphemeClusterSegmenter;
use std::borrow::Cow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Nfc,
    Nfd,
    Nfkc,
    Nfkd,
}

pub fn normalize(form: Form, s: &str) -> Cow<'_, str> {
    match form {
        Form::Nfc => ComposingNormalizerBorrowed::new_nfc().normalize(s),
        Form::Nfkc => ComposingNormalizerBorrowed::new_nfkc().normalize(s),
        Form::Nfd => DecomposingNormalizerBorrowed::new_nfd().normalize(s),
        Form::Nfkd => DecomposingNormalizerBorrowed::new_nfkd().normalize(s),
    }
}

pub fn is_normalized(form: Form, s: &str) -> bool {
    match form {
        Form::Nfc => ComposingNormalizerBorrowed::new_nfc().is_normalized(s),
        Form::Nfkc => ComposingNormalizerBorrowed::new_nfkc().is_normalized(s),
        Form::Nfd => DecomposingNormalizerBorrowed::new_nfd().is_normalized(s),
        Form::Nfkd => DecomposingNormalizerBorrowed::new_nfkd().is_normalized(s),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    Lower,
    Upper,
    /// Case folding, for case-insensitive comparison. Not for display.
    Fold,
}

/// Full case mapping. A `language` applies that language's rules, such as
/// the Turkish and Azeri dotted i, the Lithuanian dot above and Greek upper
/// case. `None` applies no language's rules.
pub fn map_case<'s>(case: Case, s: &'s str, language: Option<&LanguageIdentifier>) -> Cow<'s, str> {
    let und = LanguageIdentifier::UNKNOWN;
    let language = language.unwrap_or(&und);
    let cm = CaseMapper::new();
    match case {
        Case::Lower => cm.lowercase_to_string(s, language),
        Case::Upper => cm.uppercase_to_string(s, language),
        Case::Fold => cm.fold_string(s),
    }
}

/// The end of the grapheme cluster that starts at byte `start` of `s`,
/// which must be a cluster boundary. Returns `s.len()` when `start` is the
/// end of the string.
pub fn next_grapheme(s: &str, start: usize) -> usize {
    let rest = &s[start..];
    GraphemeClusterSegmenter::new()
        .segment_str(rest)
        .find(|&b| b > 0)
        .map_or(s.len(), |b| start + b)
}
