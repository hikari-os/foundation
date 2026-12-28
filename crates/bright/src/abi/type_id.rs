// SPDX-License-Identifier: MPL-2.0

//! Compile-time type ID derivation. A type ID is the UUIDv5 of a namespace
//! UUID and the type's canonical signature.
//!
//! Everything here is a `const fn`, so IDs can be computed at compile time by
//! hand-written code, by the `hkrt-macros` proc macros and (later) by code the
//! IDL compiler generates. All three must produce identical IDs for identical
//! signatures, so they share this one implementation.

use crate::abi::TypeId;
use crate::abi::object::TYPE_ID_NAMESPACE;

/// The ABI version of the foundation library (the runtime's, `hkrt`). The
/// signatures of the `Hikari.Foundation` types write it after their names,
/// as in `Hikari.Foundation.IObject@1`.
/// [`IObject::SIGNATURE`](crate::abi::object::IObject::SIGNATURE) writes it
/// out literally, so change both together.
pub const FOUNDATION_ABI_VERSION: u32 = 1;

/// The type ID for a canonical signature: `UUIDv5(TYPE_ID_NAMESPACE, signature)`
/// in RFC 4122 byte order.
pub const fn type_id_of(signature: &str) -> TypeId {
    uuid_v5(&TYPE_ID_NAMESPACE, signature.as_bytes())
}

/// UUIDv5 (RFC 4122 §4.3): SHA-1 of the namespace bytes followed by the name,
/// truncated to 16 bytes, with the version and variant bits set.
pub const fn uuid_v5(namespace: &TypeId, name: &[u8]) -> TypeId {
    finish_v5(sha1_concat(&namespace.bytes, name))
}

/// The type ID for a canonical signature given as pieces, which are hashed as
/// if concatenated: `type_id_of_parts(&["a", "b"]) == type_id_of("ab")`.
///
/// Generated code builds signatures this way from constants that may live in
/// other crates (for example `<T as AbiType>::SIGNATURE`), which cannot be
/// concatenated into one `&str` in a constant.
pub const fn type_id_of_parts(parts: &[&str]) -> TypeId {
    finish_v5(sha1_prefixed_parts(&TYPE_ID_NAMESPACE.bytes, parts))
}

/// The length of a type ID's text form ([`id_text`]).
pub const ID_TEXT_LEN: usize = 36;

/// A type ID as UUID text, lowercase and hyphenated
/// (`27ecfcfc-4f9a-4df5-bd9b-2315bed522c1`). This is how a derived
/// interface's canonical signature names its base, so generated code
/// computes it at compile time.
pub const fn id_text(id: &TypeId) -> [u8; ID_TEXT_LEN] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = [0u8; ID_TEXT_LEN];
    let (mut i, mut o) = (0, 0);
    while i < 16 {
        if i == 4 || i == 6 || i == 8 || i == 10 {
            out[o] = b'-';
            o += 1;
        }
        out[o] = HEX[(id.bytes[i] >> 4) as usize];
        out[o + 1] = HEX[(id.bytes[i] & 0xf) as usize];
        o += 2;
        i += 1;
    }
    out
}

/// [`id_text`]'s bytes as a string (they are always ASCII).
pub const fn id_text_str(text: &[u8; ID_TEXT_LEN]) -> &str {
    match core::str::from_utf8(text) {
        Ok(s) => s,
        Err(_) => panic!("type ID text is ASCII"),
    }
}

/// Truncates a SHA-1 digest to 16 bytes and sets the UUIDv5 version and
/// variant bits.
const fn finish_v5(digest: [u8; 20]) -> TypeId {
    let mut bytes = [0u8; 16];
    let mut i = 0;
    while i < 16 {
        bytes[i] = digest[i];
        i += 1;
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x50; // version 5
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    TypeId { bytes }
}

/// SHA-1 of a single byte string.
pub const fn sha1(data: &[u8]) -> [u8; 20] {
    sha1_concat(data, &[])
}

/// SHA-1 of the concatenation of `a` and `b`, without materialising it (const
/// code cannot allocate).
pub const fn sha1_concat(a: &[u8], b: &[u8]) -> [u8; 20] {
    let len = a.len() + b.len();
    // Message, then 0x80, then zeros, then the 64-bit big-endian bit length,
    // padded to a multiple of 64 bytes.
    let padded = (len + 8) / 64 * 64 + 64;

    let mut h = SHA1_INIT;
    let mut block = 0;
    while block < padded {
        let mut w = [0u32; 80];
        let mut t = 0;
        while t < 16 {
            let base = block + t * 4;
            w[t] = (padded_byte(a, b, len, padded, base) as u32) << 24
                | (padded_byte(a, b, len, padded, base + 1) as u32) << 16
                | (padded_byte(a, b, len, padded, base + 2) as u32) << 8
                | padded_byte(a, b, len, padded, base + 3) as u32;
            t += 1;
        }
        compress(&mut h, &mut w);
        block += 64;
    }

    digest_bytes(&h)
}

/// SHA-1 of `prefix` followed by every piece of `parts`, without
/// materialising the concatenation.
pub const fn sha1_prefixed_parts(prefix: &[u8], parts: &[&str]) -> [u8; 20] {
    let mut len = prefix.len();
    let mut p = 0;
    while p < parts.len() {
        len += parts[p].len();
        p += 1;
    }
    let padded = (len + 8) / 64 * 64 + 64;

    let mut h = SHA1_INIT;
    // Reading position: `part` is usize::MAX while still in `prefix`.
    let mut part = usize::MAX;
    let mut offset = 0;
    let mut i = 0; // index into the padded message
    while i < padded {
        let mut w = [0u32; 80];
        let mut t = 0;
        while t < 16 {
            let mut word = 0u32;
            let mut k = 0;
            while k < 4 {
                let byte = if i < len {
                    // Advance past exhausted pieces (including empty ones).
                    loop {
                        if part == usize::MAX {
                            if offset < prefix.len() {
                                break;
                            }
                            part = 0;
                            offset = 0;
                        } else if offset < parts[part].len() {
                            break;
                        } else {
                            part += 1;
                            offset = 0;
                        }
                    }
                    let b = if part == usize::MAX {
                        prefix[offset]
                    } else {
                        parts[part].as_bytes()[offset]
                    };
                    offset += 1;
                    b
                } else if i == len {
                    0x80
                } else if i >= padded - 8 {
                    ((len as u64).wrapping_mul(8)).to_be_bytes()[i - (padded - 8)]
                } else {
                    0
                };
                word = word << 8 | byte as u32;
                i += 1;
                k += 1;
            }
            w[t] = word;
            t += 1;
        }
        compress(&mut h, &mut w);
    }
    digest_bytes(&h)
}

const SHA1_INIT: [u32; 5] = [
    0x6745_2301,
    0xEFCD_AB89,
    0x98BA_DCFE,
    0x1032_5476,
    0xC3D2_E1F0,
];

/// One SHA-1 compression round over a block whose first 16 words are filled
/// in `w`.
const fn compress(h: &mut [u32; 5], w: &mut [u32; 80]) {
    let mut t = 16;
    while t < 80 {
        w[t] = (w[t - 3] ^ w[t - 8] ^ w[t - 14] ^ w[t - 16]).rotate_left(1);
        t += 1;
    }
    let (mut va, mut vb, mut vc, mut vd, mut ve) = (h[0], h[1], h[2], h[3], h[4]);
    t = 0;
    while t < 80 {
        let (f, k) = if t < 20 {
            ((vb & vc) | (!vb & vd), 0x5A82_7999)
        } else if t < 40 {
            (vb ^ vc ^ vd, 0x6ED9_EBA1)
        } else if t < 60 {
            ((vb & vc) | (vb & vd) | (vc & vd), 0x8F1B_BCDC)
        } else {
            (vb ^ vc ^ vd, 0xCA62_C1D6)
        };
        let temp = va
            .rotate_left(5)
            .wrapping_add(f)
            .wrapping_add(ve)
            .wrapping_add(k)
            .wrapping_add(w[t]);
        ve = vd;
        vd = vc;
        vc = vb.rotate_left(30);
        vb = va;
        va = temp;
        t += 1;
    }
    h[0] = h[0].wrapping_add(va);
    h[1] = h[1].wrapping_add(vb);
    h[2] = h[2].wrapping_add(vc);
    h[3] = h[3].wrapping_add(vd);
    h[4] = h[4].wrapping_add(ve);
}

const fn digest_bytes(h: &[u32; 5]) -> [u8; 20] {
    let mut out = [0u8; 20];
    let mut i = 0;
    while i < 5 {
        let word = h[i].to_be_bytes();
        out[i * 4] = word[0];
        out[i * 4 + 1] = word[1];
        out[i * 4 + 2] = word[2];
        out[i * 4 + 3] = word[3];
        i += 1;
    }
    out
}

/// Byte `i` of the padded message for `a ++ b`.
const fn padded_byte(a: &[u8], b: &[u8], len: usize, padded: usize, i: usize) -> u8 {
    if i < a.len() {
        a[i]
    } else if i < len {
        b[i - a.len()]
    } else if i == len {
        0x80
    } else if i >= padded - 8 {
        let bit_len = (len as u64).wrapping_mul(8);
        bit_len.to_be_bytes()[i - (padded - 8)]
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> [u8; 40] {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut out = [0u8; 40];
        for (i, b) in bytes.iter().enumerate() {
            out[i * 2] = DIGITS[(b >> 4) as usize];
            out[i * 2 + 1] = DIGITS[(b & 0xf) as usize];
        }
        out
    }

    #[test]
    fn sha1_known_vectors() {
        // FIPS 180 / RFC 3174 test vectors.
        assert_eq!(
            &hex(&sha1(b"")),
            b"da39a3ee5e6b4b0d3255bfef95601890afd80709"
        );
        assert_eq!(
            &hex(&sha1(b"abc")),
            b"a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            &hex(&sha1(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            b"84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
    }

    #[test]
    fn sha1_block_boundaries() {
        // Lengths around the 55/56/64-byte padding boundaries, checked against
        // the split form: sha1_concat must agree with sha1 for every split.
        let data = [0x5Au8; 130];
        for len in [0, 1, 55, 56, 57, 63, 64, 65, 119, 120, 128, 130] {
            let whole = sha1(&data[..len]);
            for split in [0, len / 2, len] {
                assert_eq!(sha1_concat(&data[..split], &data[split..len]), whole);
            }
        }
    }

    #[test]
    fn uuid_v5_known_vector() {
        // Python: uuid.uuid5(uuid.NAMESPACE_DNS, "www.example.com")
        //   == 2ed6657d-e927-568b-95e1-2665a8aea6a2
        let dns = TypeId {
            bytes: [
                0x6b, 0xa7, 0xb8, 0x10, 0x9d, 0xad, 0x11, 0xd1, 0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4,
                0x30, 0xc8,
            ],
        };
        let expected = [
            0x2e, 0xd6, 0x65, 0x7d, 0xe9, 0x27, 0x56, 0x8b, 0x95, 0xe1, 0x26, 0x65, 0xa8, 0xae,
            0xa6, 0xa2,
        ];
        assert_eq!(uuid_v5(&dns, b"www.example.com").bytes, expected);
    }

    #[test]
    fn parts_hash_as_if_concatenated() {
        const WHOLE: &str =
            "interface Hikari.Tests.ICalculator{add(i32,i32)->i32;negate(i32)->i32}";
        const PARTS: TypeId = type_id_of_parts(&[
            "interface ",
            "Hikari.Tests.ICalculator",
            "{",
            "add(",
            "i32",
            ",",
            "",
            "i32",
            ")->",
            "i32",
            ";negate(i32)->i32}",
        ]);
        assert_eq!(PARTS, type_id_of(WHOLE));
        assert_eq!(type_id_of_parts(&[]), type_id_of(""));
        assert_eq!(type_id_of_parts(&["", ""]), type_id_of(""));

        // Every split point, across block boundaries.
        let long = "x".repeat(150);
        for split in 0..=long.len() {
            let (a, b) = long.split_at(split);
            assert_eq!(
                type_id_of_parts(&[a, b]),
                type_id_of(&long),
                "split {split}"
            );
        }
    }

    #[test]
    fn computed_at_compile_time() {
        const ID: TypeId = type_id_of(crate::abi::object::IObject::SIGNATURE);
        assert_eq!(ID, crate::abi::object::IObject::ID);
    }
}
