// SPDX-License-Identifier: MPL-2.0

//! String ABI types. These are the hkstring crate's, which every foundation
//! library that takes or returns strings shares.

pub use hkstring::{
    HkBytes, HkString, STRING_FLAG_EXTERNAL, STRING_FLAG_REFERENCE, STRING_FLAG_SLICE,
    StringHeader, StringHeaderLayout, fast_pass_header, make_string_header, string_header_fields,
};
