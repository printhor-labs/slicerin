//! No photo may make the import panic.
//!
//! # References
//!
//! - [Fuzzing](https://en.wikipedia.org/wiki/Fuzzing)

#![no_main]

use libfuzzer_sys::fuzz_target;
use slicerin_formats::photo;

fuzz_target!(|bytes: &[u8]| {
    let _ = photo::is_photo(bytes);
    let _ = photo::read(bytes);
});
