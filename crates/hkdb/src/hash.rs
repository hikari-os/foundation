// SPDX-License-Identifier: MPL-2.0

//! The hash and checksum functions the format uses. They are written out
//! here so the crate doesn't need a dependency for them.

/// 32-bit FNV-1a. The index hashes the bytes of each full path with it.
pub const fn fnv1a(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 2_166_136_261;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u32;
        hash = hash.wrapping_mul(16_777_619);
        i += 1;
    }
    hash
}

/// 128-bit FNV-1a. Writers derive a file's content ID from its bytes with
/// it.
pub fn fnv1a_128(bytes: &[u8]) -> u128 {
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013B;
    let mut hash: u128 = 0x6C62_272E_07BB_0142_62B8_2175_6295_C58D;
    for &b in bytes {
        hash ^= u128::from(b);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

/// CRC-32C's table (reflected polynomial 0x82F63B78), built at compile time.
const CRC32C_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0x82F6_3B78 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
};

/// CRC-32C (Castagnoli) of `bytes`. It goes a byte at a time, which is
/// enough because the files that get their checksum verified are small. A
/// slicing or SSE4.2/ARMv8 CRC version can replace it if a profile ever
/// shows the need.
#[allow(dead_code, reason = "only the tests check against it so far")]
pub fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc = CRC32C_TABLE[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

/// A file's checksum, which is the CRC-32C of the whole file with the
/// checksum field counted as zero. `file` must be at least a header long.
pub fn file_checksum(file: &[u8]) -> u32 {
    use crate::format::CHECKSUM_OFFSET as AT;
    let mut crc = !0u32;
    for (i, &b) in file.iter().enumerate() {
        let b = if (AT..AT + 4).contains(&i) { 0 } else { b };
        crc = CRC32C_TABLE[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a_matches_the_reference_values() {
        assert_eq!(fnv1a(b""), 0x811C_9DC5);
        assert_eq!(fnv1a(b"a"), 0xE40C_292C);
        assert_eq!(fnv1a(b"foobar"), 0xBF9C_F968);
    }

    #[test]
    fn fnv1a_128_matches_the_reference_values() {
        assert_eq!(fnv1a_128(b""), 0x6C62_272E_07BB_0142_62B8_2175_6295_C58D);
        assert_eq!(fnv1a_128(b"a"), 0xD228_CB69_6F1A_8CAF_7891_2B70_4E4A_8964);
        assert_eq!(
            fnv1a_128(b"foobar"),
            0x343E_1662_793C_64BF_6F0D_3597_BA44_6F18
        );
    }

    #[test]
    fn crc32c_matches_the_reference_values() {
        // RFC 3720 (iSCSI), appendix B.4.
        assert_eq!(crc32c(b"123456789"), 0xE306_9283);
        assert_eq!(crc32c(&[0u8; 32]), 0x8A91_36AA);
        assert_eq!(crc32c(&[0xFFu8; 32]), 0x62A8_AB43);
    }

    #[test]
    fn the_checksum_field_counts_as_zero() {
        let mut file = [7u8; 80];
        let sum = file_checksum(&file);
        file[12..16].copy_from_slice(&sum.to_le_bytes());
        assert_eq!(file_checksum(&file), sum);
        file[12..16].fill(0);
        assert_eq!(crc32c(&file), sum);
    }
}
