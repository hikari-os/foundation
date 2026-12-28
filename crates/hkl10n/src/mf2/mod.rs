// SPDX-License-Identifier: MPL-2.0

//! MessageFormat 2. Messages are kept as MF2 source text everywhere, in
//! string tables and across the ABI. [`syntax`] parses that text and
//! [`format`] formats it.

pub mod format;
pub mod syntax;

pub use format::{Arg, Context, Error, Grouping, Options};

/// A parsed message. It holds either a valid message or the reason it isn't
/// one, in which case it formats as `{�}`.
#[derive(Debug, Clone)]
pub struct Message {
    parsed: Result<syntax::Message, syntax::Error>,
}

impl Message {
    pub fn parse(source: &str) -> Message {
        Message {
            parsed: syntax::parse(source),
        }
    }

    pub fn error(&self) -> Option<&syntax::Error> {
        self.parsed.as_ref().err()
    }

    pub fn format(
        &self,
        args: &dyn Fn(&str) -> Option<Arg>,
        cx: &dyn Context,
        options: &Options,
        errors: &mut Vec<Error>,
    ) -> String {
        format::format(&self.parsed, args, cx, options, errors)
    }
}
