//! Configuração e registro dos atalhos globais na janela residente de Captura.
use comum::ajustes;
use comum::windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::localized;

#[repr(usize)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    ScreenshotScreen,
    ScreenshotWindow,
    ScreenshotRegion,
    RecordScreen,
    RecordWindow,
    RecordRegion,
    CaptureBar,
    StopRecording,
    History,
    ScrollVertical,
    ScrollHorizontal,
    ExtractText,
    ScanQr,
}

const COUNT: usize = 13;
const FIRST_ID: usize = 100;
pub(super) const ALL: [Action; COUNT] = [
    Action::ScreenshotScreen,
    Action::ScreenshotWindow,
    Action::ScreenshotRegion,
    Action::RecordScreen,
    Action::RecordWindow,
    Action::RecordRegion,
    Action::CaptureBar,
    Action::StopRecording,
    Action::History,
    Action::ScrollVertical,
    Action::ScrollHorizontal,
    Action::ExtractText,
    Action::ScanQr,
];

impl Action {
    fn setting(self) -> &'static str {
        match self {
            Self::ScreenshotScreen => "capturar_tela",
            Self::ScreenshotWindow => "capturar_janela",
            Self::ScreenshotRegion => "capturar_regiao",
            Self::RecordScreen => "gravar_tela",
            Self::RecordWindow => "gravar_janela",
            Self::RecordRegion => "gravar_regiao",
            Self::CaptureBar => "barra",
            Self::StopRecording => "parar_gravacao",
            Self::History => "historico",
            Self::ScrollVertical => "rolagem_vertical",
            Self::ScrollHorizontal => "rolagem_horizontal",
            Self::ExtractText => "copiar_texto",
            Self::ScanQr => "ler_qr",
        }
    }

    pub(super) fn label(self) -> String {
        match self {
            Self::ScreenshotScreen => localized(
                "Capturar a tela inteira",
                "Capture the entire screen",
                "Capturer tout l’écran",
            ),
            Self::ScreenshotWindow => localized(
                "Capturar uma janela",
                "Capture a window",
                "Capturer une fenêtre",
            ),
            Self::ScreenshotRegion => {
                localized("Capturar uma área", "Capture an area", "Capturer une zone")
            }
            Self::RecordScreen => localized(
                "Gravar a tela inteira",
                "Record the entire screen",
                "Enregistrer tout l’écran",
            ),
            Self::RecordWindow => localized(
                "Gravar uma janela",
                "Record a window",
                "Enregistrer une fenêtre",
            ),
            Self::RecordRegion => {
                localized("Gravar uma área", "Record an area", "Enregistrer une zone")
            }
            Self::CaptureBar => localized(
                "Abrir os controles de captura",
                "Open capture controls",
                "Ouvrir les commandes de capture",
            ),
            Self::StopRecording => localized(
                "Parar a gravação",
                "Stop recording",
                "Arrêter l’enregistrement",
            ),
            Self::History => localized(
                "Abrir o histórico",
                "Open capture history",
                "Ouvrir l’historique",
            ),
            Self::ScrollVertical => localized(
                "Capturar rolagem vertical",
                "Capture vertical scrolling",
                "Capturer un défilement vertical",
            ),
            Self::ScrollHorizontal => localized(
                "Capturar rolagem horizontal",
                "Capture horizontal scrolling",
                "Capturer un défilement horizontal",
            ),
            Self::ExtractText => localized(
                "Copiar texto de uma área",
                "Copy text from an area",
                "Copier le texte d’une zone",
            ),
            Self::ScanQr => localized(
                "Ler código QR de uma área",
                "Scan QR from an area",
                "Lire un code QR dans une zone",
            ),
        }
    }
}

const MODIFIERS: u32 = MOD_ALT.0 | MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_WIN.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Chord {
    modifiers: HOT_KEY_MODIFIERS,
    key: VIRTUAL_KEY,
}

impl Chord {
    pub(super) fn new(modifiers: HOT_KEY_MODIFIERS, key: VIRTUAL_KEY) -> Option<Self> {
        // The VK values for the top-row numbers are independent of whether Shift
        // is needed to type a digit in the active layout (for example AZERTY).
        let supported_key = matches!(key.0,
            0x08 | 0x09 | 0x0d | 0x13 | 0x1b | 0x20..=0x28 | 0x2c..=0x2e |
            0x30..=0x39 | 0x41..=0x5a | 0x60..=0x7a | 0x7c..=0x87 |
            0xba..=0xc0 | 0xdb..=0xdf | 0xe2
        );
        let safe_modifiers = modifiers.0 & (MOD_ALT.0 | MOD_CONTROL.0 | MOD_WIN.0) != 0
            && modifiers.0 & !MODIFIERS == 0;
        (safe_modifiers && supported_key).then_some(Self { modifiers, key })
    }

    pub(super) fn label(self) -> String {
        let mut parts = Vec::new();
        for (flag, name) in [
            (MOD_CONTROL, "Ctrl"),
            (MOD_ALT, "Alt"),
            (MOD_SHIFT, "Shift"),
            (MOD_WIN, "Win"),
        ] {
            if self.modifiers.0 & flag.0 != 0 {
                parts.push(if flag == MOD_SHIFT {
                    localized("Shift", "Shift", "Maj")
                } else {
                    name.to_owned()
                });
            }
        }
        let key = self.key.0;
        let name = match key {
            0x30..=0x39 | 0x41..=0x5a => (key as u8 as char).to_string(),
            0x60..=0x69 => format!("{} {}", localized("Num", "Num", "Pavé"), key - 0x60),
            0x70..=0x87 => format!("F{}", key - 0x6f),
            _ => unsafe {
                let scan = MapVirtualKeyW(key as u32, MAPVK_VK_TO_VSC_EX);
                let mut buffer = [0; 64];
                let key_name_code = (((scan & 0xff) << 16) | (u32::from(scan > 0xff) << 24)) as i32;
                let len = GetKeyNameTextW(key_name_code, &mut buffer);
                if len > 0 {
                    String::from_utf16_lossy(&buffer[..len as usize])
                } else {
                    format!("0x{key:02X}")
                }
            },
        };
        parts.push(name);
        parts.join(" + ")
    }

    fn from_setting(text: &str) -> Option<Self> {
        let (modifiers, key) = text.split_once(',')?;
        Self::new(
            HOT_KEY_MODIFIERS(modifiers.parse().ok()?),
            VIRTUAL_KEY(key.parse().ok()?),
        )
    }

    fn matches_message(self, message: LPARAM) -> bool {
        let packed = message.0 as u32;
        packed >> 16 == self.key.0 as u32 && packed & MODIFIERS == self.modifiers.0
    }
}

type Mapping = [Option<Chord>; COUNT];

fn defaults() -> Mapping {
    let mut keys = [None; COUNT];
    for index in 0..3 {
        let key = VIRTUAL_KEY(b'1' as u16 + index as u16);
        keys[index] = Chord::new(MOD_ALT, key);
        keys[index + 3] = Chord::new(MOD_ALT | MOD_SHIFT, key);
    }
    keys
}

fn read_mapping(path: Option<&Path>) -> Mapping {
    let mut mapping = defaults();
    let Some(settings) = path.and_then(|path| ajustes::ler(path).ok()) else {
        return mapping;
    };
    for action in ALL {
        let slot = &mut mapping[action as usize];
        if let Some(value) = settings.get(action.setting()) {
            if value == "off" {
                *slot = None;
            } else if let Some(chord) = Chord::from_setting(value) {
                *slot = Some(chord);
            }
        }
    }
    mapping
}

fn save_mapping(path: Option<&Path>, mapping: &Mapping) -> std::io::Result<()> {
    let path = path.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
    let settings = ALL
        .into_iter()
        .map(|action| {
            let value = mapping[action as usize].map_or_else(
                || "off".to_owned(),
                |chord| format!("{},{}", chord.modifiers.0, chord.key.0),
            );
            (action.setting().to_owned(), value)
        })
        .collect::<BTreeMap<_, _>>();
    std::fs::create_dir_all(path.parent().unwrap())?;
    ajustes::gravar(path, &settings)
}

#[derive(Clone, Copy)]
pub(super) struct Binding {
    pub(super) action: Action,
    pub(super) chord: Option<Chord>,
    pub(super) active: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum BindingError {
    Unavailable(Chord),
    Save,
    Restore,
    NotReady,
}

impl BindingError {
    pub(super) fn label(&self) -> String {
        match self {
            Self::Unavailable(chord) => {
                let reason = localized(
                    "Atalho indisponível",
                    "Shortcut unavailable",
                    "Raccourci indisponible",
                );
                format!("{} · {}", reason, chord.label())
            }
            Self::Save => localized(
                "Não foi possível salvar os atalhos.",
                "Could not save shortcuts.",
                "Impossible d’enregistrer les raccourcis.",
            ),
            Self::Restore => localized(
                "Não foi possível restaurar um atalho. Verifique a lista.",
                "Could not restore a shortcut. Check the list.",
                "Impossible de rétablir un raccourci. Vérifiez la liste.",
            ),
            Self::NotReady => localized(
                "Os atalhos não estão disponíveis agora.",
                "Shortcuts are currently unavailable.",
                "Les raccourcis sont momentanément indisponibles.",
            ),
        }
    }
}

struct Hotkeys {
    hwnd: HWND,
    path: Option<PathBuf>,
    configured: Mapping,
    registered: Mapping,
    before_pause: Option<Mapping>,
}

impl Hotkeys {
    fn new(hwnd: HWND, path: Option<PathBuf>) -> Self {
        let configured = read_mapping(path.as_deref());
        Self {
            hwnd,
            path,
            configured,
            registered: [None; COUNT],
            before_pause: None,
        }
    }

    fn register(&mut self, index: usize, chord: Chord) -> Result<(), BindingError> {
        if self.registered[index] == Some(chord) {
            return Ok(());
        }
        if self.registered[index].is_some() {
            return Err(BindingError::Unavailable(chord));
        }
        unsafe {
            RegisterHotKey(
                self.hwnd,
                (FIRST_ID + index) as i32,
                chord.modifiers | MOD_NOREPEAT,
                chord.key.0 as u32,
            )
            .map_err(|_| BindingError::Unavailable(chord))?;
        }
        self.registered[index] = Some(chord);
        Ok(())
    }

    fn unregister(&mut self, index: usize) -> bool {
        if self.registered[index].is_none() {
            return true;
        }
        let released = unsafe { UnregisterHotKey(self.hwnd, (FIRST_ID + index) as i32).is_ok() };
        if released {
            self.registered[index] = None;
        }
        released
    }

    fn register_configured(&mut self) {
        for (index, chord) in self.configured.into_iter().enumerate() {
            if let Some(chord) = chord {
                let _ = self.register(index, chord);
            }
        }
    }

    fn restore(&mut self, before: Mapping) -> bool {
        let mut ok = true;
        for (index, chord) in before.into_iter().enumerate() {
            if self.registered[index] != chord {
                ok &= self.unregister(index);
            }
        }
        for (index, chord) in before.into_iter().enumerate() {
            if let Some(chord) = chord {
                ok &= self.register(index, chord).is_ok();
            }
        }
        ok
    }

    fn apply(&mut self, next: Mapping, affected: [bool; COUNT]) -> Result<(), BindingError> {
        if self.before_pause.is_some() {
            return Err(BindingError::NotReady);
        }
        let before = self.registered;
        let attempt = (|| {
            for (index, &affected) in affected.iter().enumerate() {
                if affected && self.registered[index] != next[index] && !self.unregister(index) {
                    return Err(BindingError::Restore);
                }
            }
            for (index, chord) in next.into_iter().enumerate() {
                if let Some(chord) = chord.filter(|_| affected[index]) {
                    self.register(index, chord)?;
                }
            }
            if next != self.configured {
                save_mapping(self.path.as_deref(), &next).map_err(|_| BindingError::Save)?;
            }
            Ok(())
        })();
        if let Err(error) = attempt {
            return Err(if self.restore(before) {
                error
            } else {
                BindingError::Restore
            });
        }
        self.configured = next;
        Ok(())
    }

    fn set(&mut self, action: Action, chord: Option<Chord>) -> Result<(), BindingError> {
        let index = action as usize;
        let mut next = self.configured;
        let mut affected = [false; COUNT];
        affected[index] = true;
        if let Some(other) = next
            .iter()
            .enumerate()
            .position(|(i, &current)| i != index && chord.is_some() && current == chord)
        {
            next[other] = next[index];
            affected[other] = true;
        }
        next[index] = chord;
        self.apply(next, affected)
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        for index in 0..COUNT {
            self.unregister(index);
        }
    }
}

thread_local! {
    static STATE: RefCell<Option<Hotkeys>> = const { RefCell::new(None) };
}

pub(super) fn init(hwnd: HWND) {
    shutdown();
    let path = ajustes::caminho_padrao().map(|path| path.with_file_name("captura-atalhos.txt"));
    let mut hotkeys = Hotkeys::new(hwnd, path);
    hotkeys.register_configured();
    STATE.with(|state| *state.borrow_mut() = Some(hotkeys));
}

pub(super) fn shutdown() {
    STATE.with(|state| {
        state.borrow_mut().take();
    });
}

pub(super) fn dispatch(id: WPARAM, message: LPARAM) -> Option<Action> {
    let index = id.0.checked_sub(FIRST_ID)?;
    STATE.with(|state| {
        let state = state.borrow();
        let hotkeys = state
            .as_ref()
            .filter(|hotkeys| hotkeys.before_pause.is_none())?;
        let chord = (*hotkeys.registered.get(index)?)?;
        (hotkeys.configured[index] == Some(chord) && chord.matches_message(message))
            .then(|| ALL[index])
    })
}

pub(super) fn bindings() -> Vec<Binding> {
    STATE.with(|state| {
        let state = state.borrow();
        let Some(hotkeys) = state.as_ref() else {
            return Vec::new();
        };
        let active = hotkeys.before_pause.unwrap_or(hotkeys.registered);
        ALL.into_iter()
            .map(|action| {
                let index = action as usize;
                let chord = hotkeys.configured[index];
                Binding {
                    action,
                    chord,
                    active: chord.is_some() && active[index] == chord,
                }
            })
            .collect()
    })
}

pub(super) fn set(action: Action, chord: Option<Chord>) -> Result<(), BindingError> {
    STATE.with(|state| {
        state
            .borrow_mut()
            .as_mut()
            .ok_or(BindingError::NotReady)?
            .set(action, chord)
    })
}

pub(super) fn reset() -> Result<(), BindingError> {
    STATE.with(|state| {
        state
            .borrow_mut()
            .as_mut()
            .ok_or(BindingError::NotReady)?
            .apply(defaults(), [true; COUNT])
    })
}

pub(super) fn pause() {
    STATE.with(|state| {
        if let Some(hotkeys) = state
            .borrow_mut()
            .as_mut()
            .filter(|s| s.before_pause.is_none())
        {
            hotkeys.before_pause = Some(hotkeys.registered);
            for index in 0..COUNT {
                hotkeys.unregister(index);
            }
        }
    });
}

pub(super) fn resume() {
    STATE.with(|state| {
        if let Some(hotkeys) = state.borrow_mut().as_mut() {
            if hotkeys.before_pause.take().is_some() {
                hotkeys.register_configured();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use comum::windows::core::w;
    use comum::windows::Win32::UI::WindowsAndMessaging::*;
    use std::time::{Duration, Instant, SystemTime};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let time = SystemTime::UNIX_EPOCH.elapsed().unwrap().as_nanos();
            let dir =
                std::env::temp_dir().join(format!("wacos-hotkeys-{}-{time}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            Self(dir)
        }

        fn settings(&self) -> PathBuf {
            self.0.join("hotkeys.txt")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.settings());
            let _ = std::fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn settings_preserve_disabled_and_layout_independent_number_keys() {
        let fixture = Fixture::new();
        let path = fixture.settings();
        let baseline = defaults();
        assert_eq!(
            baseline[Action::ScreenshotScreen as usize],
            Chord::new(MOD_ALT, VK_1)
        );
        assert_eq!(
            baseline[Action::RecordWindow as usize],
            Chord::new(MOD_ALT | MOD_SHIFT, VK_2)
        );
        let mut keys = baseline;
        keys[Action::ScreenshotScreen as usize] = None;
        keys[Action::History as usize] = Chord::new(MOD_CONTROL | MOD_ALT, VK_NUMPAD1);
        save_mapping(Some(&path), &keys).unwrap();
        assert_eq!(read_mapping(Some(&path)), keys);
        assert!(Chord::new(MOD_ALT, VK_F12).is_none());
        assert!(Chord::new(MOD_SHIFT, VK_1).is_none());
    }

    #[test]
    #[ignore = "uses the interactive desktop for SendInput; boundary is a private message window"]
    fn registered_shortcuts_deliver_input_and_roll_back_changes() {
        let fixture = Fixture::new();
        let modifiers = MOD_CONTROL | MOD_ALT | MOD_SHIFT;
        let first = Chord::new(modifiers, VK_F21).unwrap();
        let second = Chord::new(modifiers, VK_F22).unwrap();
        let conflict = Chord::new(modifiers, VK_F23).unwrap();
        let available = Chord::new(modifiers, VK_F24).unwrap();
        let first_index = Action::ScreenshotScreen as usize;
        let second_index = Action::ScreenshotWindow as usize;
        let create = || unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let hwnd = create();
        let owner = create();
        let mut keys = [None; COUNT];
        keys[first_index] = Some(first);
        keys[second_index] = Some(second);
        save_mapping(Some(&fixture.settings()), &keys).unwrap();

        unsafe {
            RegisterHotKey(owner, 1, modifiers | MOD_NOREPEAT, conflict.key.0 as u32).unwrap();
        }
        let mut hotkeys = Hotkeys::new(hwnd, Some(fixture.settings()));
        hotkeys.register_configured();
        assert_eq!(hotkeys.registered, keys);
        // An external conflict and a filesystem failure both keep the old registration.
        assert_eq!(
            hotkeys.set(Action::ScreenshotScreen, Some(conflict)),
            Err(BindingError::Unavailable(conflict))
        );
        assert_eq!(hotkeys.registered, keys);
        let path = hotkeys.path.take();
        assert_eq!(
            hotkeys.set(Action::ScreenshotScreen, Some(available)),
            Err(BindingError::Save)
        );
        hotkeys.path = path;
        assert_eq!(hotkeys.registered, keys);
        assert_eq!(read_mapping(Some(&fixture.settings())), keys);
        STATE.with(|state| *state.borrow_mut() = Some(hotkeys));
        set(Action::ScreenshotScreen, Some(second)).unwrap();
        assert_eq!(bindings()[first_index].chord, Some(second));
        assert_eq!(bindings()[second_index].chord, Some(first));
        assert_eq!(
            read_mapping(Some(&fixture.settings()))[first_index],
            Some(second)
        );

        fn key(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            }
        }
        let inputs = [
            key(VK_CONTROL, KEYBD_EVENT_FLAGS(0)),
            key(VK_MENU, KEYBD_EVENT_FLAGS(0)),
            key(VK_SHIFT, KEYBD_EVENT_FLAGS(0)),
            key(VK_F22, KEYBD_EVENT_FLAGS(0)),
            key(VK_F22, KEYBD_EVENT_FLAGS(0)),
            key(VK_F22, KEYEVENTF_KEYUP),
            key(VK_SHIFT, KEYEVENTF_KEYUP),
            key(VK_MENU, KEYEVENTF_KEYUP),
            key(VK_CONTROL, KEYEVENTF_KEYUP),
        ];
        unsafe {
            assert_eq!(
                SendInput(&inputs, std::mem::size_of::<INPUT>() as i32),
                inputs.len() as u32
            );
        }
        let mut messages = Vec::new();
        let deadline = Instant::now() + Duration::from_millis(250);
        while Instant::now() < deadline {
            let mut message = MSG::default();
            if unsafe {
                PeekMessageW(&mut message, hwnd, WM_HOTKEY, WM_HOTKEY, PM_REMOVE).as_bool()
            } {
                messages.push(dispatch(message.wParam, message.lParam));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(messages, vec![Some(Action::ScreenshotScreen)]);
        pause();
        let packed = LPARAM(((second.key.0 as u32) << 16 | modifiers.0) as isize);
        assert_eq!(dispatch(WPARAM(FIRST_ID + first_index), packed), None);
        resume();
        assert_eq!(
            dispatch(WPARAM(FIRST_ID + first_index), packed),
            Some(Action::ScreenshotScreen)
        );
        set(Action::ScreenshotScreen, None).unwrap();
        assert_eq!(dispatch(WPARAM(FIRST_ID + first_index), packed), None);
        assert!(bindings()[first_index].chord.is_none());
        shutdown();
        unsafe {
            UnregisterHotKey(owner, 1).unwrap();
            DestroyWindow(owner).unwrap();
            DestroyWindow(hwnd).unwrap();
        }
    }
}
