// SPDX-License-Identifier: MPL-2.0

#[macro_export]
macro_rules! colored {
    ($code:literal, $text:expr) => {
        ::core::format_args!("\x1b[{}m{}\x1b[0m", $code, $text)
    };

    ($first:literal, $($rest:literal),+, $text:expr) => {
        ::core::format_args!(
            "\x1b[{};{}m{}\x1b[0m",
            $first,
            concat!($($rest,)*),
            $text
        )
    };
}
