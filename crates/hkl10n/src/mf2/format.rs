// SPDX-License-Identifier: MPL-2.0

//! Formatting a [`Message`] to a string. This implements MF2's resolution,
//! selection and fallback (Unicode LDML 47, part 9, "Formatting"), with the
//! functions `:string`, `:number` and `:integer`.
//!
//! Formatting never fails. Anything that goes wrong is recorded as an
//! [`Error`], and the part that failed is shown in MF2's fallback
//! representation (`{$name}`, `{|literal|}`, `{:function}`). A message that
//! isn't valid formats as `{�}`.

use super::syntax::{self, Body, Declaration, Expression, Key, Message, Operand, Part, Pattern};
use fixed_decimal::{Decimal, SignDisplay, SignedRoundingMode, UnsignedRoundingMode};

/// What formatting needs of a locale.
pub trait Context {
    /// The plural category of a number as it will be shown. The result is
    /// one of CLDR's keywords: "zero", "one", "two", "few", "many" or
    /// "other".
    fn plural(&self, n: &Decimal, ordinal: bool) -> &'static str;
    /// A number as the locale writes it.
    fn format_number(&self, n: &Decimal, grouping: Grouping) -> String;
    /// Whether the locale is written right to left.
    fn rtl(&self) -> bool;
}

/// An argument's value.
#[derive(Debug, Clone)]
pub enum Arg {
    String(String),
    Number(Decimal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grouping {
    Auto,
    Always,
    Never,
    Min2,
}

/// What went wrong while formatting. The output is still a string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The message isn't valid MF2.
    Invalid(syntax::Error),
    UnresolvedVariable(String),
    UnknownFunction(String),
    /// An operand its function can't use, such as `:number` of a word.
    BadOperand(String),
    /// An option value a function can't use. It was ignored.
    BadOption(String),
    /// A selector that failed, so only `*` matched it.
    BadSelector,
    /// A key `:number` can't compare, because it is neither a number nor a
    /// plural keyword.
    BadVariantKey(String),
}

pub struct Options {
    /// Isolate placeholders with Unicode bidi controls (MF2's "default"
    /// strategy).
    pub isolate: bool,
}

/// Formats `message` with `args`. If the message isn't valid, the result is
/// its fallback.
pub fn format(
    message: &Result<Message, syntax::Error>,
    args: &dyn Fn(&str) -> Option<Arg>,
    cx: &dyn Context,
    options: &Options,
    errors: &mut Vec<Error>,
) -> String {
    let message = match message {
        Ok(m) => m,
        Err(e) => {
            errors.push(Error::Invalid(e.clone()));
            return "{\u{FFFD}}".to_owned();
        }
    };
    let mut f = Formatter {
        cx,
        args,
        isolate: options.isolate,
        errors,
        locals: Vec::new(),
    };
    for d in &message.declarations {
        let value = f.resolve(d.expression(), matches!(d, Declaration::Input { .. }));
        f.locals.push((d.name().to_owned(), value));
    }
    let pattern = match &message.body {
        Body::Pattern(p) => p,
        Body::Matcher {
            selectors,
            variants,
        } => {
            let selected = f.select(selectors, variants);
            &variants[selected].pattern
        }
    };
    f.pattern(pattern)
}

#[derive(Debug, Clone)]
enum Value {
    /// An argument or literal with no function. It is a string, or a number
    /// that is formatted as `:number` would format it.
    Plain(Arg),
    String(String),
    Number(Number),
    /// Resolution failed, and this formats as its fallback.
    Fallback,
}

#[derive(Debug, Clone)]
struct Resolved {
    value: Value,
    /// MF2's fallback representation.
    fallback: String,
    /// The direction `u:dir` gave: `Some(true)` is right to left and
    /// `Some(false)` is left to right.
    dir: Option<bool>,
}

#[derive(Debug, Clone)]
struct Number {
    /// The operand's value, before the options.
    value: Decimal,
    integer: bool,
    select: Select,
    min_int: i16,
    min_frac: Option<i16>,
    max_frac: Option<i16>,
    min_sig: Option<i16>,
    max_sig: Option<i16>,
    grouping: Grouping,
    sign: SignDisplay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Select {
    Plural,
    Ordinal,
    Exact,
}

impl Number {
    fn new(value: Decimal, integer: bool) -> Number {
        Number {
            value,
            integer,
            select: Select::Plural,
            min_int: 1,
            min_frac: None,
            max_frac: None,
            min_sig: None,
            max_sig: None,
            grouping: Grouping::Auto,
            sign: SignDisplay::Auto,
        }
    }

    /// The value as it is shown, which is rounded and padded. Rounding is
    /// half to even, as in ICU.
    fn shown(&self) -> Decimal {
        let half_even = SignedRoundingMode::Unsigned(UnsignedRoundingMode::HalfEven);
        let mut d = self.value.clone();
        if self.integer {
            d.round_with_mode(0, half_even);
            d.absolute.trim_end();
        } else if self.min_sig.is_some() || self.max_sig.is_some() {
            if let Some(max) = self.max_sig
                && !d.absolute.is_zero()
            {
                let top = d.absolute.nonzero_magnitude_start();
                d.round_with_mode(top - max + 1, half_even);
            }
            d.absolute.trim_end();
            if let Some(min) = self.min_sig {
                let top = if d.absolute.is_zero() {
                    0
                } else {
                    d.absolute.nonzero_magnitude_start()
                };
                d.absolute.pad_end(top - min + 1);
            }
        } else {
            let min = self.min_frac.unwrap_or(0);
            let max = self.max_frac.unwrap_or(3).max(min);
            d.round_with_mode(-max, half_even);
            d.absolute.trim_end();
            d.absolute.pad_end(-min);
        }
        d.absolute.pad_start(self.min_int.max(1));
        d.apply_sign_display(self.sign);
        d
    }
}

struct Formatter<'a> {
    cx: &'a dyn Context,
    args: &'a dyn Fn(&str) -> Option<Arg>,
    isolate: bool,
    errors: &'a mut Vec<Error>,
    locals: Vec<(String, Resolved)>,
}

/// A literal's fallback representation: quoted with `|`, with `|` and `\`
/// escaped.
fn literal_fallback(s: &str) -> String {
    let mut out = String::from("|");
    for c in s.chars() {
        if c == '|' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('|');
    out
}

impl Formatter<'_> {
    /// Resolves a variable, looking at local declarations before the arguments.
    /// An unknown name records an error and resolves to its fallback.
    fn variable(&mut self, name: &str) -> Resolved {
        if let Some((_, r)) = self.locals.iter().rev().find(|(n, _)| n == name) {
            return r.clone();
        }
        let fallback = format!("${name}");
        match (self.args)(name) {
            Some(arg) => Resolved {
                value: Value::Plain(arg),
                fallback,
                dir: None,
            },
            None => {
                self.errors.push(Error::UnresolvedVariable(name.to_owned()));
                Resolved {
                    value: Value::Fallback,
                    fallback,
                    dir: None,
                }
            }
        }
    }

    fn operand(&mut self, operand: &Operand) -> Resolved {
        match operand {
            Operand::Variable(v) => self.variable(v),
            Operand::Literal(s) => Resolved {
                value: Value::Plain(Arg::String(s.clone())),
                fallback: literal_fallback(s),
                dir: None,
            },
        }
    }

    /// An option's value as a string, which is how `:number` takes all of
    /// its options.
    fn option(&mut self, value: &Operand) -> Option<String> {
        let r = self.operand(value);
        match r.value {
            Value::Plain(Arg::String(s)) | Value::String(s) => Some(s),
            Value::Plain(Arg::Number(d)) => Some(d.to_string()),
            Value::Number(n) => Some(n.shown().to_string()),
            Value::Fallback => None,
        }
    }

    /// Resolves an expression: its operand, then its function if it has one.
    /// Errors are recorded, and the result is then a fallback.
    fn resolve(&mut self, e: &Expression, _input: bool) -> Resolved {
        let mut r = match &e.operand {
            Some(o) => self.operand(o),
            None => Resolved {
                value: Value::Plain(Arg::String(String::new())),
                fallback: String::new(),
                dir: None,
            },
        };
        let dir = e
            .attributes
            .iter()
            .find(|a| a.name == "u:dir")
            .and_then(|a| match a.value.as_deref() {
                Some("rtl") => Some(true),
                Some("ltr") => Some(false),
                _ => None,
            });
        if let Some(d) = dir {
            r.dir = Some(d);
        }
        let Some(function) = &e.function else {
            return r;
        };
        if e.operand.is_none() {
            r.fallback = format!(":{}", function.name);
        }
        if matches!(r.value, Value::Fallback) {
            return r;
        }
        match function.name.as_str() {
            "string" => {
                let s = match &r.value {
                    Value::Plain(Arg::String(s)) | Value::String(s) => s.clone(),
                    Value::Plain(Arg::Number(d)) => d.to_string(),
                    Value::Number(n) => n.shown().to_string(),
                    Value::Fallback => unreachable!(),
                };
                r.value = Value::String(s);
                r
            }
            name @ ("number" | "integer") => {
                let integer = name == "integer";
                let mut n = match &r.value {
                    Value::Number(n) => {
                        // The operand is already a formatted number, and
                        // its options carry over.
                        let mut n = n.clone();
                        n.integer |= integer;
                        n
                    }
                    Value::Plain(Arg::Number(d)) => Number::new(d.clone(), integer),
                    Value::Plain(Arg::String(s)) | Value::String(s)
                        if syntax::is_number_literal(s) =>
                    {
                        match Decimal::try_from_str(&expand_exponent(s)) {
                            Ok(d) => Number::new(d, integer),
                            Err(_) => return self.bad_operand(r),
                        }
                    }
                    _ => return self.bad_operand(r),
                };
                for (option, value) in &function.options {
                    if option == "select" && matches!(value, Operand::Variable(_)) {
                        // This option has to be a literal, because it is
                        // the translator's choice.
                        self.errors.push(Error::BadOption(option.clone()));
                        continue;
                    }
                    let Some(v) = self.option(value) else {
                        continue;
                    };
                    if !self.number_option(&mut n, option, &v) {
                        self.errors.push(Error::BadOption(option.clone()));
                    }
                }
                r.value = Value::Number(n);
                r
            }
            other => {
                self.errors.push(Error::UnknownFunction(other.to_owned()));
                r.value = Value::Fallback;
                r
            }
        }
    }

    /// Records a bad operand and turns `r` into its fallback.
    fn bad_operand(&mut self, mut r: Resolved) -> Resolved {
        self.errors.push(Error::BadOperand(r.fallback.clone()));
        r.value = Value::Fallback;
        r
    }

    /// Applies one `:number` option. Returns false if its value isn't
    /// valid.
    fn number_option(&mut self, n: &mut Number, option: &str, v: &str) -> bool {
        let digits = |max: i16| v.parse::<i16>().ok().filter(|d| (0..=max).contains(d));
        match option {
            "select" => match v {
                "plural" => n.select = Select::Plural,
                "ordinal" => n.select = Select::Ordinal,
                "exact" => n.select = Select::Exact,
                _ => return false,
            },
            "minimumIntegerDigits" => match digits(99) {
                Some(d) => n.min_int = d,
                None => return false,
            },
            "minimumFractionDigits" => match digits(100) {
                Some(d) => n.min_frac = Some(d),
                None => return false,
            },
            "maximumFractionDigits" => match digits(100) {
                Some(d) => n.max_frac = Some(d),
                None => return false,
            },
            "minimumSignificantDigits" => match digits(21).filter(|d| *d >= 1) {
                Some(d) => n.min_sig = Some(d),
                None => return false,
            },
            "maximumSignificantDigits" => match digits(21).filter(|d| *d >= 1) {
                Some(d) => n.max_sig = Some(d),
                None => return false,
            },
            "useGrouping" => match v {
                "auto" => n.grouping = Grouping::Auto,
                "always" => n.grouping = Grouping::Always,
                "never" => n.grouping = Grouping::Never,
                "min2" => n.grouping = Grouping::Min2,
                _ => return false,
            },
            "signDisplay" => match v {
                "auto" => n.sign = SignDisplay::Auto,
                "always" => n.sign = SignDisplay::Always,
                "exceptZero" => n.sign = SignDisplay::ExceptZero,
                "negative" => n.sign = SignDisplay::Negative,
                "never" => n.sign = SignDisplay::Never,
                _ => return false,
            },
            // Accepted, with only their default behaviour so far.
            "notation" => return v == "standard",
            "numberingSystem" | "compactDisplay" => {}
            // Unknown options are ignored, since MF2 lets implementations
            // add options to a function.
            _ => {}
        }
        true
    }

    /// The index of the selected variant.
    fn select(&mut self, selectors: &[String], variants: &[syntax::Variant]) -> usize {
        // For each selector, its keys in order of preference.
        let mut preferences: Vec<Option<Vec<String>>> = Vec::new();
        for (i, s) in selectors.iter().enumerate() {
            let r = self.variable(s);
            let keys: Vec<&str> = variants
                .iter()
                .filter_map(|v| match &v.keys[i] {
                    Key::Literal(k) => Some(k.as_str()),
                    Key::Star => None,
                })
                .collect();
            preferences.push(self.matches(&r, &keys));
        }
        let mut best: Option<(Vec<usize>, usize)> = None;
        'variants: for (index, v) in variants.iter().enumerate() {
            let mut rank = Vec::with_capacity(selectors.len());
            for (key, prefs) in v.keys.iter().zip(&preferences) {
                let len = prefs.as_ref().map_or(0, Vec::len);
                match key {
                    Key::Star => rank.push(len),
                    Key::Literal(k) => {
                        match prefs.as_ref().and_then(|p| p.iter().position(|x| x == k)) {
                            Some(pos) => rank.push(pos),
                            None => continue 'variants,
                        }
                    }
                }
            }
            if best.as_ref().is_none_or(|(b, _)| rank < *b) {
                best = Some((rank, index));
            }
        }
        // The variant whose keys are all `*` always matches, and the data
        // model requires there to be one.
        best.map_or(variants.len() - 1, |(_, i)| i)
    }

    /// The keys a selector's value matches, most preferred first. Returns
    /// `None` if the value can't select.
    fn matches(&mut self, r: &Resolved, keys: &[&str]) -> Option<Vec<String>> {
        match &r.value {
            Value::String(s) => Some(
                keys.iter()
                    .filter(|k| *k == s)
                    .map(|k| k.to_string())
                    .collect(),
            ),
            Value::Number(n) => {
                let shown = n.shown();
                let mut exact = shown.clone();
                exact.absolute.trim_end();
                let exact = exact.to_string();
                let mut out = Vec::new();
                for k in keys {
                    if syntax::is_number_literal(k) {
                        if let Ok(mut d) = Decimal::try_from_str(&expand_exponent(k)) {
                            d.absolute.trim_end();
                            if d.to_string() == exact {
                                out.push(k.to_string());
                            }
                        }
                    } else if !matches!(*k, "zero" | "one" | "two" | "few" | "many" | "other") {
                        self.errors.push(Error::BadVariantKey(k.to_string()));
                    }
                }
                if n.select != Select::Exact {
                    let category = self.cx.plural(&shown, n.select == Select::Ordinal);
                    if keys.contains(&category) {
                        out.push(category.to_owned());
                    }
                }
                Some(out)
            }
            Value::Plain(_) | Value::Fallback => {
                self.errors.push(Error::BadSelector);
                None
            }
        }
    }

    fn pattern(&mut self, pattern: &Pattern) -> String {
        let rtl = self.cx.rtl();
        let mut out = String::new();
        for part in pattern {
            match part {
                Part::Text(t) => out.push_str(t),
                // Markup shows nothing when formatting to a string.
                Part::Markup(_) => {}
                Part::Expression(e) => {
                    let r = self.resolve(e, false);
                    let (text, dir) = match &r.value {
                        Value::Fallback => (format!("{{{}}}", r.fallback), r.dir),
                        Value::String(s) | Value::Plain(Arg::String(s)) => (s.clone(), r.dir),
                        Value::Plain(Arg::Number(d)) => {
                            let n = Number::new(d.clone(), false);
                            (
                                self.cx.format_number(&n.shown(), n.grouping),
                                r.dir.or(Some(rtl)),
                            )
                        }
                        Value::Number(n) => (
                            self.cx.format_number(&n.shown(), n.grouping),
                            r.dir.or(Some(rtl)),
                        ),
                    };
                    if e.operand.is_none()
                        && e.function.is_some()
                        && !matches!(r.value, Value::Fallback)
                    {
                        // A function with no operand has nothing to show.
                        if text.is_empty() {
                            continue;
                        }
                    }
                    if !self.isolate {
                        out.push_str(&text);
                        continue;
                    }
                    match dir {
                        Some(false) if !rtl => out.push_str(&text),
                        Some(false) => {
                            out.push('\u{2066}');
                            out.push_str(&text);
                            out.push('\u{2069}');
                        }
                        Some(true) => {
                            out.push('\u{2067}');
                            out.push_str(&text);
                            out.push('\u{2069}');
                        }
                        None => {
                            out.push('\u{2068}');
                            out.push_str(&text);
                            out.push('\u{2069}');
                        }
                    }
                }
            }
        }
        out
    }
}

/// Rewrites a number literal without its exponent, because fixed_decimal
/// doesn't read exponents.
pub fn expand_exponent(s: &str) -> String {
    let Some(e) = s.find(['e', 'E']) else {
        return s.to_owned();
    };
    let (mantissa, exponent) = (&s[..e], &s[e + 1..]);
    let Ok(exponent) = exponent.parse::<i32>() else {
        return s.to_owned();
    };
    let (negative, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => (true, m),
        None => (false, mantissa),
    };
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{int}{frac}");
    // The decimal point is after `point` digits.
    let point = int.len() as i32 + exponent.clamp(-400, 400);
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if point <= 0 {
        out.push_str("0.");
        out.extend(core::iter::repeat_n('0', (-point) as usize));
        out.push_str(&digits);
    } else if point as usize >= digits.len() {
        out.push_str(&digits);
        out.extend(core::iter::repeat_n('0', point as usize - digits.len()));
    } else {
        out.push_str(&digits[..point as usize]);
        out.push('.');
        out.push_str(&digits[point as usize..]);
    }
    out
}
