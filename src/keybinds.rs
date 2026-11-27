use crate::config::{Keybinds, ScrollModifier};
use global_hotkey::{
    hotkey::{Code, HotKey, Modifiers},
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
};
use gpui_glass_ui::{
    is_win_key_pressed, read_modifier_side_state, wake_cloaked_window, ModifierRequirement,
    SideAwareHotkeyHook, SideAwareHotkeySpec,
};
use std::sync::{
    atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering},
    mpsc::{self, Receiver, Sender},
    Arc, Mutex, OnceLock,
};
use std::time::{Duration, Instant};

/// Shared wakeup state so global-hotkey and tray callbacks can safely wake a hidden or sleeping GPUI window.
pub struct SharedWakeState {
    hwnd: AtomicIsize,
    hidden: AtomicBool,
    always_on_top: AtomicBool,
    quit_requested: AtomicBool,
    wake_pending: AtomicBool,
    wake_tx: Mutex<Option<async_channel::Sender<()>>>,
}

impl SharedWakeState {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            hwnd: AtomicIsize::new(0),
            hidden: AtomicBool::new(false),
            always_on_top: AtomicBool::new(false),
            quit_requested: AtomicBool::new(false),
            wake_pending: AtomicBool::new(false),
            wake_tx: Mutex::new(None),
        })
    }

    pub fn set_wake_sender(&self, tx: async_channel::Sender<()>) {
        if let Ok(mut guard) = self.wake_tx.lock() {
            *guard = Some(tx);
        }
    }

    pub fn set_hwnd(&self, hwnd: Option<isize>) {
        self.hwnd.store(hwnd.unwrap_or(0), Ordering::SeqCst);
    }

    pub fn set_hidden(&self, hidden: bool) {
        self.hidden.store(hidden, Ordering::SeqCst);
    }

    pub fn set_always_on_top(&self, aot: bool) {
        self.always_on_top.store(aot, Ordering::SeqCst);
    }

    pub fn mark_quit_requested(&self) {
        self.quit_requested.store(true, Ordering::SeqCst);
    }

    pub fn is_quit_requested(&self) -> bool {
        self.quit_requested.load(Ordering::SeqCst)
    }

    pub fn take_wake_pending(&self) -> bool {
        self.wake_pending.swap(false, Ordering::AcqRel)
    }

    /// Wakes the UI thread; when the root HWND is hidden, wakes it cloaked so the UI loop
    /// can handle actions or position on the configured monitor before revealing cleanly.
    pub fn wake(&self) {
        let hwnd_raw = self.hwnd.load(Ordering::SeqCst);
        let hwnd = (hwnd_raw != 0).then_some(hwnd_raw);
        let is_hidden = self.hidden.load(Ordering::SeqCst);

        if is_hidden && hwnd.is_some() {
            wake_cloaked_window(hwnd);
        }

        self.wake_pending.store(true, Ordering::Release);
        if let Ok(guard) = self.wake_tx.lock() {
            if let Some(ref tx) = *guard {
                let _ = tx.try_send(());
            }
        }
    }
}

static GLOBAL_HOTKEY_FORWARDER: OnceLock<Mutex<Option<(Sender<()>, Arc<AtomicU32>, Arc<SharedWakeState>)>>> =
    OnceLock::new();

pub struct GlobalHotkeyController {
    manager: Option<GlobalHotKeyManager>,
    active_hotkey: Option<HotKey>,
    active_id: Arc<AtomicU32>,
    side_hook: Option<SideAwareHotkeyHook>,
    active_parsed: Option<ParsedShortcut>,
    paused: bool,
    tx: Sender<()>,
    rx: Receiver<()>,
    wake_state: Arc<SharedWakeState>,
    pub active_shortcut_str: String,
    pub status_error: Option<String>,
}

impl GlobalHotkeyController {
    pub fn new(initial_shortcut: &str, wake_state: Arc<SharedWakeState>) -> Self {
        let manager = GlobalHotKeyManager::new().ok();
        let (tx, rx) = mpsc::channel();
        let active_id = Arc::new(AtomicU32::new(0));

        let slot = GLOBAL_HOTKEY_FORWARDER.get_or_init(|| {
            GlobalHotKeyEvent::set_event_handler(Some(|event: GlobalHotKeyEvent| {
                if event.state != HotKeyState::Pressed {
                    return;
                }
                if let Some(lock) = GLOBAL_HOTKEY_FORWARDER.get() {
                    if let Ok(guard) = lock.lock() {
                        if let Some((ref tx, ref expected_id, ref wake)) = *guard {
                            let expected = expected_id.load(Ordering::SeqCst);
                            if expected != 0 && event.id == expected {
                                let _ = tx.send(());
                                wake.wake();
                            }
                        }
                    }
                }
            }));
            Mutex::new(None)
        });
        if let Ok(mut guard) = slot.lock() {
            *guard = Some((tx.clone(), Arc::clone(&active_id), Arc::clone(&wake_state)));
        }

        let mut controller = Self {
            manager,
            active_hotkey: None,
            active_id,
            side_hook: None,
            active_parsed: None,
            paused: false,
            tx,
            rx,
            wake_state,
            active_shortcut_str: initial_shortcut.to_string(),
            status_error: None,
        };
        let _ = controller.set_shortcut(initial_shortcut);
        controller
    }

    pub fn set_shortcut(&mut self, shortcut_str: &str) -> Result<(), String> {
        let parsed = parse_shortcut(shortcut_str)?;
        let normalized = parsed.format_label();

        if parsed.is_side_specific() {
            let spec = parsed.to_side_aware_spec()?;

            if let (Some(mgr), Some(old)) = (&self.manager, self.active_hotkey.take()) {
                let _ = mgr.unregister(old);
            }
            self.active_id.store(0, Ordering::SeqCst);

            if let Some(ref hook) = self.side_hook {
                hook.update_spec(spec);
                hook.set_paused(self.paused);
            } else {
                let tx = self.tx.clone();
                let wake = Arc::clone(&self.wake_state);
                let hook = SideAwareHotkeyHook::new(spec, move || {
                    let _ = tx.send(());
                    wake.wake();
                })?;
                if self.paused {
                    hook.set_paused(true);
                }
                self.side_hook = Some(hook);
            }

            self.active_parsed = Some(parsed);
            self.active_shortcut_str = normalized;
            self.status_error = None;
            Ok(())
        } else {
            let new_hk = parsed.to_global_hotkey()?;
            let Some(mgr) = &self.manager else {
                let err = "GlobalHotKeyManager unavailable on this session".to_string();
                self.status_error = Some(err.clone());
                return Err(err);
            };

            self.side_hook = None;
            if let Some(old) = self.active_hotkey.take() {
                let _ = mgr.unregister(old);
            }
            self.active_id.store(0, Ordering::SeqCst);

            if !self.paused {
                mgr.register(new_hk)
                    .map_err(|e| format!("Could not register '{normalized}': {e}"))?;
                self.active_id.store(new_hk.id(), Ordering::SeqCst);
                self.active_hotkey = Some(new_hk);
            }
            self.active_parsed = Some(parsed);
            self.active_shortcut_str = normalized;
            self.status_error = None;
            Ok(())
        }
    }

    pub fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        if let Some(ref hook) = self.side_hook {
            hook.set_paused(paused);
            return;
        }
        if let (Some(mgr), Some(parsed)) = (&self.manager, self.active_parsed) {
            if paused {
                if let Some(old) = self.active_hotkey.take() {
                    let _ = mgr.unregister(old);
                }
                self.active_id.store(0, Ordering::SeqCst);
            } else if self.active_hotkey.is_none() {
                if let Ok(hk) = parsed.to_global_hotkey() {
                    if mgr.register(hk).is_ok() {
                        self.active_id.store(hk.id(), Ordering::SeqCst);
                        self.active_hotkey = Some(hk);
                    }
                }
            }
        }
    }

    pub fn poll_triggered(&self) -> bool {
        let mut triggered = false;
        while self.rx.try_recv().is_ok() {
            triggered = true;
        }
        triggered
    }
}

impl Drop for GlobalHotkeyController {
    fn drop(&mut self) {
        self.side_hook = None;
        if let (Some(mgr), Some(hk)) = (&self.manager, self.active_hotkey.take()) {
            let _ = mgr.unregister(hk);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCode {
    A, B, C, D, E, F, G, H, I, J, K, L, M,
    N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    Num0, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9,
    F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12,
    Space, Tab, Escape, Enter, Backspace,
    Home, End, PageUp, PageDown, Insert, Delete,
    ArrowUp, ArrowDown, ArrowLeft, ArrowRight,
    Comma, Period, Slash, Backslash, Backtick, Minus, Equals,
}

impl KeyCode {
    pub fn label(self) -> &'static str {
        match self {
            Self::A => "A", Self::B => "B", Self::C => "C", Self::D => "D", Self::E => "E",
            Self::F => "F", Self::G => "G", Self::H => "H", Self::I => "I", Self::J => "J",
            Self::K => "K", Self::L => "L", Self::M => "M", Self::N => "N", Self::O => "O",
            Self::P => "P", Self::Q => "Q", Self::R => "R", Self::S => "S", Self::T => "T",
            Self::U => "U", Self::V => "V", Self::W => "W", Self::X => "X", Self::Y => "Y",
            Self::Z => "Z",
            Self::Num0 => "0", Self::Num1 => "1", Self::Num2 => "2", Self::Num3 => "3",
            Self::Num4 => "4", Self::Num5 => "5", Self::Num6 => "6", Self::Num7 => "7",
            Self::Num8 => "8", Self::Num9 => "9",
            Self::F1 => "F1", Self::F2 => "F2", Self::F3 => "F3", Self::F4 => "F4",
            Self::F5 => "F5", Self::F6 => "F6", Self::F7 => "F7", Self::F8 => "F8",
            Self::F9 => "F9", Self::F10 => "F10", Self::F11 => "F11", Self::F12 => "F12",
            Self::Space => "Space",
            Self::Tab => "Tab",
            Self::Escape => "Escape",
            Self::Enter => "Enter",
            Self::Backspace => "Backspace",
            Self::Home => "Home",
            Self::End => "End",
            Self::PageUp => "PageUp",
            Self::PageDown => "PageDown",
            Self::Insert => "Insert",
            Self::Delete => "Delete",
            Self::ArrowUp => "Up",
            Self::ArrowDown => "Down",
            Self::ArrowLeft => "Left",
            Self::ArrowRight => "Right",
            Self::Comma => "Comma",
            Self::Period => "Period",
            Self::Slash => "Slash",
            Self::Backslash => "Backslash",
            Self::Backtick => "Backquote",
            Self::Minus => "Minus",
            Self::Equals => "Equal",
        }
    }

    pub fn from_gpui_key(key: &str) -> Option<Self> {
        match key.to_ascii_lowercase().as_str() {
            "a" => Some(Self::A), "b" => Some(Self::B), "c" => Some(Self::C),
            "d" => Some(Self::D), "e" => Some(Self::E), "f" => Some(Self::F),
            "g" => Some(Self::G), "h" => Some(Self::H), "i" => Some(Self::I),
            "j" => Some(Self::J), "k" => Some(Self::K), "l" => Some(Self::L),
            "m" => Some(Self::M), "n" => Some(Self::N), "o" => Some(Self::O),
            "p" => Some(Self::P), "q" => Some(Self::Q), "r" => Some(Self::R),
            "s" => Some(Self::S), "t" => Some(Self::T), "u" => Some(Self::U),
            "v" => Some(Self::V), "w" => Some(Self::W), "x" => Some(Self::X),
            "y" => Some(Self::Y), "z" => Some(Self::Z),
            "0" => Some(Self::Num0), "1" => Some(Self::Num1), "2" => Some(Self::Num2),
            "3" => Some(Self::Num3), "4" => Some(Self::Num4), "5" => Some(Self::Num5),
            "6" => Some(Self::Num6), "7" => Some(Self::Num7), "8" => Some(Self::Num8),
            "9" => Some(Self::Num9),
            "f1" => Some(Self::F1), "f2" => Some(Self::F2), "f3" => Some(Self::F3),
            "f4" => Some(Self::F4), "f5" => Some(Self::F5), "f6" => Some(Self::F6),
            "f7" => Some(Self::F7), "f8" => Some(Self::F8), "f9" => Some(Self::F9),
            "f10" => Some(Self::F10), "f11" => Some(Self::F11), "f12" => Some(Self::F12),
            "space" | " " => Some(Self::Space),
            "tab" => Some(Self::Tab),
            "escape" => Some(Self::Escape),
            "enter" | "return" => Some(Self::Enter),
            "backspace" => Some(Self::Backspace),
            "home" => Some(Self::Home),
            "end" => Some(Self::End),
            "pageup" => Some(Self::PageUp),
            "pagedown" => Some(Self::PageDown),
            "insert" => Some(Self::Insert),
            "delete" => Some(Self::Delete),
            "up" | "arrowup" => Some(Self::ArrowUp),
            "down" | "arrowdown" => Some(Self::ArrowDown),
            "left" | "arrowleft" => Some(Self::ArrowLeft),
            "right" | "arrowright" => Some(Self::ArrowRight),
            "," | "comma" => Some(Self::Comma),
            "." | "period" => Some(Self::Period),
            "/" | "slash" => Some(Self::Slash),
            "\\" | "backslash" => Some(Self::Backslash),
            "`" | "backquote" => Some(Self::Backtick),
            "-" | "minus" => Some(Self::Minus),
            "=" | "equal" => Some(Self::Equals),
            _ => None,
        }
    }

    pub fn to_global_code(self) -> Code {
        match self {
            Self::A => Code::KeyA, Self::B => Code::KeyB, Self::C => Code::KeyC,
            Self::D => Code::KeyD, Self::E => Code::KeyE, Self::F => Code::KeyF,
            Self::G => Code::KeyG, Self::H => Code::KeyH, Self::I => Code::KeyI,
            Self::J => Code::KeyJ, Self::K => Code::KeyK, Self::L => Code::KeyL,
            Self::M => Code::KeyM, Self::N => Code::KeyN, Self::O => Code::KeyO,
            Self::P => Code::KeyP, Self::Q => Code::KeyQ, Self::R => Code::KeyR,
            Self::S => Code::KeyS, Self::T => Code::KeyT, Self::U => Code::KeyU,
            Self::V => Code::KeyV, Self::W => Code::KeyW, Self::X => Code::KeyX,
            Self::Y => Code::KeyY, Self::Z => Code::KeyZ,
            Self::Num0 => Code::Digit0, Self::Num1 => Code::Digit1, Self::Num2 => Code::Digit2,
            Self::Num3 => Code::Digit3, Self::Num4 => Code::Digit4, Self::Num5 => Code::Digit5,
            Self::Num6 => Code::Digit6, Self::Num7 => Code::Digit7, Self::Num8 => Code::Digit8,
            Self::Num9 => Code::Digit9,
            Self::F1 => Code::F1, Self::F2 => Code::F2, Self::F3 => Code::F3,
            Self::F4 => Code::F4, Self::F5 => Code::F5, Self::F6 => Code::F6,
            Self::F7 => Code::F7, Self::F8 => Code::F8, Self::F9 => Code::F9,
            Self::F10 => Code::F10, Self::F11 => Code::F11, Self::F12 => Code::F12,
            Self::Space => Code::Space, Self::Tab => Code::Tab, Self::Escape => Code::Escape,
            Self::Enter => Code::Enter, Self::Backspace => Code::Backspace,
            Self::Home => Code::Home, Self::End => Code::End,
            Self::PageUp => Code::PageUp, Self::PageDown => Code::PageDown,
            Self::Insert => Code::Insert, Self::Delete => Code::Delete,
            Self::ArrowUp => Code::ArrowUp, Self::ArrowDown => Code::ArrowDown,
            Self::ArrowLeft => Code::ArrowLeft, Self::ArrowRight => Code::ArrowRight,
            Self::Comma => Code::Comma, Self::Period => Code::Period,
            Self::Slash => Code::Slash, Self::Backslash => Code::Backslash,
            Self::Backtick => Code::Backquote, Self::Minus => Code::Minus,
            Self::Equals => Code::Equal,
        }
    }

    pub fn to_vk_code(self) -> u32 {
        match self {
            Self::A => 0x41, Self::B => 0x42, Self::C => 0x43, Self::D => 0x44, Self::E => 0x45,
            Self::F => 0x46, Self::G => 0x47, Self::H => 0x48, Self::I => 0x49, Self::J => 0x4A,
            Self::K => 0x4B, Self::L => 0x4C, Self::M => 0x4D, Self::N => 0x4E, Self::O => 0x4F,
            Self::P => 0x50, Self::Q => 0x51, Self::R => 0x52, Self::S => 0x53, Self::T => 0x54,
            Self::U => 0x55, Self::V => 0x56, Self::W => 0x57, Self::X => 0x58, Self::Y => 0x59,
            Self::Z => 0x5A,
            Self::Num0 => 0x30, Self::Num1 => 0x31, Self::Num2 => 0x32, Self::Num3 => 0x33,
            Self::Num4 => 0x34, Self::Num5 => 0x35, Self::Num6 => 0x36, Self::Num7 => 0x37,
            Self::Num8 => 0x38, Self::Num9 => 0x39,
            Self::F1 => 0x70, Self::F2 => 0x71, Self::F3 => 0x72, Self::F4 => 0x73,
            Self::F5 => 0x74, Self::F6 => 0x75, Self::F7 => 0x76, Self::F8 => 0x77,
            Self::F9 => 0x78, Self::F10 => 0x79, Self::F11 => 0x7A, Self::F12 => 0x7B,
            Self::Space => 0x20, Self::Tab => 0x09, Self::Escape => 0x1B, Self::Enter => 0x0D,
            Self::Backspace => 0x08, Self::PageUp => 0x21, Self::PageDown => 0x22,
            Self::End => 0x23, Self::Home => 0x24, Self::ArrowLeft => 0x25,
            Self::ArrowUp => 0x26, Self::ArrowRight => 0x27, Self::ArrowDown => 0x28,
            Self::Insert => 0x2D, Self::Delete => 0x2E, Self::Equals => 0xBB,
            Self::Comma => 0xBC, Self::Minus => 0xBD, Self::Period => 0xBE,
            Self::Slash => 0xBF, Self::Backtick => 0xC0, Self::Backslash => 0xDC,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedShortcut {
    pub win: ModifierRequirement,
    pub ctrl: ModifierRequirement,
    pub alt: ModifierRequirement,
    pub shift: ModifierRequirement,
    pub key: KeyCode,
}

fn push_modifier_label(
    parts: &mut Vec<&'static str>,
    req: ModifierRequirement,
    left: &'static str,
    right: &'static str,
    any: &'static str,
) {
    match req {
        ModifierRequirement::None => {}
        ModifierRequirement::Any => parts.push(any),
        ModifierRequirement::Left => parts.push(left),
        ModifierRequirement::Right => parts.push(right),
        ModifierRequirement::Both => {
            parts.push(left);
            parts.push(right);
        }
    }
}

impl ParsedShortcut {
    pub fn is_side_specific(self) -> bool {
        self.win.is_side_specific()
            || self.ctrl.is_side_specific()
            || self.alt.is_side_specific()
            || self.shift.is_side_specific()
    }

    pub fn format_label(self) -> String {
        let mut parts = Vec::new();
        push_modifier_label(&mut parts, self.win, "LWin", "RWin", "Win");
        push_modifier_label(&mut parts, self.ctrl, "LCtrl", "RCtrl", "Ctrl");
        push_modifier_label(&mut parts, self.alt, "LAlt", "RAlt", "Alt");
        push_modifier_label(&mut parts, self.shift, "LShift", "RShift", "Shift");
        parts.push(self.key.label());
        parts.join("+")
    }

    pub fn matches_modifiers_and_key(
        self,
        key: KeyCode,
        modifiers: gpui::Modifiers,
        win_pressed: bool,
    ) -> bool {
        if self.key != key {
            return false;
        }
        let ctrl_down = modifiers.control;
        let win_down = win_pressed || modifiers.platform;
        self.ctrl.to_any_bool() == ctrl_down
            && self.alt.to_any_bool() == modifiers.alt
            && self.shift.to_any_bool() == modifiers.shift
            && self.win.to_any_bool() == win_down
    }

    pub fn to_side_aware_spec(self) -> Result<SideAwareHotkeySpec, String> {
        Ok(SideAwareHotkeySpec {
            vk_code: self.key.to_vk_code(),
            win: self.win,
            ctrl: self.ctrl,
            alt: self.alt,
            shift: self.shift,
        })
    }

    pub fn to_global_hotkey(self) -> Result<HotKey, String> {
        let mut mods = Modifiers::empty();
        if self.win.to_any_bool() {
            mods |= Modifiers::SUPER;
        }
        if self.ctrl.to_any_bool() {
            mods |= Modifiers::CONTROL;
        }
        if self.alt.to_any_bool() {
            mods |= Modifiers::ALT;
        }
        if self.shift.to_any_bool() {
            mods |= Modifiers::SHIFT;
        }
        let mods_opt = (!mods.is_empty()).then_some(mods);
        Ok(HotKey::new(mods_opt, self.key.to_global_code()))
    }
}

pub fn parse_shortcut(input: &str) -> Result<ParsedShortcut, String> {
    let parts: Vec<&str> = input
        .split('+')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();

    if parts.is_empty() {
        return Err("Keybind cannot be empty".to_string());
    }

    let mut parsed = ParsedShortcut {
        win: ModifierRequirement::None,
        ctrl: ModifierRequirement::None,
        alt: ModifierRequirement::None,
        shift: ModifierRequirement::None,
        key: KeyCode::A,
    };
    let mut main_key: Option<KeyCode> = None;

    for part in parts {
        match part.to_ascii_uppercase().as_str() {
            "WIN" | "SUPER" | "META" | "CMD" => parsed.win.add_any(),
            "LWIN" | "LEFTWIN" | "LSUPER" | "LEFTSUPER" => parsed.win.add_left(),
            "RWIN" | "RIGHTWIN" | "RSUPER" | "RIGHTSUPER" => parsed.win.add_right(),
            "CTRL" | "CONTROL" => parsed.ctrl.add_any(),
            "LCTRL" | "LEFTCTRL" | "LCONTROL" | "LEFTCONTROL" => parsed.ctrl.add_left(),
            "RCTRL" | "RIGHTCTRL" | "RCONTROL" | "RIGHTCONTROL" => parsed.ctrl.add_right(),
            "ALT" | "OPTION" => parsed.alt.add_any(),
            "LALT" | "LEFTALT" | "LOPTION" | "LEFTOPTION" => parsed.alt.add_left(),
            "RALT" | "RIGHTALT" | "ROPTION" | "RIGHTOPTION" | "ALTGR" => parsed.alt.add_right(),
            "SHIFT" => parsed.shift.add_any(),
            "LSHIFT" | "LEFTSHIFT" => parsed.shift.add_left(),
            "RSHIFT" | "RIGHTSHIFT" => parsed.shift.add_right(),
            other => {
                if main_key.is_some() {
                    return Err(format!("Multiple non-modifier keys in '{input}'"));
                }
                main_key = Some(parse_key_token(other)?);
            }
        }
    }

    parsed.key = main_key
        .ok_or_else(|| "Shortcut must include a main key (e.g. A, Left, F9, Escape)".to_string())?;
    Ok(parsed)
}

pub fn normalize_shortcut(input: &str) -> Result<String, String> {
    parse_shortcut(input).map(|s| s.format_label())
}

fn parse_key_token(token: &str) -> Result<KeyCode, String> {
    let key = match token {
        "A" => KeyCode::A, "B" => KeyCode::B, "C" => KeyCode::C, "D" => KeyCode::D,
        "E" => KeyCode::E, "F" => KeyCode::F, "G" => KeyCode::G, "H" => KeyCode::H,
        "I" => KeyCode::I, "J" => KeyCode::J, "K" => KeyCode::K, "L" => KeyCode::L,
        "M" => KeyCode::M, "N" => KeyCode::N, "O" => KeyCode::O, "P" => KeyCode::P,
        "Q" => KeyCode::Q, "R" => KeyCode::R, "S" => KeyCode::S, "T" => KeyCode::T,
        "U" => KeyCode::U, "V" => KeyCode::V, "W" => KeyCode::W, "X" => KeyCode::X,
        "Y" => KeyCode::Y, "Z" => KeyCode::Z,
        "0" | "DIGIT0" | "NUM0" => KeyCode::Num0,
        "1" | "DIGIT1" | "NUM1" => KeyCode::Num1,
        "2" | "DIGIT2" | "NUM2" => KeyCode::Num2,
        "3" | "DIGIT3" | "NUM3" => KeyCode::Num3,
        "4" | "DIGIT4" | "NUM4" => KeyCode::Num4,
        "5" | "DIGIT5" | "NUM5" => KeyCode::Num5,
        "6" | "DIGIT6" | "NUM6" => KeyCode::Num6,
        "7" | "DIGIT7" | "NUM7" => KeyCode::Num7,
        "8" | "DIGIT8" | "NUM8" => KeyCode::Num8,
        "9" | "DIGIT9" | "NUM9" => KeyCode::Num9,
        "F1" => KeyCode::F1, "F2" => KeyCode::F2, "F3" => KeyCode::F3, "F4" => KeyCode::F4,
        "F5" => KeyCode::F5, "F6" => KeyCode::F6, "F7" => KeyCode::F7, "F8" => KeyCode::F8,
        "F9" => KeyCode::F9, "F10" => KeyCode::F10, "F11" => KeyCode::F11, "F12" => KeyCode::F12,
        "SPACE" | "SPACEBAR" => KeyCode::Space,
        "TAB" => KeyCode::Tab,
        "ESCAPE" | "ESC" => KeyCode::Escape,
        "ENTER" | "RETURN" => KeyCode::Enter,
        "BACKSPACE" => KeyCode::Backspace,
        "HOME" => KeyCode::Home,
        "END" => KeyCode::End,
        "PAGEUP" | "PGUP" => KeyCode::PageUp,
        "PAGEDOWN" | "PGDN" => KeyCode::PageDown,
        "INSERT" | "INS" => KeyCode::Insert,
        "DELETE" | "DEL" => KeyCode::Delete,
        "UP" | "ARROWUP" => KeyCode::ArrowUp,
        "DOWN" | "ARROWDOWN" => KeyCode::ArrowDown,
        "LEFT" | "ARROWLEFT" => KeyCode::ArrowLeft,
        "RIGHT" | "ARROWRIGHT" => KeyCode::ArrowRight,
        "COMMA" | "," => KeyCode::Comma,
        "PERIOD" | "." => KeyCode::Period,
        "SLASH" | "/" => KeyCode::Slash,
        "BACKSLASH" | "\\" => KeyCode::Backslash,
        "BACKQUOTE" | "BACKTICK" | "GRAVE" | "`" | "~" => KeyCode::Backtick,
        "MINUS" | "-" => KeyCode::Minus,
        "EQUAL" | "EQUALS" | "=" => KeyCode::Equals,
        _ => return Err(format!("Unsupported key '{token}'")),
    };
    Ok(key)
}

/// Captures a shortcut from a GPUI `Keystroke` when recording a keybind in Settings.
/// Returns `Some("ESCAPE_CANCEL")` if Escape is pressed unmodified.
pub fn capture_shortcut_from_keystroke(
    ks: &gpui::Keystroke,
    distinguish_sides: bool,
) -> Option<String> {
    let mut sides = read_modifier_side_state();
    let key = KeyCode::from_gpui_key(&ks.key)?;
    let modifiers = ks.modifiers;

    if key == KeyCode::Escape
        && !modifiers.control
        && !modifiers.platform
        && !modifiers.alt
        && !modifiers.shift
        && !sides.any_win()
    {
        return Some("ESCAPE_CANCEL".to_string());
    }

    let parsed = if distinguish_sides {
        if sides.ralt && sides.lctrl && !modifiers.control {
            sides.lctrl = false;
        }
        let win = if sides.any_win() {
            ModifierRequirement::from_sides(sides.lwin, sides.rwin)
        } else if modifiers.platform {
            ModifierRequirement::Any
        } else {
            ModifierRequirement::None
        };
        let ctrl = if sides.any_ctrl() {
            ModifierRequirement::from_sides(sides.lctrl, sides.rctrl)
        } else if modifiers.control {
            ModifierRequirement::Any
        } else {
            ModifierRequirement::None
        };
        let alt = if sides.any_alt() {
            ModifierRequirement::from_sides(sides.lalt, sides.ralt)
        } else if modifiers.alt {
            ModifierRequirement::Any
        } else {
            ModifierRequirement::None
        };
        let shift = if sides.any_shift() {
            ModifierRequirement::from_sides(sides.lshift, sides.rshift)
        } else if modifiers.shift {
            ModifierRequirement::Any
        } else {
            ModifierRequirement::None
        };
        ParsedShortcut {
            win,
            ctrl,
            alt,
            shift,
            key,
        }
    } else {
        let any_if = |b: bool| {
            if b {
                ModifierRequirement::Any
            } else {
                ModifierRequirement::None
            }
        };
        ParsedShortcut {
            win: any_if(sides.any_win() || modifiers.platform),
            ctrl: any_if(modifiers.control),
            alt: any_if(modifiers.alt),
            shift: any_if(modifiers.shift),
            key,
        }
    };

    Some(parsed.format_label())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InAppAction {
    ToggleGridView,
    PrevNote,
    NextNote,
    NewNote,
    DeleteNote,
    OpenSettings,
    HideWindow,
    ToggleAlwaysOnTop,
    CopyNote,
    ToggleChecklist,
    SearchNotes,
    FormatBold,
    FormatItalic,
    FormatCode,
}

#[derive(Debug, Clone, Copy)]
struct ActionBinding<'a> {
    action: InAppAction,
    shortcut: &'a str,
}

/// Checks if a GPUI `Keystroke` matches any configured in-app action.
pub fn match_in_app_action(ks: &gpui::Keystroke, keybinds: &Keybinds) -> Option<InAppAction> {
    let key = KeyCode::from_gpui_key(&ks.key)?;
    let bindings = [
        ActionBinding { action: InAppAction::ToggleGridView, shortcut: &keybinds.toggle_grid_view },
        ActionBinding { action: InAppAction::PrevNote, shortcut: &keybinds.prev_note },
        ActionBinding { action: InAppAction::NextNote, shortcut: &keybinds.next_note },
        ActionBinding { action: InAppAction::NewNote, shortcut: &keybinds.new_note },
        ActionBinding { action: InAppAction::DeleteNote, shortcut: &keybinds.delete_note },
        ActionBinding { action: InAppAction::OpenSettings, shortcut: &keybinds.open_settings },
        ActionBinding { action: InAppAction::ToggleAlwaysOnTop, shortcut: &keybinds.toggle_always_on_top },
        ActionBinding { action: InAppAction::CopyNote, shortcut: &keybinds.copy_note },
        ActionBinding { action: InAppAction::ToggleChecklist, shortcut: &keybinds.toggle_checklist },
        ActionBinding { action: InAppAction::SearchNotes, shortcut: &keybinds.search_notes },
        ActionBinding { action: InAppAction::FormatBold, shortcut: &keybinds.format_bold },
        ActionBinding { action: InAppAction::FormatItalic, shortcut: &keybinds.format_italic },
        ActionBinding { action: InAppAction::FormatCode, shortcut: &keybinds.format_code },
        ActionBinding { action: InAppAction::HideWindow, shortcut: &keybinds.hide_window },
    ];

    let win_down = is_win_key_pressed();
    for b in bindings {
        if let Ok(parsed) = parse_shortcut(b.shortcut) {
            if parsed.matches_modifiers_and_key(key, ks.modifiers, win_down) {
                return Some(b.action);
            }
        }
    }
    None
}

/// Accumulates scroll-wheel deltas while the configured scroll-switch modifier is held.
#[derive(Debug, Default)]
pub struct ScrollNoteSwitcher {
    accumulated_detents: f32,
    last_event_at: Option<Instant>,
    last_switch_at: Option<Instant>,
}

impl ScrollNoteSwitcher {
    const POINTS_PER_DETENT: f32 = 40.0;
    const DETENT_THRESHOLD: f32 = 0.999;
    const ACCUM_IDLE_RESET: Duration = Duration::from_millis(250);
    const SWITCH_DEBOUNCE: Duration = Duration::from_millis(50);

    pub fn reset(&mut self) {
        self.accumulated_detents = 0.0;
        self.last_event_at = None;
    }

    /// Processes a scroll event. Returns `(consumed, switch_dir)` where `switch_dir` is `-1`, `+1`, or `0`.
    pub fn process_wheel(
        &mut self,
        delta: (f32, f32),
        is_lines: bool,
        modifiers: gpui::Modifiers,
        scroll_mod: ScrollModifier,
        now: Instant,
    ) -> (bool, i32) {
        if !scroll_mod.matches(modifiers) {
            self.reset();
            return (false, 0);
        }

        if self
            .last_event_at
            .is_some_and(|t| now.saturating_duration_since(t) >= Self::ACCUM_IDLE_RESET)
        {
            self.accumulated_detents = 0.0;
        }
        self.last_event_at = Some(now);

        let dominant = if delta.0.abs() > delta.1.abs() {
            delta.0
        } else {
            delta.1
        };
        let detents = if is_lines {
            dominant
        } else {
            dominant / Self::POINTS_PER_DETENT
        };

        if detents == 0.0 {
            return (true, 0);
        }

        if self
            .last_switch_at
            .is_some_and(|t| now.saturating_duration_since(t) < Self::SWITCH_DEBOUNCE)
        {
            self.accumulated_detents = 0.0;
            return (true, 0);
        }

        if self.accumulated_detents != 0.0
            && self.accumulated_detents.signum() != detents.signum()
        {
            self.accumulated_detents = 0.0;
        }

        self.accumulated_detents += detents;

        if self.accumulated_detents.abs() >= Self::DETENT_THRESHOLD {
            let dir = if self.accumulated_detents < 0.0 {
                1
            } else {
                -1
            };
            self.accumulated_detents = 0.0;
            self.last_switch_at = Some(now);
            (true, dir)
        } else {
            (true, 0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_shortcut_parsing_and_normalization() {
        let win_shift_a = parse_shortcut("win+shift+a").unwrap();
        assert_eq!(win_shift_a.win, ModifierRequirement::Any);
        assert_eq!(win_shift_a.shift, ModifierRequirement::Any);
        assert_eq!(win_shift_a.ctrl, ModifierRequirement::None);
        assert_eq!(win_shift_a.alt, ModifierRequirement::None);
        assert!(!win_shift_a.is_side_specific());
        assert_eq!(win_shift_a.key, KeyCode::A);
        assert_eq!(win_shift_a.format_label(), "Win+Shift+A");
        assert!(win_shift_a.to_global_hotkey().is_ok());

        let lwin_rshift_a = parse_shortcut("lwin + rshift + a").unwrap();
        assert_eq!(lwin_rshift_a.win, ModifierRequirement::Left);
        assert_eq!(lwin_rshift_a.shift, ModifierRequirement::Right);
        assert!(lwin_rshift_a.is_side_specific());
        assert_eq!(lwin_rshift_a.format_label(), "LWin+RShift+A");
        let spec = lwin_rshift_a.to_side_aware_spec().unwrap();
        assert_eq!(spec.vk_code, 0x41);
        assert_eq!(spec.win, ModifierRequirement::Left);
        assert_eq!(spec.shift, ModifierRequirement::Right);

        let rctrl_lalt_space = parse_shortcut("rightctrl + leftalt + space").unwrap();
        assert_eq!(rctrl_lalt_space.format_label(), "RCtrl+LAlt+Space");
        assert!(rctrl_lalt_space.is_side_specific());
        assert_eq!(rctrl_lalt_space.to_side_aware_spec().unwrap().vk_code, 0x20);

        let both_shifts = parse_shortcut("lshift+rshift+a").unwrap();
        assert_eq!(both_shifts.shift, ModifierRequirement::Both);
        assert_eq!(both_shifts.format_label(), "LShift+RShift+A");

        let alt_a = parse_shortcut("alt + a").unwrap();
        assert_eq!(alt_a.format_label(), "Alt+A");
        assert!(alt_a.matches_modifiers_and_key(
            KeyCode::A,
            gpui::Modifiers { alt: true, ..Default::default() },
            false
        ));
        assert!(!alt_a.matches_modifiers_and_key(KeyCode::A, gpui::Modifiers::default(), false));

        let comma = parse_shortcut("ctrl+,").unwrap();
        assert_eq!(comma.format_label(), "Ctrl+Comma");
        assert!(comma.to_global_hotkey().is_ok());

        assert!(parse_shortcut("Ctrl+Shift").is_err());
        assert!(parse_shortcut("").is_err());
    }

    #[test]
    fn test_scroll_note_switcher_detents_debounce_and_reset() {
        let mut switcher = ScrollNoteSwitcher::default();
        let t0 = Instant::now();
        let alt = gpui::Modifiers { alt: true, ..Default::default() };

        assert_eq!(switcher.process_wheel((0.0, -1.0), true, alt, ScrollModifier::Alt, t0), (true, 1));
        assert_eq!(
            switcher.process_wheel((0.0, -1.0), true, alt, ScrollModifier::Alt, t0 + Duration::from_millis(20)),
            (true, 0)
        );
        assert_eq!(
            switcher.process_wheel((0.0, -1.0), true, alt, ScrollModifier::Alt, t0 + Duration::from_millis(80)),
            (true, 1)
        );
        assert_eq!(
            switcher.process_wheel((0.0, -1.0), true, gpui::Modifiers::default(), ScrollModifier::Alt, t0 + Duration::from_millis(120)),
            (false, 0)
        );

        let mut pt = ScrollNoteSwitcher::default();
        let mut out = Vec::new();
        for step in 0..4 {
            out.push(pt.process_wheel((0.0, 10.0), false, alt, ScrollModifier::Alt, t0 + Duration::from_millis(step * 10)));
        }
        assert_eq!(out, vec![(true, 0), (true, 0), (true, 0), (true, -1)]);
    }
}
