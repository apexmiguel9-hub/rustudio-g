//! Diagnostic pass logging, enabled by `RUSTUDIO_PASS_LOG=1`.
//!
//! A driver that dies mid-frame gives no useful error, so the only way to see
//! what it choked on is to write every pipeline build and render pass to the
//! log and look at the last line before the device is lost. Logging stops after
//! `FRAME_CAP` frames so a healthy run doesn't flood logcat.

use std::sync::atomic::{AtomicU64, Ordering};

/// Frames logged so far; the renderer bumps this once per frame.
pub static FRAME: AtomicU64 = AtomicU64::new(0);

/// How many frames are logged before the tracing goes quiet.
pub const FRAME_CAP: u64 = 200;

pub fn pass(args: std::fmt::Arguments<'_>) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("RUSTUDIO_PASS_LOG").is_some())
        && FRAME.load(Ordering::Relaxed) < FRAME_CAP
    {
        eprintln!("[pass f{}] {}", FRAME.load(Ordering::Relaxed), args);
    }
}
