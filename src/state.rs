use std::path::PathBuf;

use crate::modules::ai_translate::AiTranslateState;
use crate::modules::brightness::BrightnessState;
use crate::modules::currency::CurrencyState;
use crate::modules::gaming::GamingState;
use crate::modules::hardware::HardwareState;
use crate::modules::lyrics::LyricsState;
use crate::modules::notes::NotesState;
use crate::modules::pomodoro::PomodoroState;
use crate::modules::quick_controls::QuickControlsState;
use crate::modules::updater::{UpdateAction, UpdaterState};
use crate::render::eyes::{CollapsedVisualState, IdleStyle, PixelShift};
use crate::render::views::ai_translate::AiAction;
use crate::render::views::currency::CurrencyAction;
use crate::render::views::hardware::HardwareAction;
use crate::render::views::notes::NotesAction;
use crate::render::views::pomodoro::PomodoroAction;
use crate::render::views::quick_controls::QuickAction;
use crate::storage::config::{self, AppConfig};
use crate::storage::default_storage_dir;
use crate::win32::autostart;
use crate::win32::window::MonitorLayout;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppMode {
    Collapsed,
    AnimatingExpand,
    Expanded,
    AnimatingCollapse,
    FullscreenHidden,
    GamingHud,
    Disabled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Focus = 0,
    Hardware = 1,
    Quick = 2,
    Fx = 3,
    Ask = 4,
    Notes = 5,
}

impl Tab {
    pub const ALL: [Tab; 6] = [
        Tab::Focus,
        Tab::Hardware,
        Tab::Quick,
        Tab::Fx,
        Tab::Ask,
        Tab::Notes,
    ];

    pub fn from_digit(d: u8) -> Option<Self> {
        match d {
            1 => Some(Self::Focus),
            2 => Some(Self::Hardware),
            3 => Some(Self::Quick),
            4 => Some(Self::Fx),
            5 => Some(Self::Ask),
            6 => Some(Self::Notes),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Focus => "Focus",
            Self::Hardware => "Hardware",
            Self::Quick => "Quick",
            Self::Fx => "FX",
            Self::Ask => "Ask",
            Self::Notes => "Notes",
        }
    }

    pub fn next(self) -> Self {
        Self::ALL[(self as usize + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        Self::ALL[(self as usize + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoverTarget {
    None,
    CollapsedPill,
    Tab(Tab),
    SleepBtn,
    CollapseBtn,
    Pomodoro(PomodoroAction),
    Hardware(HardwareAction),
    Quick(QuickAction),
    Currency(CurrencyAction),
    Ai(AiAction),
    Notes(NotesAction),
    Update(UpdateAction),
}

pub struct AppState {
    pub mode: AppMode,
    pub idle_style: IdleStyle,
    pub collapsed_visual: CollapsedVisualState,
    pub pixel_shift: PixelShift,
    pub pixel_shift_px: i32,
    pub autostart_enabled: bool,
    pub active_tab: Tab,
    pub hover: HoverTarget,
    pub layout: MonitorLayout,
    pub is_dirty: bool,
    pub hotkey_conflicts: String,
    pub storage_dir: PathBuf,
    pub config: AppConfig,
    pub pomodoro: PomodoroState,
    pub hardware: HardwareState,
    pub gaming: GamingState,
    pub brightness: BrightnessState,
    pub quick: QuickControlsState,
    pub currency: CurrencyState,
    pub ai: AiTranslateState,
    pub notes: NotesState,
    pub updater: UpdaterState,
    pub lyrics: LyricsState,
}

impl AppState {
    pub fn new(layout: MonitorLayout, hotkey_conflicts: &[&'static str]) -> Self {
        let storage_dir = default_storage_dir();
        let cfg = config::load_or_default(&storage_dir);
        let idle_style = IdleStyle::from_config_str(&cfg.general.idle_style);
        let currency = CurrencyState::from_config(&cfg.currency);
        let ai = AiTranslateState::from_config(&cfg.ai);
        let notes = NotesState::load_from_dir(&storage_dir);
        let gaming = GamingState::from_config(&cfg.gaming);
        Self {
            mode: AppMode::Collapsed,
            idle_style,
            collapsed_visual: CollapsedVisualState::Compact,
            pixel_shift: PixelShift::default(),
            pixel_shift_px: 0,
            autostart_enabled: autostart::is_autostart_enabled(),
            active_tab: Tab::Focus,
            hover: HoverTarget::None,
            layout,
            is_dirty: true,
            hotkey_conflicts: hotkey_conflicts.join(", "),
            storage_dir,
            config: cfg,
            pomodoro: PomodoroState::default(),
            hardware: HardwareState::default(),
            gaming,
            brightness: BrightnessState::default(),
            quick: QuickControlsState::default(),
            currency,
            ai,
            notes,
            updater: UpdaterState::default(),
            lyrics: LyricsState::default(),
        }
    }

    pub fn is_expanded_or_expanding(&self) -> bool {
        matches!(self.mode, AppMode::Expanded | AppMode::AnimatingExpand)
    }

    pub fn mark_dirty(&mut self) {
        self.is_dirty = true;
    }

    pub fn set_hover(&mut self, next: HoverTarget) -> bool {
        if self.hover != next {
            self.hover = next;
            self.is_dirty = true;
            true
        } else {
            false
        }
    }

    pub fn set_tab(&mut self, tab: Tab) -> bool {
        if self.active_tab != tab {
            self.active_tab = tab;
            self.hover = HoverTarget::None;
            self.is_dirty = true;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_cycling_and_digits() {
        assert_eq!(Tab::from_digit(1), Some(Tab::Focus));
        assert_eq!(Tab::from_digit(5), Some(Tab::Ask));
        assert_eq!(Tab::from_digit(6), Some(Tab::Notes));
        assert_eq!(Tab::from_digit(7), None);
        assert_eq!(Tab::Ask.next(), Tab::Notes);
        assert_eq!(Tab::Notes.next(), Tab::Focus);
        assert_eq!(Tab::Focus.prev(), Tab::Notes);
    }

    #[test]
    fn hover_only_marks_dirty_on_change() {
        let mut s = AppState::new(MonitorLayout::default(), &[]);
        s.is_dirty = false;
        assert!(!s.set_hover(HoverTarget::None));
        assert!(!s.is_dirty);
        assert!(s.set_hover(HoverTarget::CollapsedPill));
        assert!(s.is_dirty);
    }
}
