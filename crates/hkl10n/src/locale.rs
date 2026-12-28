// SPDX-License-Identifier: MPL-2.0

//! Locales: BCP 47 tags, canonicalization, negotiation, and [`Locale`],
//! which is a locale together with its formatters. A formatter is made on
//! first use from the system data file. Without that file it behaves as the
//! root locale does.

use crate::data::{self, debug};
use crate::mf2::{self, Grouping};
use fixed_decimal::Decimal;
use icu_decimal::DecimalFormatter;
use icu_decimal::options::{DecimalFormatterOptions, GroupingStrategy};
use icu_locale::{LocaleCanonicalizer, LocaleDirectionality};
use icu_locale_core::Locale as Tag;
use icu_locale_fallback::{LocaleFallbackConfig, LocaleFallbacker};
use icu_plurals::{PluralCategory, PluralRules};
use std::sync::OnceLock;

/// Parses a BCP 47 language tag or a Unicode locale identifier. The latter
/// is UTS #35's, which also allows `_` between subtags, as in POSIX's
/// `en_US`.
pub fn parse(tag: &str) -> Option<Tag> {
    if tag.contains('_') {
        Tag::try_from_str(&tag.replace('_', "-")).ok()
    } else {
        Tag::try_from_str(tag).ok()
    }
}

/// The canonical form of a tag. Subtag case and order are always fixed.
/// CLDR's aliases (`iw` becomes `he`, `sh` becomes `sr-Latn`) are applied
/// only when the system data file is there.
pub fn canonicalize(tag: &str) -> Option<String> {
    let mut locale = parse(tag)?;
    if let Some(c) = canonicalizer() {
        c.canonicalize(&mut locale);
    }
    Some(locale.to_string())
}

/// The alias canonicalizer, made once. `None` without the system data
/// file.
fn canonicalizer() -> Option<&'static LocaleCanonicalizer> {
    static C: OnceLock<Option<LocaleCanonicalizer>> = OnceLock::new();
    C.get_or_init(|| {
        data::data()?;
        LocaleCanonicalizer::try_new_extended_with_buffer_provider(&data::Provider)
            .inspect_err(|e| debug!("no locale canonicalization: {e}"))
            .ok()
    })
    .as_ref()
}

/// The locales a tag falls back through, most specific first, starting
/// with the tag and leaving out `und`. `de-CH` gives `de-CH`, `de`, and
/// `sr-Latn-ME` gives `sr-Latn-ME`, `sr-Latn`, `sr`. CLDR's parent locales
/// apply, so `en-AU` falls back to `en-001` before `en`.
fn fallbacks(tag: &Tag) -> Vec<String> {
    let mut out = Vec::new();
    let fallbacker = LocaleFallbacker::new().for_config(LocaleFallbackConfig::default());
    let mut iter = fallbacker.fallback_for(tag.into());
    while !iter.get().is_unknown() {
        out.push(iter.get().to_string());
        iter.step();
    }
    out
}

/// Picks which of `available`, a bundle's languages, to use for a user
/// whose preferences are `preferred`, most wanted first.
///
/// Each preference is tried in turn. It matches a locale in `available`
/// that it falls back to (`de-CH` matches `de`), or failing that one that
/// falls back to it (`en` matches `en-US`). Returns the index of the match,
/// or `None` if no preference matches.
pub fn negotiate(preferred: &[&str], available: &[&str]) -> Option<usize> {
    let available: Vec<Option<Vec<String>>> = available
        .iter()
        .map(|a| parse(a).map(|t| fallbacks(&t)))
        .collect();
    for p in preferred {
        let Some(p) = parse(p) else { continue };
        let chain = fallbacks(&p);
        for c in &chain {
            if let Some(i) = available
                .iter()
                .position(|a| a.as_ref().is_some_and(|a| a.first() == Some(c)))
            {
                return Some(i);
            }
        }
        // Look for something more specific than the preference, but not
        // another region's parent locale. en-001 for en is fine and en-GB
        // for en-US is not, so chain[0] has to be in the candidate's chain.
        if let Some(i) = available
            .iter()
            .position(|a| a.as_ref().is_some_and(|a| a.contains(&chain[0])))
        {
            return Some(i);
        }
    }
    None
}

/// A locale, with the formatters it uses. It is immutable, and any number
/// of threads may use it.
pub struct Locale {
    pub tag: Tag,
    pub canonical: String,
    cardinal: OnceLock<Option<PluralRules>>,
    ordinal: OnceLock<Option<PluralRules>>,
    decimal: [OnceLock<Option<DecimalFormatter>>; 4],
    rtl: OnceLock<bool>,
}

impl Locale {
    pub fn new(tag: &str) -> Option<Locale> {
        let canonical = canonicalize(tag)?;
        let tag = parse(&canonical)?;
        Some(Locale {
            tag,
            canonical,
            cardinal: OnceLock::new(),
            ordinal: OnceLock::new(),
            decimal: Default::default(),
            rtl: OnceLock::new(),
        })
    }

    /// The one `Locale` the process keeps for a tag's canonical form. It is
    /// made on first use and kept, so its formatters are made once however
    /// often callers ask.
    ///
    /// Nothing is ever evicted, because formatters are small. Their data is
    /// borrowed from the mapped file: `PluralRules` is 128 bytes and
    /// `DecimalFormatter` is 96, and neither allocates.
    pub fn shared(tag: &str) -> Option<std::sync::Arc<Locale>> {
        use std::collections::HashMap;
        use std::sync::{Arc, Mutex};
        static ALL: OnceLock<Mutex<HashMap<String, Arc<Locale>>>> = OnceLock::new();
        let canonical = canonicalize(tag)?;
        let all = ALL.get_or_init(Default::default);
        let mut all = all.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(l) = all.get(&canonical) {
            return Some(l.clone());
        }
        let l = Arc::new(Locale::new(&canonical)?);
        all.insert(canonical, l.clone());
        Some(l)
    }

    /// The locale's plural rules, made on first use. `None` without the system
    /// data file, or if making them failed.
    fn plural_rules(&self, ordinal: bool) -> Option<&PluralRules> {
        let (cell, kind) = if ordinal {
            (&self.ordinal, "ordinal")
        } else {
            (&self.cardinal, "cardinal")
        };
        cell.get_or_init(|| {
            data::data()?;
            let prefs = (&self.tag).into();
            let rules = if ordinal {
                PluralRules::try_new_ordinal_with_buffer_provider(&data::Provider, prefs)
            } else {
                PluralRules::try_new_cardinal_with_buffer_provider(&data::Provider, prefs)
            };
            rules
                .inspect_err(|e| debug!("{}: no {kind} plural rules: {e}", self.canonical))
                .ok()
        })
        .as_ref()
    }

    /// The locale's number formatter for a grouping, made on first use. `None`
    /// without the system data file, or if making it failed.
    fn decimal_formatter(&self, grouping: Grouping) -> Option<&DecimalFormatter> {
        let (index, strategy) = match grouping {
            Grouping::Auto => (0, GroupingStrategy::Auto),
            Grouping::Always => (1, GroupingStrategy::Always),
            Grouping::Never => (2, GroupingStrategy::Never),
            Grouping::Min2 => (3, GroupingStrategy::Min2),
        };
        self.decimal[index]
            .get_or_init(|| {
                data::data()?;
                let mut options = DecimalFormatterOptions::default();
                options.grouping_strategy = Some(strategy);
                DecimalFormatter::try_new_with_buffer_provider(
                    &data::Provider,
                    (&self.tag).into(),
                    options,
                )
                .inspect_err(|e| debug!("{}: no number formatting: {e}", self.canonical))
                .ok()
            })
            .as_ref()
    }
}

/// CLDR's keyword for a category.
fn keyword(c: PluralCategory) -> &'static str {
    match c {
        PluralCategory::Zero => "zero",
        PluralCategory::One => "one",
        PluralCategory::Two => "two",
        PluralCategory::Few => "few",
        PluralCategory::Many => "many",
        PluralCategory::Other => "other",
    }
}

/// Formats a number the way CLDR's root locale does: ASCII digits, `-`,
/// `.`, and a `,` every three digits. Grouping starts at four digits, or at
/// five with `Min2`.
fn format_root(n: &Decimal, grouping: Grouping) -> String {
    let s = n.to_string();
    let (sign, rest) = match s.as_bytes().first() {
        Some(b'-' | b'+') => s.split_at(1),
        _ => ("", s.as_str()),
    };
    let (int, frac) = rest
        .split_once('.')
        .map_or((rest, None), |(i, f)| (i, Some(f)));
    let group = match grouping {
        Grouping::Never => false,
        Grouping::Min2 => int.len() >= 5,
        Grouping::Auto | Grouping::Always => int.len() >= 4,
    };
    let mut out = String::from(sign);
    for (i, c) in int.chars().enumerate() {
        if group && i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    out
}

/// Languages that are written right to left by default. This is used when
/// there is no data to say. The tag's script is checked first.
const RTL_LANGUAGES: &[&str] = &[
    "ar", "arc", "ckb", "dv", "fa", "he", "ks", "lrc", "mzn", "nqo", "ps", "sd", "syr", "ug", "ur",
    "yi",
];
const RTL_SCRIPTS: &[&str] = &[
    "Adlm", "Arab", "Hebr", "Mand", "Nkoo", "Rohg", "Samr", "Syrc", "Thaa", "Yezi",
];

impl mf2::Context for Locale {
    fn plural(&self, n: &Decimal, ordinal: bool) -> &'static str {
        self.plural_rules(ordinal)
            .map_or("other", |r| keyword(r.category_for(n)))
    }

    fn format_number(&self, n: &Decimal, grouping: Grouping) -> String {
        match self.decimal_formatter(grouping) {
            Some(f) => f.format_to_string(n),
            None => format_root(n, grouping),
        }
    }

    fn rtl(&self) -> bool {
        *self.rtl.get_or_init(|| {
            let id = &self.tag.id;
            if let Some(script) = id.script {
                return RTL_SCRIPTS.contains(&script.as_str());
            }
            static D: OnceLock<Option<LocaleDirectionality>> = OnceLock::new();
            let d = D.get_or_init(|| {
                data::data()?;
                LocaleDirectionality::try_new_extended_with_buffer_provider(&data::Provider).ok()
            });
            if let Some(d) = d {
                return d.is_right_to_left(id);
            }
            RTL_LANGUAGES.contains(&id.language.as_str())
        })
    }
}
