// SPDX-License-Identifier: MPL-2.0

//! A benchmark that reads the same ICU4X data two ways, as an ICU4X blob
//! and as libhkl10n's .hkdb file, through the same fallback adapter. Each
//! run of the process measures one provider:
//!
//!   hkl10n-bench blob|hkdb <file> <rounds>
//!
//! It prints one line with the time to open the file, the first pass and
//! its page faults, warm lookups, and making formatters, per item.

#[path = "../src/provider.rs"]
#[allow(dead_code)]
mod provider;

use icu_locale_core::Locale;
use icu_provider::buf::BufferMarker;
use icu_provider::prelude::*;
use provider::{Fallback, HkdbData};
use std::time::Instant;

fn faults() -> i64 {
    let mut u: libc::rusage = unsafe { core::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    u.ru_minflt as i64 + u.ru_majflt as i64
}

fn map(path: &str) -> &'static [u8] {
    use std::os::fd::AsRawFd;
    let file = std::fs::File::open(path).unwrap();
    let len = file.metadata().unwrap().len() as usize;
    let addr = unsafe { libc::mmap(core::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, file.as_raw_fd(), 0) };
    assert_ne!(addr, libc::MAP_FAILED);
    unsafe { core::slice::from_raw_parts(addr as *const u8, len) }
}

/// The locales to ask for. These are CLDR's modern locales, plus each one
/// again with an unknown region (en-ZZ), which has to fall back.
const LOCALES: &str = include_str!("locales.txt");

fn run<P: DynamicDataProvider<BufferMarker>>(name: &str, p: &P, open_ns: u128, rounds: usize) {
    let mut locales: Vec<Locale> = Vec::new();
    for l in LOCALES.split_whitespace() {
        let base: Locale = l.parse().unwrap();
        locales.push(base.clone());
        let mut zz = base.clone();
        if zz.id.region.is_none() {
            zz.id.region = Some("ZZ".parse().unwrap());
            locales.push(zz);
        }
    }
    let data_locales: Vec<DataLocale> = locales.iter().map(DataLocale::from).collect();
    let markers = [
        icu_plurals::provider::PluralsCardinalV1::INFO,
        icu_decimal::provider::DecimalSymbolsV1::INFO,
    ];
    let load = |found: &mut usize| {
        for dl in &data_locales {
            for m in markers {
                let req = DataRequest { id: DataIdentifierBorrowed::for_locale(dl), ..Default::default() };
                if let Ok(r) = p.load_data(m, req) {
                    *found += 1;
                    std::hint::black_box(r);
                }
            }
        }
    };
    let n = data_locales.len() * markers.len();
    let (f0, t0) = (faults(), Instant::now());
    let mut found = 0;
    load(&mut found);
    let first_ns = t0.elapsed().as_nanos();
    let first_faults = faults() - f0;
    let t0 = Instant::now();
    for _ in 0..rounds {
        load(&mut found);
    }
    let warm_ns = t0.elapsed().as_nanos() / (rounds * n) as u128;
    let t0 = Instant::now();
    let mut made = 0;
    for _ in 0..rounds.div_ceil(10) {
        for l in &locales {
            let plural = icu_plurals::PluralRules::try_new_cardinal_with_buffer_provider(p, l.into());
            let decimal = icu_decimal::DecimalFormatter::try_new_with_buffer_provider(p, l.into(), Default::default());
            made += plural.is_ok() as usize + decimal.is_ok() as usize;
            let _ = std::hint::black_box((plural, decimal));
        }
    }
    let make_ns = t0.elapsed().as_nanos() / (rounds.div_ceil(10) * locales.len()) as u128;
    println!(
        "{name}: open {open_ns} ns; first pass {} ns/lookup, {first_faults} faults ({n} lookups, {} found); warm {warm_ns} ns/lookup; plural rules + decimal formatter {make_ns} ns/locale ({made} made)",
        first_ns / n as u128,
        found / (rounds + 1)
    );
}

/// Counts the heap bytes allocated, to see what keeping a formatter costs.
struct Counting;
static ALLOCATED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        ALLOCATED.fetch_add(l.size(), std::sync::atomic::Ordering::Relaxed);
        unsafe { std::alloc::System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        ALLOCATED.fetch_sub(l.size(), std::sync::atomic::Ordering::Relaxed);
        unsafe { std::alloc::System.dealloc(p, l) }
    }
}
#[global_allocator]
static GLOBAL: Counting = Counting;

fn sizes<P: DynamicDataProvider<BufferMarker>>(p: &P) {
    use std::sync::atomic::Ordering::Relaxed;
    for tag in ["en", "de-CH", "ar-EG", "ru"] {
        let l: Locale = tag.parse().unwrap();
        let before = ALLOCATED.load(Relaxed);
        let plural = icu_plurals::PluralRules::try_new_cardinal_with_buffer_provider(p, (&l).into()).unwrap();
        let mid = ALLOCATED.load(Relaxed);
        let decimal = icu_decimal::DecimalFormatter::try_new_with_buffer_provider(p, (&l).into(), Default::default()).unwrap();
        let after = ALLOCATED.load(Relaxed);
        println!(
            "{tag}: PluralRules {} bytes + {} on the heap; DecimalFormatter {} bytes + {} on the heap",
            core::mem::size_of_val(&plural), mid - before, core::mem::size_of_val(&decimal), after - mid
        );
        drop((plural, decimal));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rounds: usize = args[3].parse().unwrap();
    match args[1].as_str() {
        "blob" => {
            let t0 = Instant::now();
            let blob = icu_provider_blob::BlobDataProvider::try_new_from_static_blob(map(&args[2])).unwrap();
            let open_ns = t0.elapsed().as_nanos();
            run("blob", &Fallback(blob), open_ns, rounds);
        }
        "hkdb" => {
            let t0 = Instant::now();
            let data = HkdbData::open(std::path::Path::new(&args[2])).unwrap();
            let open_ns = t0.elapsed().as_nanos();
            let p = Fallback(data);
            sizes(&p);
            run("hkdb", &p, open_ns, rounds);
        }
        _ => panic!("blob or hkdb"),
    }
}
