// SPDX-License-Identifier: MPL-2.0

//! Tests of the reader, on the fixture and on damaged copies of it. The
//! fixture, `fixtures/sample.hkmf`, is written by the SDK's `hkmf-write`
//! from its sample document.

use crate::{Error, Manifest};

const CORE: &str = "urn:hikari:manifest:1";
const DEV: &str = "urn:hikari:manifest:development:1";
const VENDOR: &str = "https://example.com/widgets";

const SAMPLE: &[u8] = include_bytes!("../fixtures/sample.hkmf");

/// Recomputes the checksum after a test changes the bytes.
fn reseal(bytes: &mut [u8]) {
    let checksum = crate::fnv1a64(&bytes[24..]);
    bytes[16..24].copy_from_slice(&checksum.to_le_bytes());
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn put_u32(bytes: &mut [u8], at: usize, v: u32) {
    bytes[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// Where element `i`'s record starts.
fn element_at(bytes: &[u8], i: usize) -> usize {
    let strings = u32_at(bytes, 24) as usize;
    let namespaces = u32_at(bytes, 28) as usize;
    44 + (strings + 1) * 4 + namespaces * 8 + i * 24
}

#[test]
fn the_fixture_is_aligned_and_whole() {
    assert_eq!(SAMPLE.len() % 4, 0);
    assert_eq!(u32_at(SAMPLE, 12) as usize, SAMPLE.len());
}

#[test]
fn views_walk_the_tree() {
    let manifest = Manifest::parse(SAMPLE).unwrap();
    assert_eq!(
        manifest.namespaces().collect::<Vec<_>>(),
        [(CORE, ""), (VENDOR, "w"), (DEV, "dev")]
    );
    let root = manifest.root();
    assert!(root.is(Some(CORE), "Library"));
    assert_eq!(root.attribute(None, "name"), Some("Example.Widgets"));
    assert_eq!(root.attribute(Some(CORE), "name"), None);
    assert_eq!(root.next_sibling(), None);

    let children: Vec<_> = root.children().collect();
    assert_eq!(children.len(), 3);
    // Skipping `Classes`' subtree lands on its next sibling.
    assert!(children[1].is(Some(VENDOR), "Palette"));
    assert_eq!(children[1].text(), Some("blue & <green>"));
    assert!(children[2].is(Some(DEV), "FrameworkPath"));
    assert_eq!(children[0].next_sibling(), Some(children[1].index()));
    assert_eq!(children[2].next_sibling(), None);
    assert_eq!(root.first_child(), Some(1));
    assert_eq!(root.descendant_count(), manifest.element_count() - 1);

    let classes: Vec<_> = children[0]
        .children()
        .map(|c| c.attribute(None, "name").unwrap())
        .collect();
    assert_eq!(
        classes,
        ["Example.Widgets.Button", "Example.Widgets.Slider"]
    );
    let slider = children[0].children().nth(1).unwrap();
    // An attribute of a vocabulary the reader doesn't know is still visible.
    let attributes: Vec<_> = slider
        .attributes()
        .map(|a| (a.namespace, a.local_name))
        .collect();
    assert_eq!(attributes, [(None, "name"), (Some(VENDOR), "theme")]);
    assert!(slider.children().next().is_none());
    assert_eq!(slider.first_child(), None);
    assert_eq!(slider.next_sibling(), None);
}

#[test]
fn parse_rejects_damage() {
    let good = SAMPLE.to_vec();
    let parse = |bytes: &[u8]| Manifest::parse(bytes).map(|_| ());

    assert_eq!(parse(b"nope"), Err(Error::BadMagic));
    assert_eq!(parse(&good[..30]), Err(Error::Truncated));
    assert_eq!(parse(&good[..good.len() - 4]), Err(Error::Truncated));

    let mut bytes = good.clone();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    assert_eq!(parse(&bytes), Err(Error::BadChecksum));

    let mut bytes = good.clone();
    bytes[8] = 2;
    assert_eq!(parse(&bytes), Err(Error::UnsupportedVersion(2)));

    let mut bytes = good.clone();
    bytes[10] = 1;
    assert_eq!(parse(&bytes), Err(Error::UnsupportedFlags(1)));

    // Padding after the manifest (an ELF note's, say) is ignored.
    let mut padded = good.clone();
    padded.extend_from_slice(&[0xAA; 8]);
    parse(&padded).unwrap();

    // The root's subtree must cover every element.
    let mut bytes = good.clone();
    let root = element_at(&bytes, 0);
    let descendants = u32_at(&bytes, root + 20);
    put_u32(&mut bytes, root + 20, descendants - 1);
    reseal(&mut bytes);
    assert_eq!(parse(&bytes), Err(Error::BadStructure));

    // A child's subtree can't reach past its parent's. Here the last class
    // claims the next element, Palette, which is its parent's sibling.
    let mut bytes = good.clone();
    let class = element_at(&bytes, 3);
    put_u32(&mut bytes, class + 20, 1);
    reseal(&mut bytes);
    assert_eq!(parse(&bytes), Err(Error::BadStructure));

    // Attributes are stored in element order.
    let mut bytes = good.clone();
    let classes = element_at(&bytes, 1);
    put_u32(&mut bytes, classes + 12, 0);
    reseal(&mut bytes);
    assert_eq!(parse(&bytes), Err(Error::BadStructure));

    // Indices stay inside their tables.
    let mut bytes = good.clone();
    put_u32(&mut bytes, root + 4, 10_000);
    reseal(&mut bytes);
    assert_eq!(parse(&bytes), Err(Error::BadIndex));

    // Text on an element with children.
    let mut bytes = good.clone();
    put_u32(&mut bytes, root + 8, 0);
    reseal(&mut bytes);
    assert_eq!(parse(&bytes), Err(Error::MixedContent));
}

/// Damage anywhere is reported and never panics. This tries every
/// single-byte change, resealed so the checksum doesn't catch it first.
#[test]
fn no_single_byte_change_panics() {
    for at in 0..SAMPLE.len() {
        for flip in [0x01, 0x80, 0xFF] {
            let mut bytes = SAMPLE.to_vec();
            bytes[at] ^= flip;
            if at >= 24 {
                reseal(&mut bytes);
            }
            if let Ok(m) = Manifest::parse(&bytes) {
                // Whatever parses can be walked.
                for i in 0..m.element_count() {
                    let e = m.element(i).unwrap();
                    let _ = (e.text(), e.attributes().count(), e.children().count());
                }
            }
        }
    }
}
