//! Deterministic randomness.
//!
//! A reducer may be replayed, so nothing here reads the OS or a clock. Both generators are `StdRng` seeded
//! from the reducer timestamp, like `ctx.rng()` in the Rust SDK.

use std::cell::RefCell;

use rand::{RngCore, SeedableRng, rngs::StdRng};

// Keeps the interpreter's own draws (hash seeds, ...) from shifting the numbers a reducer sees.
const INTERNAL_STREAM: u64 = 0x5DB5_7DB0_9E37_79B9;

thread_local! {
    static USER: RefCell<StdRng> = RefCell::new(StdRng::seed_from_u64(0));
    static INTERNAL: RefCell<StdRng> = RefCell::new(StdRng::seed_from_u64(INTERNAL_STREAM));
}

pub fn reseed(timestamp_micros: u64) {
    USER.with_borrow_mut(|rng| *rng = StdRng::seed_from_u64(timestamp_micros));
    INTERNAL.with_borrow_mut(|rng| *rng = StdRng::seed_from_u64(timestamp_micros ^ INTERNAL_STREAM));
}

pub fn next_user_u64() -> u64 {
    USER.with_borrow_mut(|rng| rng.next_u64())
}

/// Backend for `getrandom`, which RustPython uses internally.
#[unsafe(no_mangle)]
unsafe extern "Rust" fn __getrandom_v03_custom(dest: *mut u8, len: usize) -> Result<(), getrandom::Error> {
    // SAFETY: getrandom passes a valid, writable buffer of `len` bytes.
    let buf = unsafe { core::slice::from_raw_parts_mut(dest, len) };
    INTERNAL.with_borrow_mut(|rng| rng.fill_bytes(buf));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_timestamp_gives_same_stream() {
        reseed(42);
        let first = [next_user_u64(), next_user_u64()];
        reseed(42);
        assert_eq!(first, [next_user_u64(), next_user_u64()]);
    }

    #[test]
    fn user_stream_matches_the_sdk_generator() {
        reseed(7);
        assert_eq!(next_user_u64(), StdRng::seed_from_u64(7).next_u64());
    }

    #[test]
    fn interpreter_draws_do_not_move_the_user_stream() {
        reseed(9);
        let expected = next_user_u64();
        reseed(9);
        INTERNAL.with_borrow_mut(|rng| rng.next_u64());
        assert_eq!(next_user_u64(), expected);
    }
}
