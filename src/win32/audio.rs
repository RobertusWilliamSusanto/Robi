use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};

use super::wide_null;

/// Plays the system notification chime asynchronously without fallback beep or UI blocking.
pub fn play_notification_chime() {
    let alias = wide_null("SystemNotification");
    // SAFETY: SND_ALIAS | SND_ASYNC returns immediately; SND_NODEFAULT avoids harsh fallback beep.
    let _ = unsafe {
        PlaySoundW(
            PCWSTR(alias.as_ptr()),
            None,
            SND_ALIAS | SND_ASYNC | SND_NODEFAULT,
        )
    };
}
