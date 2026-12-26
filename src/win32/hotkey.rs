use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, VK_SPACE,
};

pub const HOTKEY_TOGGLE_EXPAND: i32 = 1;
pub const HOTKEY_TOGGLE_SLEEP: i32 = 2;
pub const HOTKEY_QUICK_ASK: i32 = 3;
pub const HOTKEY_TOGGLE_GAMING: i32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyAction {
    ToggleExpand,
    ToggleSleep,
    QuickAsk,
    ToggleGaming,
}

impl HotkeyAction {
    pub fn from_id(id: i32) -> Option<Self> {
        match id {
            HOTKEY_TOGGLE_EXPAND => Some(Self::ToggleExpand),
            HOTKEY_TOGGLE_SLEEP => Some(Self::ToggleSleep),
            HOTKEY_QUICK_ASK => Some(Self::QuickAsk),
            HOTKEY_TOGGLE_GAMING => Some(Self::ToggleGaming),
            _ => None,
        }
    }
}

pub struct HotkeyManager {
    hwnd: HWND,
    registered: Vec<i32>,
    conflicts: Vec<&'static str>,
}

impl HotkeyManager {
    pub fn register_defaults(hwnd: HWND) -> Self {
        let mut mgr = Self {
            hwnd,
            registered: Vec::with_capacity(4),
            conflicts: Vec::new(),
        };

        let bindings: [(i32, HOT_KEY_MODIFIERS, u32, &'static str); 4] = [
            (
                HOTKEY_TOGGLE_EXPAND,
                MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                VK_SPACE.0 as u32,
                "Ctrl+Alt+Space",
            ),
            (
                HOTKEY_TOGGLE_SLEEP,
                MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
                b'R' as u32,
                "Ctrl+Alt+Shift+R",
            ),
            (
                HOTKEY_QUICK_ASK,
                MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                b'Q' as u32,
                "Ctrl+Alt+Q",
            ),
            (
                HOTKEY_TOGGLE_GAMING,
                MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                b'G' as u32,
                "Ctrl+Alt+G",
            ),
        ];

        for (id, mods, vk, label) in bindings {
            // SAFETY: hwnd is a live window owned by the UI thread; failure is recorded non-fatally.
            if unsafe { RegisterHotKey(Some(hwnd), id, mods, vk) }.is_ok() {
                mgr.registered.push(id);
            } else {
                mgr.conflicts.push(label);
            }
        }
        mgr
    }

    pub fn conflicts(&self) -> &[&'static str] {
        &self.conflicts
    }
}

impl Drop for HotkeyManager {
    fn drop(&mut self) {
        for &id in &self.registered {
            // SAFETY: Only unregisters IDs that succeeded on self.hwnd.
            let _ = unsafe { UnregisterHotKey(Some(self.hwnd), id) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_hotkey_ids() {
        assert_eq!(
            HotkeyAction::from_id(HOTKEY_TOGGLE_EXPAND),
            Some(HotkeyAction::ToggleExpand)
        );
        assert_eq!(
            HotkeyAction::from_id(HOTKEY_TOGGLE_SLEEP),
            Some(HotkeyAction::ToggleSleep)
        );
        assert_eq!(
            HotkeyAction::from_id(HOTKEY_QUICK_ASK),
            Some(HotkeyAction::QuickAsk)
        );
        assert_eq!(
            HotkeyAction::from_id(HOTKEY_TOGGLE_GAMING),
            Some(HotkeyAction::ToggleGaming)
        );
        assert_eq!(HotkeyAction::from_id(99), None);
    }
}
