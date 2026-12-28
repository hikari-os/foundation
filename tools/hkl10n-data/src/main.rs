// SPDX-License-Identifier: MPL-2.0

//! hkl10n-data converts ICU4X data to the `.hkdb` file libhkl10n reads. The
//! input is what `icu4x-datagen --format fs --syntax postcard` writes, and
//! `crates/hkl10n/src/data.rs` describes the layout of the output.
//!
//! ```text
//! hkl10n-data <datagen output dir> <out.hkdb> --icu4x <version> --cldr <version>
//! ```
//!
//! `--icu4x` is the ICU4X version that datagen was built from, since the
//! payloads are in that version's format. libhkl10n refuses data made for
//! another minor version.

use hkdb::{Builder, Item};
use icu_provider::marker::DataMarkerId;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hkl10n-data: {e}");
            ExitCode::FAILURE
        }
    }
}

const USAGE: &str =
    "usage: hkl10n-data <datagen output dir> <out.hkdb> --icu4x <version> --cldr <version>";

fn run(args: Vec<String>) -> Result<(), String> {
    let mut positional = Vec::new();
    let (mut icu4x, mut cldr) = (None, None);
    let mut args = args.into_iter();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--icu4x" => icu4x = args.next(),
            "--cldr" => cldr = args.next(),
            _ if a.starts_with('-') => return Err(USAGE.into()),
            _ => positional.push(a),
        }
    }
    let ([input, output], Some(icu4x), Some(cldr)) = (positional.as_slice(), icu4x, cldr) else {
        return Err(USAGE.into());
    };
    let input = Path::new(input);
    let manifest = std::fs::read_to_string(input.join("manifest.json")).map_err(|e| {
        format!(
            "{}: {e} (not icu4x-datagen --format fs output?)",
            input.display()
        )
    })?;
    if !manifest.contains("\"Postcard1\"") {
        return Err("the data must be postcard (icu4x-datagen --syntax postcard)".into());
    }
    let mut files = Vec::new();
    walk(input, &mut files).map_err(|e| format!("{}: {e}", input.display()))?;
    files.sort();

    let mut b = Builder::new();
    let set = |b: &mut Builder, key: &str, item: Item| {
        b.set(key, item).map_err(|e| format!("{key}: {e}"))
    };
    set(&mut b, "/hkl10n/format", Item::U64(1))?;
    set(&mut b, "/hkl10n/icu4x", Item::String(icu4x.clone()))?;
    set(&mut b, "/hkl10n/cldr", Item::String(cldr.clone()))?;
    let mut payloads = 0;
    for file in &files {
        let rel = file.strip_prefix(input).unwrap();
        let parts: Vec<&str> = rel.iter().map(|c| c.to_str().unwrap_or("")).collect();
        // <marker path>/vN.postcard (a singleton), or
        // <marker path>/vN/[<attributes>/]<locale>.postcard.
        let Some(v) = parts
            .iter()
            .position(|p| is_version(p.strip_suffix(".postcard").unwrap_or(p)))
        else {
            return Err(format!("{}: no version component", rel.display()));
        };
        let name: String = parts[..=v]
            .iter()
            .map(|p| title(p.strip_suffix(".postcard").unwrap_or(p)))
            .collect();
        let hash = hash_hex(&name)?;
        let key = match &parts[v + 1..] {
            [] => format!("/m/{hash}"),
            [locale] => format!("/m/{hash}/-/{}", locale_of(locale)?),
            [attributes, locale] => format!("/m/{hash}/{attributes}/{}", locale_of(locale)?),
            _ => return Err(format!("{}: unexpected layout", rel.display())),
        };
        let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
        set(&mut b, &key, Item::Bytes(bytes))?;
        set(
            &mut b,
            &format!("/hkl10n/markers/{hash}"),
            Item::String(name),
        )?;
        payloads += 1;
    }
    b.write(Path::new(output))
        .map_err(|e| format!("{output}: {e}"))?;
    eprintln!("hkl10n-data: {payloads} payloads → {output}");
    Ok(())
}

/// Collects every `.postcard` file under `dir`, at any depth.
fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            walk(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "postcard") {
            out.push(path);
        }
    }
    Ok(())
}

fn is_version(s: &str) -> bool {
    s.len() > 1 && s.starts_with('v') && s[1..].bytes().all(|b| b.is_ascii_digit())
}

/// Capitalizes a word: `likely` becomes `Likely`, `v1` becomes `V1`. Datagen
/// writes a marker's name, such as `LocaleLikelySubtagsLanguageV1`, split
/// into lower-case words, so each word needs its capital back.
fn title(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
        .unwrap_or_default()
}

fn locale_of(file: &str) -> Result<&str, String> {
    file.strip_suffix(".postcard")
        .ok_or_else(|| format!("{file}: not a .postcard file"))
}

/// The marker's ID hash, as ICU4X computes it from the name, in hex.
fn hash_hex(name: &str) -> Result<String, String> {
    let name: &'static str = Box::leak(name.to_owned().into_boxed_str());
    let id = DataMarkerId::from_name(name).map_err(|_| format!("{name}: not a marker name"))?;
    Ok(id
        .hashed()
        .to_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
