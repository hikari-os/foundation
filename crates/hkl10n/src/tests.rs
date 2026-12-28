// SPDX-License-Identifier: MPL-2.0

//! Tests that run without locale data, so every locale behaves as root.
//! They cover parsing, formatting, selection, fallback, and the compiled-in
//! text functions.

use crate::locale::{self, Locale};
use crate::mf2::syntax::{self, Error as SyntaxError};
use crate::mf2::{Arg, Error, Message, Options};
use crate::text::{self, Case, Form};
use fixed_decimal::Decimal;

fn num(s: &str) -> Arg {
    Arg::Number(Decimal::try_from_str(s).unwrap())
}

fn fmt_with(source: &str, args: &[(&str, Arg)], isolate: bool) -> (String, Vec<Error>) {
    // No data in tests: every locale behaves as root.
    let locale = Locale::new("en").unwrap();
    let lookup = |name: &str| {
        args.iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.clone())
    };
    let mut errors = Vec::new();
    let out = Message::parse(source).format(&lookup, &locale, &Options { isolate }, &mut errors);
    (out, errors)
}

fn fmt(source: &str, args: &[(&str, Arg)]) -> String {
    fmt_with(source, args, false).0
}

#[test]
fn simple_messages() {
    assert_eq!(fmt("Hello, world!", &[]), "Hello, world!");
    assert_eq!(
        fmt("  leading space is text", &[]),
        "  leading space is text"
    );
    assert_eq!(
        fmt("Hello, {$name}!", &[("name", Arg::String("Ada".into()))]),
        "Hello, Ada!"
    );
    assert_eq!(fmt("{|literal|} and {42}", &[]), "literal and 42");
    assert_eq!(fmt("escapes: \\{ \\} \\| \\\\", &[]), "escapes: { } | \\");
    assert_eq!(
        fmt("dots . and @ and | are text", &[]),
        "dots . and @ and | are text"
    );
    assert_eq!(fmt("", &[]), "");
}

#[test]
fn numbers_as_root() {
    assert_eq!(fmt("{$n}", &[("n", num("1234567.891"))]), "1,234,567.891");
    assert_eq!(
        fmt("{$n :number}", &[("n", num("1234.56789"))]),
        "1,234.568"
    );
    assert_eq!(fmt("{$n :integer}", &[("n", num("2.5"))]), "2");
    assert_eq!(fmt("{$n :integer}", &[("n", num("3.5"))]), "4");
    assert_eq!(
        fmt("{$n :number minimumFractionDigits=2}", &[("n", num("3"))]),
        "3.00"
    );
    assert_eq!(
        fmt("{$n :number maximumFractionDigits=0}", &[("n", num("3.7"))]),
        "4"
    );
    assert_eq!(
        fmt("{$n :number minimumIntegerDigits=3}", &[("n", num("7"))]),
        "007"
    );
    assert_eq!(
        fmt("{$n :number useGrouping=never}", &[("n", num("12345"))]),
        "12345"
    );
    assert_eq!(
        fmt("{$n :number useGrouping=min2}", &[("n", num("1234"))]),
        "1234"
    );
    assert_eq!(
        fmt("{$n :number signDisplay=always}", &[("n", num("5"))]),
        "+5"
    );
    assert_eq!(
        fmt(
            "{$n :number maximumSignificantDigits=2}",
            &[("n", num("1234"))]
        ),
        "1,200"
    );
    assert_eq!(fmt("{-1.5e2 :number}", &[]), "-150");
    assert_eq!(fmt("{|12| :number}", &[]), "12");
    // Composition: options carry over.
    assert_eq!(
        fmt(
            ".local $x = {$n :number minimumFractionDigits=1} {{{$x :number}}}",
            &[("n", num("2"))]
        ),
        "2.0"
    );
}

#[test]
fn selection() {
    let m = ".input {$n :number}\n.match $n\n0 {{none}}\none {{one}}\n* {{{$n} items}}";
    assert_eq!(fmt(m, &[("n", num("0"))]), "none");
    // Root's plural rules: everything is "other".
    assert_eq!(fmt(m, &[("n", num("1"))]), "1 items");
    assert_eq!(fmt(m, &[("n", num("5"))]), "5 items");
    // Exact matches compare numerically, as shown.
    let m =
        ".input {$n :number minimumFractionDigits=1}\n.match $n\n1 {{exactly one}}\n* {{other}}";
    assert_eq!(fmt(m, &[("n", num("1"))]), "exactly one");
    let m = ".input {$s :string}\n.match $s\nmale {{he}}\nfemale {{she}}\n* {{they}}";
    assert_eq!(fmt(m, &[("s", Arg::String("female".into()))]), "she");
    assert_eq!(fmt(m, &[("s", Arg::String("other".into()))]), "they");
    // Two selectors: the earlier one decides first.
    let m = ".input {$a :string}\n.input {$b :string}\n.match $a $b\nx * {{x*}}\n* y {{*y}}\n* * {{**}}";
    assert_eq!(
        fmt(
            m,
            &[
                ("a", Arg::String("x".into())),
                ("b", Arg::String("y".into()))
            ]
        ),
        "x*"
    );
    assert_eq!(
        fmt(
            m,
            &[
                ("a", Arg::String("z".into())),
                ("b", Arg::String("y".into()))
            ]
        ),
        "*y"
    );
    // A failed selector matches only *.
    let (out, errors) = fmt_with(
        ".input {$n :number}\n.match $n\none {{one}}\n* {{other}}",
        &[],
        false,
    );
    assert_eq!(out, "other");
    assert!(errors.contains(&Error::UnresolvedVariable("n".into())));
}

#[test]
fn quoted_patterns_and_declarations() {
    assert_eq!(fmt("{{  kept  }}", &[]), "  kept  ");
    assert_eq!(fmt(".local $x = {|a b|} {{[{$x}]}}", &[]), "[a b]");
    assert_eq!(
        fmt(".local $x = {1 :number} .local $y = {$x} {{{$y}}}", &[]),
        "1"
    );
}

#[test]
fn fallbacks() {
    let (out, errors) = fmt_with("Hi {$who}", &[], false);
    assert_eq!(out, "Hi {$who}");
    assert_eq!(errors, vec![Error::UnresolvedVariable("who".into())]);
    let (out, errors) = fmt_with("{|x| :nope} {:nope}", &[], false);
    assert_eq!(out, "{|x|} {:nope}");
    assert_eq!(errors.len(), 2);
    let (out, _) = fmt_with("{|word| :number}", &[], false);
    assert_eq!(out, "{|word|}");
    let (out, _) = fmt_with(".local $x = {|a| :nope} {{{$x}}}", &[], false);
    assert_eq!(out, "{|a|}");
    let (out, errors) = fmt_with(
        "{$n :number minimumFractionDigits=many}",
        &[("n", num("1"))],
        false,
    );
    assert_eq!(out, "1");
    assert_eq!(
        errors,
        vec![Error::BadOption("minimumFractionDigits".into())]
    );
    // An invalid message formats as the fallback, whole.
    assert_eq!(fmt("unclosed {$x", &[]), "{\u{FFFD}}");
}

#[test]
fn markup_shows_nothing_in_strings() {
    assert_eq!(
        fmt("Click {#link href=|/x|}here{/link}{#br/}.", &[]),
        "Click here."
    );
}

#[test]
fn bidi_isolation() {
    let (out, _) = fmt_with(
        "Hi {$n}, {$c :number}",
        &[("n", Arg::String("Ada".into())), ("c", num("3"))],
        true,
    );
    assert_eq!(out, "Hi \u{2068}Ada\u{2069}, 3");
    let (out, _) = fmt_with("{|x| @u:dir=rtl}", &[], true);
    assert_eq!(out, "\u{2067}x\u{2069}");
}

#[test]
fn syntax_errors() {
    use SyntaxError::*;
    let err = |s: &str| syntax::parse(s).unwrap_err();
    assert!(matches!(err("{"), Syntax(_)));
    assert!(matches!(err("}"), Syntax(_)));
    assert!(matches!(err("{$x :}"), Syntax(_)));
    assert!(matches!(err(".local x = {1} {{}}"), Syntax(_)));
    assert!(matches!(err("{01}"), Syntax(_)));
    assert!(matches!(err("{{a}} trailing"), Syntax(_)));
    assert!(matches!(err(".input {|lit|} {{}}"), Syntax(_)));
    assert_eq!(
        err(".input {$n :number} .match $n one {{1}}"),
        MissingFallbackVariant
    );
    assert_eq!(
        err(".input {$n :number} .match $n one two {{1}} * {{x}}"),
        VariantKeyMismatch
    );
    assert_eq!(err(".match $n * {{x}}"), MissingSelectorAnnotation);
    assert_eq!(
        err(".input {$n :number} .match $n * {{x}} * {{y}}"),
        DuplicateVariant
    );
    assert_eq!(
        err(".local $x = {1} .local $x = {2} {{}}"),
        DuplicateDeclaration("x".into())
    );
    assert_eq!(
        err(".local $x = {$y} .input {$y} {{}}"),
        DuplicateDeclaration("y".into())
    );
    assert_eq!(
        err("{1 :number minimumFractionDigits=1 minimumFractionDigits=2}"),
        DuplicateOptionName("minimumFractionDigits".into())
    );
    // Valid.
    assert!(syntax::parse(".input {$n :number}.match $n\n1{{a}}*{{b}}").is_ok());
    assert!(syntax::parse("{$x :ns:fn opt=$y @attr @a=|v|}").is_ok());
    assert!(syntax::parse("{\u{200E}$x\u{200E}}").is_ok());
}

#[test]
fn locales() {
    assert_eq!(locale::canonicalize("EN-us").as_deref(), Some("en-US"));
    assert_eq!(
        locale::canonicalize("zh_hant_tw").as_deref(),
        Some("zh-Hant-TW")
    );
    assert_eq!(locale::canonicalize("not a tag"), None);
    assert_eq!(locale::negotiate(&["de-CH", "en"], &["en", "de"]), Some(1));
    assert_eq!(locale::negotiate(&["fr", "en"], &["de", "en-US"]), Some(1));
    assert_eq!(locale::negotiate(&["fr"], &["de", "en"]), None);
    assert_eq!(locale::negotiate(&["en-AU"], &["en-US", "en-001"]), Some(1));
    assert_eq!(
        locale::negotiate(&["sr-Latn"], &["sr-Cyrl", "sr-Latn-RS"]),
        Some(1)
    );
    use crate::mf2::Context;
    assert!(Locale::new("ar").unwrap().rtl());
    assert!(Locale::new("az-Arab").unwrap().rtl());
    assert!(!Locale::new("en").unwrap().rtl());
}

#[test]
fn text_functions() {
    assert_eq!(text::normalize(Form::Nfc, "e\u{301}"), "\u{e9}");
    assert_eq!(text::normalize(Form::Nfd, "\u{e9}"), "e\u{301}");
    assert_eq!(text::normalize(Form::Nfkc, "\u{fb01}"), "fi");
    assert!(text::is_normalized(Form::Nfc, "\u{e9}"));
    assert!(!text::is_normalized(Form::Nfd, "\u{e9}"));
    assert_eq!(text::map_case(Case::Upper, "straße", None), "STRASSE");
    let tr = Locale::new("tr").unwrap();
    assert_eq!(
        text::map_case(Case::Upper, "i", Some(&tr.tag.id)),
        "\u{130}"
    );
    assert_eq!(
        text::map_case(Case::Lower, "I", Some(&tr.tag.id)),
        "\u{131}"
    );
    assert_eq!(text::map_case(Case::Fold, "Straße", None), "strasse");
    let s = "e\u{301}👍🏽🇩🇪!";
    let mut at = 0;
    let mut clusters = Vec::new();
    while at < s.len() {
        let next = text::next_grapheme(s, at);
        clusters.push(&s[at..next]);
        at = next;
    }
    assert_eq!(clusters, vec!["e\u{301}", "👍🏽", "🇩🇪", "!"]);
}
