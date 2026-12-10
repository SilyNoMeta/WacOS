//! menubar.cpp: a barra de menus no topo, como no macOS: logo (menu do sistema), nome do app ativo em negrito, menus do
//! app (os do menu Win32 real dele, ou os próprios para apps sem menu); à direita relógio, Central de Controle,
//! Spotlight, fonte de entrada, Wi-Fi, bateria, som, Bluetooth, uso do sistema e os ícones fixados da bandeja. Uma barra
//! em cada monitor; ocultar automaticamente; barra embaixo (na linha do Dock); barra de vidro.
#![allow(dead_code)]

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, Ordering};
use std::sync::Mutex;

use comum::capture_destination::{self, CaptureKind};
use comum::ctxmenu::Item;
use comum::monitor::MonitorTab;
use comum::windows::core::*;
use comum::windows::Win32::Devices::Bluetooth::*;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Globalization::*;
use comum::windows::Win32::Graphics::Direct2D::Common::*;
use comum::windows::Win32::Graphics::Direct2D::*;
use comum::windows::Win32::Graphics::DirectWrite::*;
use comum::windows::Win32::Graphics::Dwm::*;
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::Graphics::Imaging::*;
use comum::windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use comum::windows::Win32::Media::Audio::*;
use comum::windows::Win32::NetworkManagement::IpHelper::*;
use comum::windows::Win32::NetworkManagement::WiFi::*;
use comum::windows::Win32::Security::*;
use comum::windows::Win32::System::Com::*;
use comum::windows::Win32::System::Performance::*;
use comum::windows::Win32::System::Power::*;
use comum::windows::Win32::System::Registry::*;
use comum::windows::Win32::System::Shutdown::*;
use comum::windows::Win32::System::SystemInformation::*;
use comum::windows::Win32::System::Threading::*;
use comum::windows::Win32::System::WindowsProgramming::GetUserNameW;
use comum::windows::Win32::UI::Controls::WM_MOUSELEAVE;
use comum::windows::Win32::UI::HiDpi::*;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::Shell::PropertiesSystem::*;
use comum::windows::Win32::UI::Shell::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::*;

use crate::apps::{self, App};
use crate::bloqueio;
use crate::alertas;
use crate::siri;
use crate::som;
use crate::sobre;
use crate::ilha;
use crate::spotlight;
use crate::central;
use crate::notificacoes;
use crate::medidores_amostras::{Detalhes, MedidoresAmostras, MedidoresDetalhes, TaxasRede};
#[path = "medidores_painel.rs"]
mod medidores_painel;
use comum::windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use crate::tray::{self, TrayIcon};
use crate::{backdrop, liquid, log, shell, ui};

#[path = "caffeine_menu.rs"]
mod caffeine_menu;

const BAR_PT_SEQUOIA: f32 = 26.0;
/// issue #68: Ajustes > Central de Controle > "Altura da barra de menus" (barra_altura = menor | padrao | maior): -3 ou
/// +6 pt sobre a do tema. Lida no máximo uma vez por segundo (a altura é usada a cada desenho).
fn bar_extra() -> f32 {
    static V: Global<(f32, u64)> = Global::new((0.0, 0));
    let v = V.get();
    let agora = unsafe { comum::windows::Win32::System::SystemInformation::GetTickCount64() };
    if v.1 == 0 || agora - v.1 > 1000 {
        v.1 = agora;
        let a = shell::setting("barra_altura", "padrao");
        v.0 = if a == "maior" {
            6.0
        } else if a == "menor" {
            -3.0
        } else {
            0.0
        };
    }
    v.0
}
/// altura da barra: Tahoe 30 pt (medido no macOS 26), Leopard 22 pt, Sequoia 26 (mais a escolha do issue #68)
pub fn bar_pt() -> f32 {
    (if liquid::on() {
        30.0
    } else if liquid::leopard() {
        22.0
    } else {
        BAR_PT_SEQUOIA
    }) + bar_extra()
}
/// espaço de cada lado de um ícone de status (Mac: ~10 pt; Tahoe ~8)
fn pad() -> f32 {
    if liquid::on() {
        8.0
    } else {
        10.0
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Logo,
    App,
    Menu,
    Tray,
    Net,
    Spot,
    Cc,
    Clock,
    Desktop,
    Letra,
    More,
    Batt,
    Sound,
    Bt,
    Input,
    Siri,
    Capture,
    Caffeine,
    Stats(MonitorTab),
}
#[derive(Clone, Copy)]
struct Hit {
    r: RectF,
    kind: Kind,
    index: i32,
}
#[derive(Default)]
struct BarState {
    s: ui::Surface,
    hits: Vec<Hit>,
    tray_ids: HashMap<usize, TrayIdentity>,
}
/// o estado (globais g_* do C++), só da thread da interface
struct St {
    bar: HWND,
    owner: HWND,
    state: HashMap<isize, BarState>,
    extras: Vec<HWND>,
    cur: HWND,
    open_bar: HWND,
    open: Option<(Kind, i32)>,
    vao_e: i32,
    vao_d: i32,
    fg: HWND,
    app_name: String,
    titles: Vec<String>,
    hmenu: HMENU,
    finder_active: bool,
    tf: Option<IDWriteTextFormat>,
    tf_bold: Option<IDWriteTextFormat>,
    tf_icon: Option<IDWriteTextFormat>,
    tf_badge: Option<IDWriteTextFormat>,
    overflow: bool,
    st: Status,
    closed_hit: Option<(HWND, Kind, i32)>,
    closed_hit_at: u32,
    trocando: bool,
    top: (f32, f32, f32),
    icon_cache: Vec<(isize, u32, Vec<u8>)>,
    vidro: HashMap<isize, HWND>,
    vidro_ult: HashMap<isize, (RECT, bool, bool)>,
    fs_on: bool,
    fs_mon: HMONITOR,
    fs_revela: bool,
    revelada: bool,
    last_sig: String,
    desktop_name: String,
    desktop_number: usize,
    /// modo foto: largura e altura da barra (DIP)
    foto: Option<(f32, f32)>,
}
static ST: Global<Option<St>> = Global::new(None);
fn s() -> &'static mut St {
    ST.get().get_or_insert_with(|| St {
        bar: HWND::default(),
        owner: HWND::default(),
        state: HashMap::new(),
        extras: Vec::new(),
        cur: HWND::default(),
        open_bar: HWND::default(),
        open: None,
        vao_e: 0,
        vao_d: 0,
        fg: HWND::default(),
        app_name: "Finder".into(),
        titles: Vec::new(),
        hmenu: HMENU::default(),
        finder_active: true,
        tf: None,
        tf_bold: None,
        tf_icon: None,
        tf_badge: None,
        overflow: false,
        st: Status { cpu: -1, gpu: -1, ram: -1, disk: -1, ..Default::default() },
        closed_hit: None,
        closed_hit_at: 0,
        trocando: false,
        top: (0.5, 0.5, 0.5),
        icon_cache: Vec::new(),
        vidro: HashMap::new(),
        vidro_ult: HashMap::new(),
        fs_on: false,
        fs_mon: HMONITOR::default(),
        fs_revela: false,
        revelada: false,
        last_sig: String::new(),
        desktop_name: String::new(),
        desktop_number: 0,
        foto: None,
    })
}
fn cur() -> HWND {
    if s().cur.0.is_null() {
        s().bar
    } else {
        s().cur
    }
}
fn bs() -> &'static mut BarState {
    let k = cur().0 as isize;
    s().state.entry(k).or_default()
}
fn tr_(t: &str) -> String {
    tr(t)
}
// ---- ícones da bandeja que aparecem na barra (só os fixados, como no Mac)
fn shown() -> Vec<String> {
    shell::setting("barra_icones", "").split('|').filter(|x| !x.is_empty()).map(String::from).collect()
}
/// sem dica, o nome do programa dono (Discord.exe -> Discord; issue #30)
pub fn programa_do_icone(h: HWND) -> String {
    static NOMES: Global<Option<HashMap<(isize, u32), String>>> = Global::new(None);
    let mut pid = 0;
    if h.0.is_null() || unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) } == 0 || pid == 0 {
        return String::new();
    }
    let m = NOMES.get().get_or_insert_with(HashMap::new);
    if let Some(n) = m.get(&(h.0 as isize, pid)) {
        return n.clone();
    }
    let mut nome = crate::apps::exe_of_pid(pid);
    nome = nome.rsplit('\\').next().unwrap_or("").to_string();
    if nome.to_lowercase().ends_with(".exe") {
        nome.truncate(nome.len() - 4);
    }
    let mut c = nome.chars();
    if let Some(f) = c.next() {
        nome = f.to_uppercase().collect::<String>() + c.as_str();
    }
    if m.len() > 256 {
        m.clear();
    }
    m.insert((h.0 as isize, pid), nome.clone());
    nome
}
/// nome estável: a dica até a primeira quebra de linha ou ":"; sem dica, o programa
pub fn tray_key(t: &TrayIcon) -> String {
    let k: String = t.tip.split(['\r', '\n', ':']).next().unwrap_or("").trim_end().to_string();
    if k.is_empty() {
        programa_do_icone(t.hwnd)
    } else {
        k
    }
}
/// a chave que se guarda desde o issue #237: "@programa" (mais "#{GUID}" quando o ícone tem GUID). Apps que trocam a dica
/// enquanto rodam (Vikey: "Vikey", "Vikey – Tiếng Việt", "Vikey – English") voltavam para a setinha a cada troca, porque a
/// chave era a dica. O uid fica de fora: alguns apps sorteiam um a cada vez que abrem (MSI Afterburner). As chaves antigas
/// (a dica) continuam valendo até o ícone ser fixado de novo. O GUID sai no formato do StringFromGUID2 do C++ (as duas
/// edições leem o mesmo ajustes.txt).
fn tray_id(t: &TrayIcon) -> String {
    let p = programa_do_icone(t.hwnd);
    if p.is_empty() {
        return String::new();
    }
    let g = &t.guid;
    if g.data1 != 0 || g.data2 != 0 || g.data3 != 0 || g.data4 != [0u8; 8] {
        let d = g.data4;
        return format!(
            "@{p}#{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
            g.data1, g.data2, g.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
        );
    }
    format!("@{p}")
}
fn tray_exact_id(t: &TrayIcon, id: &str) -> String {
    if t.guid == GUID::zeroed() && !id.is_empty() {
        format!("{id}#uid={}", t.uid)
    } else {
        id.to_string()
    }
}
pub fn is_shown(t: &TrayIcon) -> bool {
    let legenda = tray_key(t);
    let id = tray_id(t);
    let exato = tray_exact_id(t, &id);
    let ocultos = shell::setting("barra_icones_ocultos", "");
    let excluido = |k: &str| !k.is_empty() && ocultos.split('|').any(|a| a.eq_ignore_ascii_case(k));
    !excluido(&exato) && (is_pinned(t) || (
        shell::setting("barra_icones_todos", "0") == "1" && !excluido(&legenda) && !excluido(&id)
    ))
}
fn is_pinned(t: &TrayIcon) -> bool {
    let k = tray_key(t).to_lowercase();
    let id = tray_id(t).to_lowercase();
    let exato = tray_exact_id(t, &id);
    shown().iter().any(|s| {
        let s = s.to_lowercase();
        s == k || (!id.is_empty() && (s == id || s == exato))
    })
}
fn set_shown(t: &TrayIcon, on: bool) {
    let legenda = tray_key(t);
    let id = tray_id(t);
    let exato = tray_exact_id(t, &id);
    // Ícones sem GUID do mesmo programa compartilham os registros antigos.
    // Uma nova escolha para um deles precisa distinguir o UID.
    let compartilhado = t.guid == GUID::zeroed() && !id.is_empty() && tray::icons().iter()
        .any(|outro| TrayIdentity::of(t) != TrayIdentity::of(outro) && tray_id(outro) == id);
    let chave = if compartilhado { &exato } else if id.is_empty() { &legenda } else { &id };
    let corresponde = |x: &str| x.eq_ignore_ascii_case(&exato)
        || (!compartilhado && (x.eq_ignore_ascii_case(&id) || x.eq_ignore_ascii_case(&legenda)));
    let mut fixados: Vec<_> = shown().into_iter().filter(|x| !corresponde(x)).collect();
    if on {
        fixados.push(chave.clone());
    }
    shell::set_setting("barra_icones", &fixados.join("|"));
    let ocultos = shell::setting("barra_icones_ocultos", "");
    let mut excecoes: Vec<_> = ocultos.split('|').filter(|x| !x.is_empty() && !corresponde(x)).collect();
    if !on && (shell::setting("barra_icones_todos", "0") == "1" || is_pinned(t)) {
        excecoes.push(chave);
    }
    let novo = excecoes.join("|");
    if novo != ocultos {
        shell::set_setting("barra_icones_ocultos", &novo);
    }
}
/// tira os & e separa o atalho depois do Tab
fn clean(s: &str) -> (String, String) {
    let (mut out, mut atalho) = (String::new(), String::new());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\t' {
            atalho = it.collect();
            break;
        }
        if c == '&' {
            if it.peek() == Some(&'&') {
                out.push('&');
                it.next();
            }
            continue;
        }
        out.push(c);
    }
    (out, atalho)
}
// ---- teclas para os menus genéricos (apps sem menu Win32): mandadas ao app ativo
fn send_keys(keys: &[u16]) {
    let mut v: Vec<INPUT> = Vec::new();
    for &k in keys {
        v.push(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(k), ..Default::default() } } });
    }
    for &k in keys.iter().rev() {
        v.push(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(k), dwFlags: KEYEVENTF_KEYUP, ..Default::default() } } });
    }
    unsafe {
        SendInput(&v, std::mem::size_of::<INPUT>() as i32);
    }
}
struct KeyCmd {
    id: i32,
    label: &'static str,
    shortcut: &'static str,
    keys: &'static [u16],
}
const CTRL: u16 = 0x11;
const SHIFT: u16 = 0x10;
const ALT: u16 = 0x12;
const fn k(c: u8) -> u16 {
    c as u16
}
/// ids 1000+: atalhos de teclado mandados ao app
static KEY_CMDS: &[KeyCmd] = &[
    KeyCmd { id: 1001, label: "Nova Janela", shortcut: "Ctrl+N", keys: &[CTRL, k(b'N')] },
    KeyCmd { id: 1002, label: "Abrir…", shortcut: "Ctrl+O", keys: &[CTRL, k(b'O')] },
    KeyCmd { id: 1003, label: "Fechar Janela", shortcut: "Ctrl+W", keys: &[CTRL, k(b'W')] },
    KeyCmd { id: 1004, label: "Salvar", shortcut: "Ctrl+S", keys: &[CTRL, k(b'S')] },
    KeyCmd { id: 1005, label: "Imprimir…", shortcut: "Ctrl+P", keys: &[CTRL, k(b'P')] },
    KeyCmd { id: 1010, label: "Desfazer", shortcut: "Ctrl+Z", keys: &[CTRL, k(b'Z')] },
    KeyCmd { id: 1011, label: "Refazer", shortcut: "Ctrl+Y", keys: &[CTRL, k(b'Y')] },
    KeyCmd { id: 1012, label: "Recortar", shortcut: "Ctrl+X", keys: &[CTRL, k(b'X')] },
    KeyCmd { id: 1013, label: "Copiar", shortcut: "Ctrl+C", keys: &[CTRL, k(b'C')] },
    KeyCmd { id: 1014, label: "Colar", shortcut: "Ctrl+V", keys: &[CTRL, k(b'V')] },
    KeyCmd { id: 1015, label: "Selecionar Tudo", shortcut: "Ctrl+A", keys: &[CTRL, k(b'A')] },
    KeyCmd { id: 1016, label: "Buscar", shortcut: "Ctrl+F", keys: &[CTRL, k(b'F')] },
    KeyCmd { id: 1020, label: "Nova Aba", shortcut: "Ctrl+T", keys: &[CTRL, k(b'T')] },
    KeyCmd { id: 1021, label: "Nova Pasta", shortcut: "Ctrl+Shift+N", keys: &[CTRL, SHIFT, k(b'N')] },
    KeyCmd { id: 1022, label: "Obter Informações", shortcut: "Ctrl+I", keys: &[CTRL, k(b'I')] },
    KeyCmd { id: 1023, label: "Mover para o Lixo", shortcut: "Delete", keys: &[0x2E] },
    KeyCmd { id: 1030, label: "como Ícones", shortcut: "Ctrl+1", keys: &[CTRL, k(b'1')] },
    KeyCmd { id: 1031, label: "como Lista", shortcut: "Ctrl+2", keys: &[CTRL, k(b'2')] },
    KeyCmd { id: 1032, label: "como Colunas", shortcut: "Ctrl+3", keys: &[CTRL, k(b'3')] },
    KeyCmd { id: 1033, label: "como Galeria", shortcut: "Ctrl+4", keys: &[CTRL, k(b'4')] },
    KeyCmd { id: 1034, label: "Mostrar Opções de Visualização", shortcut: "Ctrl+J", keys: &[CTRL, k(b'J')] },
    KeyCmd { id: 1040, label: "Voltar", shortcut: "Alt+←", keys: &[ALT, 0x25] },
    KeyCmd { id: 1041, label: "Avançar", shortcut: "Alt+→", keys: &[ALT, 0x27] },
    KeyCmd { id: 1042, label: "Pasta Superior", shortcut: "Ctrl+↑", keys: &[CTRL, 0x26] },
    KeyCmd { id: 1043, label: "Ir para a Pasta…", shortcut: "Ctrl+Shift+G", keys: &[CTRL, SHIFT, k(b'G')] },
    KeyCmd { id: 1050, label: "Ajuda", shortcut: "F1", keys: &[0x70] },
    KeyCmd { id: 1051, label: "Ajustes…", shortcut: "Ctrl+,", keys: &[CTRL, 0xBC] },
    // menus próprios dos apps sem menu Win32 (app_menus): os atalhos do Windows de cada um
    KeyCmd { id: 5001, label: "Nova Janela Anônima", shortcut: "Ctrl+Shift+N", keys: &[CTRL, SHIFT, k(b'N')] },
    KeyCmd { id: 5002, label: "Reabrir Aba Fechada", shortcut: "Ctrl+Shift+T", keys: &[CTRL, SHIFT, k(b'T')] },
    KeyCmd { id: 5003, label: "Abrir Arquivo…", shortcut: "Ctrl+O", keys: &[CTRL, k(b'O')] },
    KeyCmd { id: 5004, label: "Abrir Local…", shortcut: "Ctrl+L", keys: &[CTRL, k(b'L')] },
    KeyCmd { id: 5005, label: "Fechar Janela", shortcut: "Ctrl+Shift+W", keys: &[CTRL, SHIFT, k(b'W')] },
    KeyCmd { id: 5006, label: "Fechar Aba", shortcut: "Ctrl+W", keys: &[CTRL, k(b'W')] },
    KeyCmd { id: 5007, label: "Salvar Página Como…", shortcut: "Ctrl+S", keys: &[CTRL, k(b'S')] },
    KeyCmd { id: 5010, label: "Sempre Mostrar a Barra de Favoritos", shortcut: "Ctrl+Shift+B", keys: &[CTRL, SHIFT, k(b'B')] },
    KeyCmd { id: 5011, label: "Parar", shortcut: "Esc", keys: &[0x1B] },
    KeyCmd { id: 5012, label: "Recarregar Esta Página", shortcut: "Ctrl+R", keys: &[CTRL, k(b'R')] },
    KeyCmd { id: 5013, label: "Forçar Recarregamento", shortcut: "Ctrl+Shift+R", keys: &[CTRL, SHIFT, k(b'R')] },
    KeyCmd { id: 5014, label: "Entrar em Tela Cheia", shortcut: "F11", keys: &[0x7A] },
    KeyCmd { id: 5015, label: "Tamanho Real", shortcut: "Ctrl+0", keys: &[CTRL, k(b'0')] },
    KeyCmd { id: 5016, label: "Ampliar", shortcut: "Ctrl+=", keys: &[CTRL, 0xBB] },
    KeyCmd { id: 5017, label: "Reduzir", shortcut: "Ctrl+-", keys: &[CTRL, 0xBD] },
    KeyCmd { id: 5018, label: "Ferramentas do Desenvolvedor", shortcut: "Ctrl+Shift+I", keys: &[CTRL, SHIFT, k(b'I')] },
    KeyCmd { id: 5019, label: "Ver Código-Fonte", shortcut: "Ctrl+U", keys: &[CTRL, k(b'U')] },
    KeyCmd { id: 5020, label: "Página Inicial", shortcut: "Alt+Home", keys: &[ALT, 0x24] },
    KeyCmd { id: 5021, label: "Mostrar Histórico Completo", shortcut: "Ctrl+H", keys: &[CTRL, k(b'H')] },
    KeyCmd { id: 5022, label: "Limpar Dados de Navegação…", shortcut: "Ctrl+Shift+Del", keys: &[CTRL, SHIFT, 0x2E] },
    KeyCmd { id: 5030, label: "Gerenciador de Favoritos", shortcut: "Ctrl+Shift+O", keys: &[CTRL, SHIFT, k(b'O')] },
    KeyCmd { id: 5031, label: "Adicionar Esta Página aos Favoritos…", shortcut: "Ctrl+D", keys: &[CTRL, k(b'D')] },
    KeyCmd { id: 5032, label: "Adicionar Todas as Abas aos Favoritos…", shortcut: "Ctrl+Shift+D", keys: &[CTRL, SHIFT, k(b'D')] },
    KeyCmd { id: 5040, label: "Selecionar Próxima Aba", shortcut: "Ctrl+Tab", keys: &[CTRL, 0x09] },
    KeyCmd { id: 5041, label: "Selecionar Aba Anterior", shortcut: "Ctrl+Shift+Tab", keys: &[CTRL, SHIFT, 0x09] },
    KeyCmd { id: 5050, label: "Downloads", shortcut: "Ctrl+J", keys: &[CTRL, k(b'J')] },
    KeyCmd { id: 5051, label: "Gerenciador de Tarefas", shortcut: "Shift+Esc", keys: &[SHIFT, 0x1B] },
    KeyCmd { id: 5060, label: "Central de Ajuda", shortcut: "F1", keys: &[0x70] },
    KeyCmd { id: 5070, label: "Refazer", shortcut: "Ctrl+Shift+Z", keys: &[CTRL, SHIFT, k(b'Z')] },
    KeyCmd { id: 5071, label: "Recarregar", shortcut: "Ctrl+R", keys: &[CTRL, k(b'R')] },
    KeyCmd { id: 5072, label: "Busca Rápida", shortcut: "Ctrl+K", keys: &[CTRL, k(b'K')] },
    KeyCmd { id: 5073, label: "Atalhos de Teclado", shortcut: "Ctrl+/", keys: &[CTRL, 0x6F] },
    KeyCmd { id: 5080, label: "Nova Conversa", shortcut: "Ctrl+N", keys: &[CTRL, k(b'N')] },
    KeyCmd { id: 5081, label: "Novo Grupo", shortcut: "Ctrl+Shift+N", keys: &[CTRL, SHIFT, k(b'N')] },
    // Spotify
    KeyCmd { id: 5100, label: "Nova Playlist", shortcut: "Ctrl+N", keys: &[CTRL, k(b'N')] },
    KeyCmd { id: 5101, label: "Reproduzir/Pausar", shortcut: "Espaço", keys: &[0x20] },
    KeyCmd { id: 5102, label: "Próxima", shortcut: "Ctrl+→", keys: &[CTRL, 0x27] },
    KeyCmd { id: 5103, label: "Anterior", shortcut: "Ctrl+←", keys: &[CTRL, 0x25] },
    KeyCmd { id: 5104, label: "Aumentar Volume", shortcut: "Ctrl+↑", keys: &[CTRL, 0x26] },
    KeyCmd { id: 5105, label: "Diminuir Volume", shortcut: "Ctrl+↓", keys: &[CTRL, 0x28] },
    KeyCmd { id: 5106, label: "Repetir", shortcut: "Ctrl+R", keys: &[CTRL, k(b'R')] },
    KeyCmd { id: 5107, label: "Aleatório", shortcut: "Ctrl+S", keys: &[CTRL, k(b'S')] },
    KeyCmd { id: 5108, label: "Buscar", shortcut: "Ctrl+K", keys: &[CTRL, k(b'K')] },
    // VS Code
    KeyCmd { id: 5120, label: "Novo Arquivo", shortcut: "Ctrl+N", keys: &[CTRL, k(b'N')] },
    KeyCmd { id: 5121, label: "Nova Janela", shortcut: "Ctrl+Shift+N", keys: &[CTRL, SHIFT, k(b'N')] },
    KeyCmd { id: 5122, label: "Salvar Como…", shortcut: "Ctrl+Shift+S", keys: &[CTRL, SHIFT, k(b'S')] },
    KeyCmd { id: 5123, label: "Fechar Editor", shortcut: "Ctrl+W", keys: &[CTRL, k(b'W')] },
    KeyCmd { id: 5124, label: "Substituir", shortcut: "Ctrl+H", keys: &[CTRL, k(b'H')] },
    KeyCmd { id: 5125, label: "Buscar nos Arquivos", shortcut: "Ctrl+Shift+F", keys: &[CTRL, SHIFT, k(b'F')] },
    KeyCmd { id: 5126, label: "Paleta de Comandos…", shortcut: "Ctrl+Shift+P", keys: &[CTRL, SHIFT, k(b'P')] },
    KeyCmd { id: 5127, label: "Explorador", shortcut: "Ctrl+Shift+E", keys: &[CTRL, SHIFT, k(b'E')] },
    KeyCmd { id: 5128, label: "Controle do Código-Fonte", shortcut: "Ctrl+Shift+G", keys: &[CTRL, SHIFT, k(b'G')] },
    KeyCmd { id: 5129, label: "Extensões", shortcut: "Ctrl+Shift+X", keys: &[CTRL, SHIFT, k(b'X')] },
    KeyCmd { id: 5130, label: "Ir para Arquivo…", shortcut: "Ctrl+P", keys: &[CTRL, k(b'P')] },
    KeyCmd { id: 5131, label: "Ir para Linha…", shortcut: "Ctrl+G", keys: &[CTRL, k(b'G')] },
    KeyCmd { id: 5132, label: "Iniciar Depuração", shortcut: "F5", keys: &[0x74] },
    KeyCmd { id: 5133, label: "Executar sem Depurar", shortcut: "Ctrl+F5", keys: &[CTRL, 0x74] },
    KeyCmd { id: 5134, label: "Barra Lateral", shortcut: "Ctrl+B", keys: &[CTRL, k(b'B')] },
];
fn kc(id: i32) -> Item {
    KEY_CMDS.iter().find(|k| k.id == id).map(|k| Item::new(tr(k.label), id).shortcut(k.shortcut)).unwrap_or_default()
}
fn it(label: &str, id: i32) -> Item {
    Item::new(label, id)
}
fn sep() -> Item {
    Item::sep()
}
/// menu Win32 real do app → itens do nosso menu
// issue #115: esta leitura faz SendMessageTimeoutW e laços de espera para o app dono do menu; na thread da barra (que é a
// do Dock também) um app lento ou travado congelava a barra por segundos a cada clique. Ela roda numa thread auxiliar
// com prazo (3 s): estourado o prazo, o que já foi lido é devolvido.
// Cada item lido do menu do app guarda onde está (menu e posição): o ID do nosso menu é ID_DO_APP + o índice aqui.
// Nos menus "por posição" (MNS_NOTIFYBYPOS) os IDs dos itens costumam ser 0 ou repetidos.
#[derive(Clone, Copy)]
struct ItemDoApp {
    menu: isize,
    pos: i32,
    id: u32,
}
static ITENS_DO_APP: Mutex<Vec<ItemDoApp>> = Mutex::new(Vec::new());
const ID_DO_APP: i32 = 0x4000_0000;
/// Item escolhido no menu de um app: o que o Windows faz quando o menu é dele. Issue #144 (After Effects: o menu
/// abria, mas o item não fazia nada): o menu com MNS_NOTIFYBYPOS recebe WM_MENUCOMMAND (posição + menu), não
/// WM_COMMAND, e há apps que só agem depois de ver o item destacado (WM_MENUSELECT) e o menu fechado. Numa thread:
/// o app pode demorar a responder.
fn manda_comando(target: HWND, nosso: i32) {
    let k = nosso - ID_DO_APP;
    let it = {
        let l = ITENS_DO_APP.lock().unwrap_or_else(|e| e.into_inner());
        if k < 0 || k as usize >= l.len() {
            return;
        }
        l[k as usize]
    };
    let alvo = target.0 as isize;
    std::thread::spawn(move || unsafe {
        let (target, menu) = (HWND(alvo as *mut _), HMENU(it.menu as *mut _));
        let mut mi = MENUINFO { cbSize: std::mem::size_of::<MENUINFO>() as u32, fMask: MIM_STYLE, ..Default::default() };
        let por_pos = IsMenu(menu).as_bool() && GetMenuInfo(menu, &mut mi).is_ok() && (mi.dwStyle.0 & MNS_NOTIFYBYPOS.0) != 0;
        let mut r = 0usize;
        // issue #359 (After Effects): o app só aceita o comando dentro do "laço do menu", como quando o menu dele é
        // aberto de verdade: entra no laço, abre a barra e o submenu, destaca o item, fecha e sai; o comando por último
        let mut envia = |m: u32, w: usize, l: isize| {
            SendMessageTimeoutW(target, m, WPARAM(w), LPARAM(l), SMTO_ABORTIFHUNG, 200, Some(&mut r));
        };
        let barra = GetMenu(target);
        envia(WM_ENTERMENULOOP, 0, 0);
        if IsMenu(barra).as_bool() {
            envia(WM_INITMENU, barra.0 as usize, 0);
        }
        if IsMenu(menu).as_bool() {
            envia(WM_INITMENUPOPUP, it.menu as usize, 0);
            let sel = if por_pos { it.pos as u32 } else { it.id } & 0xFFFF;
            envia(WM_MENUSELECT, sel as usize, it.menu);
        }
        envia(WM_MENUSELECT, 0xFFFF << 16, 0); // o menu fechou
        if IsMenu(menu).as_bool() {
            envia(WM_UNINITMENUPOPUP, it.menu as usize, 0);
        }
        envia(WM_EXITMENULOOP, 0, 0);
        if por_pos {
            let _ = PostMessageW(target, WM_MENUCOMMAND, WPARAM(it.pos as usize), LPARAM(it.menu));
        } else {
            let _ = PostMessageW(target, WM_COMMAND, WPARAM((it.id & 0xFFFF) as usize), LPARAM(0));
        }
        log!("menu do app: item {} (posição {}) -> {}", it.id, it.pos, if por_pos { "WM_MENUCOMMAND" } else { "WM_COMMAND" });
    });
}
fn from_hmenu(m: HMENU, depth: i32, fg: HWND, prazo: u32) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let estourou = || (unsafe { GetTickCount() }.wrapping_sub(prazo) as i32) >= 0;
    unsafe {
        let n = GetMenuItemCount(m);
        for k in 0..n.max(0) {
            if estourou() {
                break; // prazo estourado: fica o que já foi lido
            }
            let mut buf = [0u16; 256];
            let mut mi = MENUITEMINFOW { cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32, fMask: MIIM_STRING | MIIM_FTYPE | MIIM_STATE | MIIM_ID | MIIM_SUBMENU, dwTypeData: PWSTR(buf.as_mut_ptr()), cch: 255, ..Default::default() };
            if GetMenuItemInfoW(m, k as u32, true, &mut mi).is_err() {
                continue;
            }
            if mi.fType.0 & MFT_SEPARATOR.0 != 0 {
                if out.last().is_some_and(|x| !x.separator) {
                    out.push(sep());
                }
                continue;
            }
            if mi.fType.0 & MFT_OWNERDRAW.0 != 0 || buf[0] == 0 {
                continue;
            }
            let (label, atalho) = clean(&from_w(&buf));
            // o ID do nosso menu aponta para o item de verdade (manda_comando)
            let nosso = {
                let mut l = ITENS_DO_APP.lock().unwrap_or_else(|e| e.into_inner());
                l.push(ItemDoApp { menu: m.0 as isize, pos: k, id: mi.wID });
                ID_DO_APP + (l.len() - 1) as i32
            };
            let mut item = Item::new(label, nosso).shortcut(atalho);
            item.disabled = mi.fState.0 & (MFS_DISABLED.0 | MFS_GRAYED.0) != 0;
            item.checked = mi.fState.0 & MFS_CHECKED.0 != 0;
            if !mi.hSubMenu.0.is_null() {
                if !fg.0.is_null() {
                    // alguns apps só preenchem o submenu quando o item dele é destacado (o Ableton deixa "*" nos recentes)
                    let mut r = 0usize;
                    SendMessageTimeoutW(fg, WM_MENUSELECT, WPARAM(((MF_POPUP.0 | MF_HILITE.0) as usize) << 16 | k as usize), LPARAM(m.0 as isize), SMTO_ABORTIFHUNG, 200, Some(&mut r));
                    SendMessageTimeoutW(fg, WM_INITMENUPOPUP, WPARAM(mi.hSubMenu.0 as usize), LPARAM(k as isize), SMTO_ABORTIFHUNG, 200, Some(&mut r));
                    for _ in 0..12 {
                        if estourou() {
                            break;
                        }
                        let mut first = [0u16; 8];
                        GetMenuStringW(mi.hSubMenu, 0, Some(&mut first), MF_BYPOSITION);
                        if from_w(&first) != "*" {
                            break;
                        }
                        SendMessageTimeoutW(fg, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 100, Some(&mut r));
                        std::thread::sleep(std::time::Duration::from_millis(15));
                    }
                }
                if depth == 0 {
                    item.sub = from_hmenu(mi.hSubMenu, 1, fg, prazo);
                } else {
                    // nosso menu tem um nível de submenu: os mais fundos entram achatados
                    out.push(sep());
                    out.extend(from_hmenu(mi.hSubMenu, 2, fg, prazo));
                    out.push(sep());
                    continue;
                }
            }
            out.push(item);
        }
    }
    while out.last().is_some_and(|x| x.separator) {
        out.pop();
    }
    out
}
fn active_app() -> Option<&'static mut App> {
    if s().finder_active || s().fg.0.is_null() {
        if let Some(a) = apps::list().iter_mut().find(|a| a.finder) {
            return Some(a);
        }
    }
    if s().fg.0.is_null() {
        None
    } else {
        apps::of_window(s().fg)
    }
}
// ---- estado do sistema para a direita da barra
#[derive(Clone, Default, PartialEq)]
struct Status {
    wlan: bool,
    wifi_on: bool,
    wired: bool,
    batt: bool,
    charging: bool,
    pct: i32,
    bt: bool,
    sound: bool,
    muted: bool,
    phones: bool,
    vol: f32,
    hkl: isize,
    ssid: String,
    /// issue #44: uso em % (-1 = não lido)
    cpu: i32,
    gpu: i32,
    ram: i32,
    disk: i32,
    rede: Option<TaxasRede>,
    energia: Option<f64>,
    detalhes: Detalhes,
    historico_uso: [[Option<f32>; AMOSTRAS_USO]; INDICADORES.len()],
    gravando: bool,
}
/// o Wi-Fi está conectado? (o nome da rede só sai com a permissão de localização; issue #40)
fn wifi_name() -> Option<String> {
    unsafe {
        let (mut ver, mut h) = (0u32, HANDLE::default());
        if WlanOpenHandle(2, None, &mut ver, &mut h) != 0 {
            return None;
        }
        let mut ok = None;
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        if WlanEnumInterfaces(h, None, &mut list) == 0 && !list.is_null() {
            let l = &*list;
            let items = std::slice::from_raw_parts(l.InterfaceInfo.as_ptr(), l.dwNumberOfItems as usize);
            for info in items {
                if info.isState != wlan_interface_state_connected {
                    continue;
                }
                let mut ssid = String::new();
                let (mut sz, mut ca) = (0u32, std::ptr::null_mut::<c_void>());
                if WlanQueryInterface(h, &info.InterfaceGuid, wlan_intf_opcode_current_connection, None, &mut sz, &mut ca, None) == 0 && !ca.is_null() {
                    let c = &*(ca as *const WLAN_CONNECTION_ATTRIBUTES);
                    let s_ = &c.wlanAssociationAttributes.dot11Ssid;
                    ssid = String::from_utf8_lossy(&s_.ucSSID[..s_.uSSIDLength as usize]).into_owned();
                    WlanFreeMemory(ca);
                }
                ok = Some(ssid);
                break;
            }
            WlanFreeMemory(list as *const c_void);
        }
        WlanCloseHandle(h, None);
        ok
    }
}
const USO_REDE: i32 = 16;
const USO_ENERGIA: i32 = 32;
const AMOSTRAS_USO: usize = 24;
const INDICADORES: [(i32, &str, &str, MonitorTab); 6] = [
    (1, "barra_cpu", "CPU", MonitorTab::Cpu),
    (2, "barra_gpu", "GPU", MonitorTab::Gpu),
    (4, "barra_memoria", "RAM", MonitorTab::Memory),
    (8, "barra_disco", "Disco", MonitorTab::Disk),
    (USO_REDE, "barra_rede", "Rede", MonitorTab::Network),
    (USO_ENERGIA, "barra_energia", "Energia", MonitorTab::Energy),
];

pub(super) fn chave_indicador(tab: MonitorTab) -> &'static str {
    INDICADORES.iter().find(|i| i.3 == tab).unwrap().1
}

pub(super) fn opcoes_linha(tab: MonitorTab) -> &'static [(&'static str, &'static str)] {
    match tab {
        MonitorTab::Cpu => &[
            ("nenhum", "Nenhum"), ("nome", "Nome"),
            ("uso", "Utilização"), ("clock", "Frequência"),
        ],
        MonitorTab::Gpu => &[
            ("nenhum", "Nenhum"), ("nome", "Nome"), ("uso", "Utilização"),
            ("vram", "VRAM usada"), ("vram_total", "VRAM total"),
            ("temperatura", "Temperatura"), ("clock", "Frequência"),
        ],
        MonitorTab::Memory => &[
            ("nenhum", "Nenhum"), ("nome", "Nome"), ("uso", "Utilização"),
            ("usada", "Memória usada"), ("disponivel", "Memória disponível"),
            ("total", "Memória total"), ("cache", "Memória em cache"),
            ("comprometida", "Memória comprometida"),
        ],
        MonitorTab::Disk => &[
            ("nenhum", "Nenhum"), ("nome", "Nome"), ("uso", "Espaço ocupado"),
            ("atividade", "Atividade do disco"), ("leitura", "Leitura"), ("escrita", "Escrita"),
        ],
        MonitorTab::Network => &[
            ("nenhum", "Nenhum"), ("nome", "Nome"),
            ("download", "Download"), ("upload", "Upload"),
        ],
        MonitorTab::Energy => &[
            ("nenhum", "Nenhum"), ("nome", "Nome"), ("energia", "Impacto energético"),
        ],
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum LayoutIndicador {
    Livre,
    Rotulo,
    Icone,
}

impl LayoutIndicador {
    pub(super) const OPCOES: [(Self, &'static str, &'static str); 3] = [
        (Self::Livre, "livre", "Duas linhas livres"),
        (Self::Rotulo, "rotulo", "Nome à esquerda"),
        (Self::Icone, "icone", "Ícone à esquerda"),
    ];

    pub(super) fn ler(chave: &str) -> Self {
        let valor = shell::setting(&format!("{chave}_layout"), "livre");
        Self::OPCOES.iter().find(|(_, id, _)| *id == valor).map_or(Self::Livre, |(layout, _, _)| *layout)
    }

    pub(super) fn grade(self) -> bool {
        self != Self::Livre
    }

    fn chave_linha(self, chave: &str, superior: bool) -> String {
        let lado = if superior { "superior" } else { "inferior" };
        let layout = if self.grade() { "_grade" } else { "" };
        format!("{chave}{layout}_linha_{lado}")
    }

    fn padrao(self, tab: MonitorTab, superior: bool) -> &'static str {
        if self.grade() {
            return match (tab, superior) {
                (MonitorTab::Memory, true) => "usada",
                (MonitorTab::Memory, false) => "total",
                (MonitorTab::Disk, true) => "leitura",
                (MonitorTab::Disk, false) => "escrita",
                (MonitorTab::Network, true) => "download",
                (MonitorTab::Network, false) => "upload",
                (MonitorTab::Energy, true) => "energia",
                (MonitorTab::Energy, false) => "nenhum",
                (_, true) => "uso",
                (MonitorTab::Cpu, false) => "clock",
                (MonitorTab::Gpu, false) => "vram",
            };
        }
        match (tab, superior) {
            (MonitorTab::Network, true) => "download",
            (MonitorTab::Network, false) => "upload",
            (_, true) => "nome",
            (MonitorTab::Energy, false) => "energia",
            (_, false) => "uso",
        }
    }

    fn limita_linha(self, linha: &mut Vec<&str>) {
        if self.grade() {
            linha.retain(|id| *id != "nome");
            linha.truncate(2);
        }
    }
}

pub(super) fn set_layout_indicador(tab: MonitorTab, layout: LayoutIndicador) {
    let chave = chave_indicador(tab);
    if let Some((_, id, _)) = LayoutIndicador::OPCOES.iter().find(|(opcao, _, _)| *opcao == layout) {
        shell::set_setting(&format!("{chave}_layout"), id);
    }
    if layout.grade() && ModoIndicador::ler(chave) == ModoIndicador::Curva {
        shell::set_setting(&format!("{chave}_modo"), "ambos");
    }
    pede_status();
    render_if_changed();
}

pub(super) fn linhas_indicador(chave: &str, tab: MonitorTab, superior: bool) -> Vec<&'static str> {
    let layout = LayoutIndicador::ler(chave);
    let padrao = layout.padrao(tab, superior);
    let ids = shell::setting(&layout.chave_linha(chave, superior), padrao);
    let mut linha = resolve_linha(tab, &ids, padrao);
    layout.limita_linha(&mut linha);
    linha
}

fn metricas_validas<'a>(tab: MonitorTab, ids: impl IntoIterator<Item = &'a str>) -> Vec<&'static str> {
    let mut linha = Vec::new();
    for id in ids {
        if let Some(&(opcao, _)) = opcoes_linha(tab).iter().find(|(opcao, _)| *opcao == id && id != "nenhum") {
            if !linha.contains(&opcao) {
                linha.push(opcao);
            }
        }
    }
    linha
}

fn resolve_linha(tab: MonitorTab, ids: &str, padrao: &'static str) -> Vec<&'static str> {
    if ids.trim() == "nenhum" {
        return Vec::new();
    }
    let linha = metricas_validas(tab, ids.split('|').map(str::trim));
    if linha.is_empty() && padrao != "nenhum" { vec![padrao] } else { linha }
}

pub(super) fn set_linhas_indicador(tab: MonitorTab, linhas: &[(bool, &[&str])]) {
    let chave = chave_indicador(tab);
    let layout = LayoutIndicador::ler(chave);
    let mut tornando_visivel = false;
    for &(superior, ids) in linhas {
        let mut linha = metricas_validas(tab, ids.iter().copied());
        layout.limita_linha(&mut linha);
        let anterior = linhas_indicador(chave, tab, superior);
        tornando_visivel |= linha.iter().any(|id| !anterior.contains(id));
        if anterior != linha {
            let valor = if linha.is_empty() { "nenhum".into() } else { linha.join("|") };
            shell::set_setting(&layout.chave_linha(chave, superior), &valor);
        }
    }
    if tornando_visivel && ModoIndicador::ler(chave) == ModoIndicador::Curva {
        shell::set_setting(&format!("{chave}_modo"), "ambos");
    }
    pede_status();
    render_if_changed();
}

pub(super) fn toggle_linha_indicador(tab: MonitorTab, superior: bool, id: &str) {
    let mut linha = linhas_indicador(chave_indicador(tab), tab, superior);
    if id == "nenhum" {
        linha.clear();
    } else if let Some(index) = linha.iter().position(|opcao| *opcao == id) {
        linha.remove(index);
    } else {
        linha.push(id);
    }
    set_linhas_indicador(tab, &[(superior, &linha)]);
}

fn faixa_linhas(altura_barra: f32) -> [(f32, f32); 2] {
    let centro = altura_barra / 2.0;
    let altura = (centro - 1.0).min(12.0);
    [(centro - altura, centro), (centro, centro + altura)]
}

const FONTE_LINHA: f32 = 9.5;
const FONTE_LINHA_MENOR: f32 = 8.0;
fn usa_fonte_menor(altura_barra: f32) -> bool {
    altura_barra < 24.0
}

fn valor_linha(st: &Status, tab: MonitorTab, nome: &str, id: &str) -> (String, &'static str) {
    let d = &st.detalhes;
    let numero = |texto: String| if idioma::decimal_comma() { texto.replace('.', ",") } else { texto };
    let bytes = |valor: Option<u64>| {
        valor.map_or_else(|| "—".into(), |v| numero(format!("{:.1} {}", v as f64 / 1e9, tr("GB"))))
    };
    let taxa = |valor, seta: &str| (taxa_rede(valor, seta), if seta == "↓" { "↓ 999 MB/s" } else { "↑ 999 MB/s" });
    match id {
        "nome" => (tr(nome), ""),
        "uso" => {
            let v = match tab {
                MonitorTab::Cpu => st.cpu,
                MonitorTab::Gpu => st.gpu,
                MonitorTab::Memory => st.ram,
                MonitorTab::Disk => st.disk,
                _ => -1,
            };
            (if v < 0 { "—".into() } else { format!("{v} %") }, "100 %")
        }
        "vram" => (bytes(d.vram_usada), "999.9 GB"),
        "vram_total" => (bytes(d.vram_total), "999.9 GB"),
        "usada" => (bytes(d.memoria_usada), "999.9 GB"),
        "disponivel" => (bytes(d.memoria_disponivel), "999.9 GB"),
        "total" => (bytes(d.memoria_total), "999.9 GB"),
        "cache" => (bytes(d.memoria_cache), "999.9 GB"),
        "comprometida" => (bytes(d.memoria_comprometida), "999.9 GB"),
        "atividade" => (d.disco_atividade.map_or_else(|| "—".into(), |uso| format!("{uso:.0} %")), "100 %"),
        "temperatura" => {
            let f = comum::temperatura::fahrenheit(&shell::setting("temperatura", "auto"));
            let unidade = if f { 'F' } else { 'C' };
            let texto = d.temperatura.map_or_else(|| "—".into(), |c| format!("{:.0} °{unidade}", comum::temperatura::mostra(c as f32, f)));
            (texto, if f { "999 °F" } else { "999 °C" })
        }
        "clock" => {
            let clock = if tab == MonitorTab::Gpu { d.gpu_clock } else { d.clock };
            (clock.map_or_else(|| "—".into(), |mhz| numero(format!("{:.2} GHz", mhz / 1000.0))), "9.99 GHz")
        }
        "leitura" => taxa(d.disco_leitura, "↓"),
        "escrita" => taxa(d.disco_escrita, "↑"),
        "download" => taxa(st.rede.map(|rede| rede.download), "↓"),
        "upload" => taxa(st.rede.map(|rede| rede.upload), "↑"),
        "energia" => (st.energia.map_or_else(|| "—".into(), |v| numero(format!("≈{v:.1} pts"))), "≈999.9 pts"),
        _ => (String::new(), ""),
    }
}

fn texto_linha(st: &Status, tab: MonitorTab, nome: &str, ids: &[&str]) -> (String, String) {
    let (valores, referencias): (Vec<_>, Vec<_>) = ids.iter().map(|id| {
        let (valor, referencia) = valor_linha(st, tab, nome, id);
        let referencia = if referencia.is_empty() { valor.clone() } else { referencia.into() };
        (valor, referencia)
    }).unzip();
    (valores.join(" | "), referencias.join(" | "))
}

fn mede_linha((valor, referencia): &(String, String), medir: impl Fn(&str) -> f32) -> f32 {
    medir(valor).max(medir(referencia)).ceil()
}

const ESPACO_GRADE: f32 = 8.0;

struct GradeIndicador {
    rotulo: Option<String>,
    linhas: [Vec<String>; 2],
    largura_identidade: f32,
    larguras: [f32; 2],
}

impl GradeIndicador {
    fn medir(
        rotulo: Option<String>,
        linhas: [Vec<(String, &'static str)>; 2],
        medir_rotulo: impl Fn(&str) -> f32,
        medir_valor: impl Fn(&str) -> f32,
    ) -> Self {
        let largura_identidade = rotulo.as_deref().map_or(14.0, |texto| medir_rotulo(texto).ceil());
        let mut larguras = [0.0f32; 2];
        let linhas = linhas.map(|linha| {
            linha.into_iter().zip(&mut larguras).map(|((valor, referencia), largura)| {
                *largura = largura.max(medir_valor(&valor).max(medir_valor(referencia)).ceil());
                valor
            }).collect()
        });
        Self { rotulo, linhas, largura_identidade, larguras }
    }

    fn largura(&self) -> f32 {
        self.largura_identidade + self.larguras.iter().filter(|&&largura| largura > 0.0)
            .map(|&largura| largura + ESPACO_GRADE).sum::<f32>()
    }

    fn inicio_coluna(&self, coluna: usize) -> f32 {
        self.largura_identidade + ESPACO_GRADE +
            if coluna == 0 { 0.0 } else { self.larguras[0] + ESPACO_GRADE }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModoIndicador {
    Valor,
    Curva,
    Ambos,
}

impl ModoIndicador {
    const OPCOES: [(Self, &'static str, &'static str); 3] = [
        (Self::Valor, "valor", "Valor do indicador"),
        (Self::Curva, "curva", "Curva do indicador"),
        (Self::Ambos, "ambos", "Valor e curva do indicador"),
    ];

    fn ler(chave: &str) -> Self {
        match shell::setting(&format!("{chave}_modo"), "ambos").as_str() {
            "valor" => Self::Valor,
            "curva" => Self::Curva,
            _ => Self::Ambos,
        }
    }

    fn mostra_valor(self) -> bool {
        self != Self::Curva
    }

    fn mostra_curva(self) -> bool {
        self != Self::Valor
    }
}

static USO_QUER: AtomicI32 = AtomicI32::new(0);
static DETALHES_ABERTOS: AtomicBool = AtomicBool::new(false);
static DETALHES_BARRA: AtomicI32 = AtomicI32::new(0);
#[derive(Default)]
struct Uso {
    cpu_anterior: Option<(u64, u64)>,
    gpu: Option<ConsultaGpu>,
    gpu_tentativa: Option<u32>,
    disco_at: u32,
    amostras: MedidoresAmostras,
    detalhes: MedidoresDetalhes,
}

struct ConsultaGpu {
    consulta: isize,
    contador: isize,
}

impl Drop for ConsultaGpu {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.consulta); }
    }
}

impl ConsultaGpu {
    unsafe fn abrir() -> Option<Self> {
        let mut consulta = 0;
        if PdhOpenQueryW(PCWSTR::null(), 0, &mut consulta) != 0 {
            return None;
        }
        let mut gpu = Self { consulta, contador: 0 };
        (PdhAddEnglishCounterW(consulta, w!("\\GPU Engine(*)\\Utilization Percentage"), 0, &mut gpu.contador) == 0).then_some(gpu)
    }

    unsafe fn ler(&self) -> Option<i32> {
        if PdhCollectQueryData(self.consulta) != 0 {
            return None;
        }
        let (mut bytes, mut n) = (0, 0);
        if PdhGetFormattedCounterArrayW(self.contador, PDH_FMT_DOUBLE, &mut bytes, &mut n, None) != PDH_MORE_DATA || bytes == 0 {
            return None;
        }
        // A PDH escreve as estruturas e os nomes UTF-16 no mesmo buffer alinhado.
        let tamanho = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let mut itens = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); (bytes as usize).div_ceil(tamanho)];
        if PdhGetFormattedCounterArrayW(self.contador, PDH_FMT_DOUBLE, &mut bytes, &mut n, Some(itens.as_mut_ptr())) != 0 {
            return None;
        }
        let amostras = itens.get(..n as usize)?.iter().filter_map(|item| {
            let valor = &item.FmtValue;
            if valor.CStatus != PDH_CSTATUS_VALID_DATA && valor.CStatus != PDH_CSTATUS_NEW_DATA {
                return None;
            }
            if item.szName.is_null() {
                return None;
            }
            Some((item.szName.to_string().ok()?, valor.Anonymous.doubleValue))
        });
        gpu_motor_mais_ocupado(amostras)
    }
}

fn gpu_motor_mais_ocupado(amostras: impl IntoIterator<Item = (String, f64)>) -> Option<i32> {
    let mut motores = HashMap::<String, f64>::new();
    for (nome, uso) in amostras {
        if !uso.is_finite() {
            continue;
        }
        // Some os processos do mesmo motor físico. Entre motores e adaptadores, use o mais ocupado.
        if let Some((_, motor)) = nome.split_once("_luid_") {
            let motor = motor.split('#').next().unwrap_or(motor);
            *motores.entry(motor.to_owned()).or_default() += uso.clamp(0.0, 100.0);
        }
    }
    motores.into_values().reduce(f64::max).map(|p| p.round().clamp(0.0, 100.0) as i32)
}

#[cfg(test)]
mod tests_uso {
    use super::*;

    #[test]
    fn escolhas_do_gpu_mudam_os_valores_sem_exigir_porcentagem() {
        let mut st = Status { gpu: 62, ..Default::default() };
        st.detalhes.vram_usada = Some(2_500_000_000);
        st.detalhes.temperatura = Some(47.0);
        let aba = MonitorTab::Gpu;
        let cima = resolve_linha(aba, "vram", "nome");
        let baixo = resolve_linha(aba, "temperatura", "uso");
        assert_eq!((&cima[..], &baixo[..]), (&["vram"][..], &["temperatura"][..]));
        assert_eq!(resolve_linha(MonitorTab::Cpu, "vram", "nome"), ["nome"]);
        assert!(resolve_linha(aba, "nenhum", "uso").is_empty());
        let vram = texto_linha(&st, aba, "GPU", &cima).0;
        let temperatura = texto_linha(&st, aba, "GPU", &baixo).0;
        assert!(!vram.contains('%'));
        assert!(temperatura.contains('°'));
        st.detalhes.vram_usada = Some(3_200_000_000);
        assert_ne!(vram, texto_linha(&st, aba, "GPU", &cima).0);
        assert_eq!(st.gpu, 62);
    }

    #[test]
    fn indicadores_ram_mantem_ordem_largura_e_escolhas_do_menu() {
        let aba = MonitorTab::Memory;
        let cima = resolve_linha(aba, "nome|uso|nome", "nome");
        let baixo = resolve_linha(aba, "usada|disponivel", "uso");
        assert_eq!(cima, ["nome", "uso"]);
        assert_eq!(baixo, ["usada", "disponivel"]);
        assert_eq!(resolve_linha(aba, "usada", "uso"), ["usada"]);
        assert_eq!(resolve_linha(aba, "clock", "uso"), ["uso"]);
        let vazio = resolve_linha(aba, "nenhum", "uso");
        assert!(vazio.is_empty());

        let mut st = Status { ram: 42, ..Default::default() };
        st.detalhes.memoria_usada = Some(6_750_000_000);
        st.detalhes.memoria_disponivel = Some(9_250_000_000);
        let linha_cima = texto_linha(&st, aba, "RAM", &cima);
        let linha_baixo = texto_linha(&st, aba, "RAM", &baixo);
        assert_eq!(linha_cima.0, "RAM | 42 %");
        assert_eq!(linha_baixo.0, format!(
            "{} | {}",
            valor_linha(&st, aba, "RAM", "usada").0,
            valor_linha(&st, aba, "RAM", "disponivel").0,
        ));

        let dw = unsafe { DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) }.unwrap();
        let fonte = comum::cjk::format(&dw, "Segoe UI", DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL, FONTE_LINHA, "en-US").unwrap();
        let medir = |texto: &str| {
            let layout = unsafe { dw.CreateTextLayout(&comum::w(texto), &fonte, 1000.0, 100.0) }.unwrap();
            let mut metricas = DWRITE_TEXT_METRICS::default();
            unsafe { layout.GetMetrics(&mut metricas) }.unwrap();
            metricas.widthIncludingTrailingWhitespace
        };
        for (linha, singular) in [(linha_cima, "nome"), (linha_baixo, "usada")] {
            let largura = mede_linha(&linha, medir);
            assert!(largura >= medir(&linha.0));
            assert!(largura > mede_linha(&texto_linha(&st, aba, "RAM", &[singular]), medir));
        }

        let checked = |superior, valores: &[&str]| {
            submenu_linha_indicador(aba, LayoutIndicador::Livre, superior, valores).sub.into_iter()
                .filter(|item| item.checked).map(|item| item.id).collect::<Vec<_>>()
        };
        assert_eq!(checked(true, &cima), [11, 12]);
        assert_eq!(checked(false, &baixo), [23, 24]);
        assert_eq!(checked(false, &vazio), [20]);
    }

    #[test]
    fn grade_ram_alinha_colunas_e_preserva_chaves_do_layout_livre() {
        let aba = MonitorTab::Memory;
        let chave = chave_indicador(aba);
        let nome = LayoutIndicador::Rotulo;
        let icone = LayoutIndicador::Icone;
        let livre = LayoutIndicador::Livre;
        assert_eq!(livre.chave_linha(chave, true), "barra_memoria_linha_superior");
        assert_eq!(nome.chave_linha(chave, true), "barra_memoria_grade_linha_superior");
        assert_eq!(icone.chave_linha(chave, true), nome.chave_linha(chave, true));
        assert_eq!(nome.padrao(aba, true), "usada");
        assert_eq!(nome.padrao(aba, false), "total");

        let mut valores = vec!["nome", "uso", "cache", "total"];
        livre.limita_linha(&mut valores);
        assert_eq!(valores.len(), 4);
        nome.limita_linha(&mut valores);
        assert_eq!(valores, ["uso", "cache"]);
        let opcoes = submenu_linha_indicador(aba, nome, true, &valores).sub;
        assert!(!opcoes.iter().any(|item| item.id == 11));
        assert!(opcoes.iter().any(|item| item.id == 15 && item.disabled));
        assert!(opcoes.iter().any(|item| item.id == 12 && item.checked && !item.disabled));
        assert!(opcoes.iter().any(|item| item.id == 10 && !item.disabled));

        let medir = |texto: &str| texto.chars().count() as f32 * 5.0;
        let grade = GradeIndicador::medir(
            Some("RAM".into()),
            [vec![("42 %".into(), "100 %"), ("8 GB".into(), "999.9 GB")],
             vec![("16 GB".into(), "999.9 GB")]],
            medir,
            medir,
        );
        assert_eq!(grade.linhas[0], ["42 %", "8 GB"]);
        assert_eq!(grade.linhas[1], ["16 GB"]);
        assert_eq!(grade.larguras, [40.0, 40.0]);
        assert_eq!(grade.inicio_coluna(0), 15.0 + ESPACO_GRADE);
        assert_eq!(grade.inicio_coluna(1), grade.inicio_coluna(0) + 40.0 + ESPACO_GRADE);
        assert_eq!(grade.largura(), grade.inicio_coluna(1) + 40.0);
    }

    #[test]
    fn duas_linhas_cabem_nas_alturas_da_barra() {
        let dw = unsafe { DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) }.unwrap();
        for (altura, familia) in [
            (19.0, "Lucida Sans Unicode"), (22.0, "Lucida Sans Unicode"), (28.0, "Lucida Sans Unicode"),
            (23.0, "Segoe UI"), (26.0, "Segoe UI"), (32.0, "Segoe UI"),
            (27.0, "Segoe UI"), (30.0, "Segoe UI"), (36.0, "Segoe UI"),
            (23.0, "SF Pro Text"), (24.0, "SF Pro Text"), (26.0, "SF Pro Text"),
        ] {
            let tamanho = if usa_fonte_menor(altura) { FONTE_LINHA_MENOR } else { FONTE_LINHA };
            let fonte = comum::cjk::format(&dw, familia, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL, tamanho, "fr-FR").unwrap();
            unsafe { fonte.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER).unwrap() };
            unsafe { fonte.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER).unwrap() };
            let caixas = faixa_linhas(altura);
            assert!(caixas[0].0 >= 1.0);
            assert_eq!(caixas[0].1, caixas[1].0);
            assert!(caixas[1].1 <= altura - 1.0);
            for (valor, (top, bottom)) in ["2,5 Go", "47 °C"].into_iter().zip(caixas) {
                let texto = comum::w(valor);
                let medida = unsafe { dw.CreateTextLayout(&texto, &fonte, 500.0, 100.0) }.unwrap();
                let mut metricas = DWRITE_TEXT_METRICS::default();
                unsafe { medida.GetMetrics(&mut metricas).unwrap() };
                let largura = metricas.width.ceil() + 4.0;
                let layout = unsafe { dw.CreateTextLayout(&texto, &fonte, largura, bottom - top) }.unwrap();
                let excesso = unsafe { layout.GetOverhangMetrics() }.unwrap();
                assert!(excesso.top <= 0.1 && excesso.bottom <= 0.1, "altura {altura}, texto {valor}, excesso {excesso:?}");
                assert!(excesso.left <= 0.1 && excesso.right <= 0.1, "largura {largura}, texto {valor}, excesso {excesso:?}");
            }
        }
    }

    #[test]
    fn gpu_usa_o_motor_mais_ocupado_entre_adaptadores() {
        let amostras = [
            ("pid_10_luid_0x00000000_0x00000001_phys_0_eng_0_engtype_3D", 21.3),
            ("pid_20_luid_0x00000000_0x00000001_phys_0_eng_0_engtype_3D", 25.3),
            ("pid_10_luid_0x00000000_0x00000001_phys_0_eng_1_engtype_Copy", 30.0),
            ("pid_10_luid_0x00000000_0x00000002_phys_0_eng_0_engtype_3D", 40.0),
        ];
        assert_eq!(gpu_motor_mais_ocupado(amostras.map(|(nome, uso)| (nome.to_owned(), uso))), Some(47));
    }
}

fn ler_uso(st: &mut Status, u: &mut Uso) {
    let q = USO_QUER.load(Ordering::Relaxed);
    let amostras = u.amostras.atualizar(q & USO_REDE != 0, q & USO_ENERGIA != 0);
    st.rede = amostras.rede;
    st.energia = amostras.energia;
    let painel = DETALHES_ABERTOS.load(Ordering::Relaxed);
    unsafe {
        st.cpu = -1;
        if q & 1 != 0 {
            // CPU: tempo ocupado entre duas leituras
            let (mut fi, mut fk, mut fu) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
            if GetSystemTimes(Some(&mut fi), Some(&mut fk), Some(&mut fu)).is_ok() {
                let v = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
                let (ocioso, total) = (v(fi), v(fk) + v(fu));
                if let Some((ocioso0, total0)) = u.cpu_anterior.replace((ocioso, total)) {
                    if let (Some(delta_ocioso), Some(delta_total)) = (ocioso.checked_sub(ocioso0), total.checked_sub(total0)) {
                        if delta_total > 0 && delta_ocioso <= delta_total {
                            st.cpu = (100.0 * (delta_total - delta_ocioso) as f64 / delta_total as f64).round() as i32;
                        }
                    }
                }
            } else {
                u.cpu_anterior = None;
            }
        } else {
            u.cpu_anterior = None;
        }
        st.gpu = -1;
        if q & 2 != 0 {
            if u.gpu.is_none() {
                let agora = GetTickCount();
                if u.gpu_tentativa.is_none_or(|t| agora.wrapping_sub(t) >= 30000) {
                    u.gpu_tentativa = Some(agora);
                    u.gpu = ConsultaGpu::abrir();
                }
            }
            st.gpu = u.gpu.as_ref().and_then(|gpu| gpu.ler()).unwrap_or(-1);
        } else {
            u.gpu = None;
            u.gpu_tentativa = None;
        }
        // memória: a carga que o Windows informa
        st.ram = if q & 4 != 0 {
            let mut ms = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
            if GlobalMemoryStatusEx(&mut ms).is_ok() {
                ms.dwMemoryLoad as i32
            } else {
                -1
            }
        } else {
            -1
        };
        // disco: quanto do disco do Windows está ocupado (a cada 30 s)
        if q & 8 != 0 {
            if u.disco_at == 0 || st.disk < 0 || GetTickCount().wrapping_sub(u.disco_at) > 30000 {
                u.disco_at = GetTickCount();
                let mut win = [0u16; 260];
                let n = GetWindowsDirectoryW(Some(&mut win));
                if n >= 3 {
                    win[3] = 0;
                }
                let (mut livre, mut total) = (0u64, 0u64);
                st.disk = if GetDiskFreeSpaceExW(PCWSTR(win.as_ptr()), None, Some(&mut total), Some(&mut livre)).is_ok() && total > 0 { (100.0 * (1.0 - livre as f64 / total as f64)).round() as i32 } else { -1 };
            }
        } else {
            st.disk = -1;
            u.disco_at = 0;
        }
    }
    let detalhes_barra = DETALHES_BARRA.load(Ordering::Relaxed);
    let mut detalhes = if painel || detalhes_barra != 0 {
        u.detalhes.atualizar(painel, detalhes_barra as u32)
    } else {
        Detalhes::default()
    };
    let percentual_f64 = |v: i32| (v >= 0).then_some(f64::from(v));
    detalhes.cpu = detalhes.cpu.or_else(|| percentual_f64(st.cpu));
    detalhes.gpu = detalhes.gpu.or_else(|| percentual_f64(st.gpu));
    detalhes.memoria = detalhes.memoria.or_else(|| percentual_f64(st.ram));
    detalhes.rede = detalhes.rede.or(st.rede);
    detalhes.energia = detalhes.energia.or(st.energia);
    st.detalhes = detalhes;
    let percentual = |v| (v >= 0).then_some(v as f32);
    let amostras = [
        percentual(st.cpu),
        percentual(st.gpu),
        percentual(st.ram),
        percentual(st.disk),
        st.rede.as_ref().map(|rede| (rede.download + rede.upload) as f32),
        st.energia.map(|v| v as f32),
    ];
    for (i, (bit, _, _, _)) in INDICADORES.iter().enumerate() {
        let historico = &mut st.historico_uso[i];
        if q & bit == 0 {
            historico.fill(None);
        } else {
            historico.rotate_left(1);
            historico[AMOSTRAS_USO - 1] = amostras[i];
        }
    }
}

fn taxa_rede(valor: Option<f64>, seta: &str) -> String {
    let Some(mut taxa) = valor else { return format!("{seta} —") };
    for unidade in ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"] {
        if taxa < 999.5 || unidade == "TB/s" {
            let rotulo = tr(unidade);
            let texto = if unidade != "B/s" && taxa < 9.95 {
                format!("{seta} {taxa:.1} {rotulo}")
            } else {
                format!("{seta} {taxa:.0} {rotulo}")
            };
            return if idioma::decimal_comma() { texto.replace('.', ",") } else { texto };
        }
        taxa /= 1000.0;
    }
    unreachable!()
}

unsafe fn desenha_icone_captura(rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, cx: f32, cy: f32) {
    let Ok(moldura) = ui::d2d().CreatePathGeometry() else { return };
    let Ok(caminho) = moldura.Open() else { return };

    for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        let ponto = |x: f32, y: f32| pt(cx + dx * x, cy + dy * y);
        caminho.BeginFigure(ponto(2.9, 5.3), D2D1_FIGURE_BEGIN_HOLLOW);
        caminho.AddLine(ponto(4.6, 5.3));
        caminho.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
            point1: ponto(6.3, 5.3),
            point2: ponto(6.3, 3.6),
        });
        caminho.AddLine(ponto(6.3, 2.2));
        caminho.EndFigure(D2D1_FIGURE_END_OPEN);
    }

    if caminho.Close().is_ok() {
        rt.DrawGeometry(&moldura, br, 1.4, None);
        rt.DrawEllipse(&ell(pt(cx, cy), 2.45, 2.45), br, 1.4, None);
    }
}

unsafe fn desenha_icone_uso(
    rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, aba: MonitorTab, cx: f32, cy: f32,
) {
    let linha = |x1, y1, x2, y2| rt.DrawLine(pt(cx + x1, cy + y1), pt(cx + x2, cy + y2), br, 1.1, None);
    let caixa = |x1, y1, x2, y2, raio| {
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect: rf(cx + x1, cy + y1, cx + x2, cy + y2), radiusX: raio, radiusY: raio },
            br, 1.15, None,
        );
    };
    match aba {
        MonitorTab::Cpu => {
            caixa(-4.6, -4.6, 4.6, 4.6, 0.9);
            caixa(-2.3, -2.3, 2.3, 2.3, 0.45);
            for d in [-2.7, 0.0, 2.7] {
                linha(d, -6.4, d, -4.7);
                linha(d, 4.7, d, 6.4);
                linha(-6.4, d, -4.7, d);
                linha(4.7, d, 6.4, d);
            }
        }
        MonitorTab::Gpu => {
            caixa(-6.4, -4.2, 6.4, 3.8, 1.1);
            linha(-7.3, -5.3, -7.3, 4.8);
            linha(-3.7, 5.2, 4.1, 5.2);
            for x in [-2.9, 2.7] {
                rt.DrawEllipse(&D2D1_ELLIPSE { point: pt(cx + x, cy - 0.2), radiusX: 1.45, radiusY: 1.45 }, br, 1.1, None);
            }
        }
        MonitorTab::Memory => {
            caixa(-6.8, -3.2, 6.8, 3.1, 0.8);
            for x in [-5.0, -2.5, 0.0, 2.5, 5.0] {
                linha(x, -1.7, x, 0.0);
                linha(x, 1.6, x, 3.1);
            }
        }
        MonitorTab::Disk => {
            caixa(-6.3, -4.5, 6.3, 4.5, 1.4);
            linha(-6.0, 0.9, 6.0, 0.9);
            linha(2.5, 2.8, 4.4, 2.8);
        }
        MonitorTab::Network => {
            linha(-3.2, 4.8, -3.2, -4.8);
            linha(-6.0, -2.0, -3.2, -4.8);
            linha(-0.4, -2.0, -3.2, -4.8);
            linha(3.2, -4.8, 3.2, 4.8);
            linha(0.4, 2.0, 3.2, 4.8);
            linha(6.0, 2.0, 3.2, 4.8);
        }
        MonitorTab::Energy => {
            linha(1.0, -6.0, -3.7, 0.7);
            linha(-3.7, 0.7, -0.3, 0.7);
            linha(-0.3, 0.7, -1.0, 6.0);
            linha(-1.0, 6.0, 3.7, -0.7);
            linha(3.7, -0.7, 0.3, -0.7);
            linha(0.3, -0.7, 1.0, -6.0);
        }
    }
}

unsafe fn desenha_curva_uso(
    rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, historico: &[Option<f32>; AMOSTRAS_USO],
    aba: MonitorTab, caixa: RectF,
) {
    let teto = match aba {
        MonitorTab::Network => 1_000.0f32,
        MonitorTab::Energy => 10.0f32,
        _ => 100.0f32,
    };
    let teto = historico.iter().flatten().copied().fold(teto, f32::max);
    let passo = (caixa.right - caixa.left) / (AMOSTRAS_USO - 1) as f32;
    let mut anterior = None;
    for (i, amostra) in historico.iter().enumerate() {
        let atual = amostra.map(|valor| {
            let y = caixa.bottom - (caixa.bottom - caixa.top) * (valor / teto).clamp(0.0, 1.0);
            pt(caixa.left + passo * i as f32, y)
        });
        if let Some(b) = atual {
            if let Some(a) = anterior {
                rt.DrawLine(a, b, br, 1.1, None);
            } else if historico.get(i + 1).is_none_or(Option::is_none) {
                rt.FillEllipse(&D2D1_ELLIPSE { point: b, radiusX: 0.7, radiusY: 0.7 }, br);
            }
        }
        anterior = atual;
    }
}

static AUDIO_STALE: AtomicBool = AtomicBool::new(false);
struct Leitor {
    wifi_at: u32,
    audio_at: u32,
    bt_at: u32,
    vol: Option<IAudioEndpointVolume>,
    uso: Uso,
}
fn ler_status(st: &mut Status, l: &mut Leitor) {
    st.gravando = gravacao_ativa();
    unsafe {
        let now = GetTickCount();
        // Wi-Fi: existe placa? está conectada? (a cada 5 s)
        if l.wifi_at == 0 || now.wrapping_sub(l.wifi_at) > 5000 {
            l.wifi_at = now;
            st.wlan = false;
            let (mut ver, mut h) = (0u32, HANDLE::default());
            if WlanOpenHandle(2, None, &mut ver, &mut h) == 0 {
                let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
                if WlanEnumInterfaces(h, None, &mut list) == 0 && !list.is_null() {
                    st.wlan = (*list).dwNumberOfItems > 0;
                    WlanFreeMemory(list as *const c_void);
                }
                WlanCloseHandle(h, None);
            }
            st.ssid.clear();
            st.wifi_on = false;
            if st.wlan {
                if let Some(n) = wifi_name() {
                    st.ssid = n;
                    st.wifi_on = true;
                }
            }
            // cabo ligado (placa Ethernet com gateway)? Aí o Wi-Fi desconectado não aparece na barra
            st.wired = false;
            let mut sz = 16 * 1024u32;
            let mut buf = vec![0u8; sz as usize];
            let mut rc = GetAdaptersInfo(Some(buf.as_mut_ptr() as *mut IP_ADAPTER_INFO), &mut sz);
            if rc == ERROR_BUFFER_OVERFLOW.0 {
                buf.resize(sz as usize, 0);
                rc = GetAdaptersInfo(Some(buf.as_mut_ptr() as *mut IP_ADAPTER_INFO), &mut sz);
            }
            if rc == 0 {
                let mut a = buf.as_ptr() as *const IP_ADAPTER_INFO;
                while !a.is_null() {
                    let ad = &*a;
                    let gw = std::ffi::CStr::from_ptr(ad.GatewayList.IpAddress.String.as_ptr() as *const i8).to_string_lossy();
                    if ad.Type == MIB_IF_TYPE_ETHERNET && !gw.is_empty() && gw != "0.0.0.0" {
                        st.wired = true;
                        break;
                    }
                    a = ad.Next;
                }
            }
        }
        // bateria (só em quem tem)
        let mut ps = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut ps).is_ok() && ps.BatteryFlag & 128 == 0 && ps.BatteryFlag != 255 && ps.BatteryLifePercent <= 100 {
            st.batt = true;
            st.pct = ps.BatteryLifePercent as i32;
            st.charging = ps.ACLineStatus == 1;
        } else {
            st.batt = false;
        }
        // Bluetooth: tem rádio? (a cada 10 s)
        if l.bt_at == 0 || now.wrapping_sub(l.bt_at) > 10000 {
            l.bt_at = now;
            let fp = BLUETOOTH_FIND_RADIO_PARAMS { dwSize: std::mem::size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32 };
            let mut radio = HANDLE::default();
            match BluetoothFindFirstRadio(&fp, &mut radio) {
                Ok(f) => {
                    st.bt = true;
                    let _ = CloseHandle(radio);
                    let _ = BluetoothFindRadioClose(f);
                }
                Err(_) => st.bt = false,
            }
        }
        ler_uso(st, &mut l.uso);
        // som: volume e mudo a cada segundo (no objeto guardado); a saída padrão e se é um fone a cada 10 s
        let mut fresh = false;
        if AUDIO_STALE.swap(false, Ordering::Relaxed) {
            l.audio_at = 0;
        }
        if let Some(v) = &l.vol {
            if l.audio_at != 0 && now.wrapping_sub(l.audio_at) < 10000 {
                if let (Ok(m), Ok(vl)) = (v.GetMute(), v.GetMasterVolumeLevelScalar()) {
                    st.muted = m.as_bool();
                    st.vol = vl;
                    fresh = true;
                }
            }
        }
        if !fresh {
            l.audio_at = now;
            l.vol = None;
            st.sound = false;
            if let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) {
                if let Ok(dev) = en.GetDefaultAudioEndpoint(eRender, eConsole) {
                    if let Ok(v) = dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) {
                        st.muted = v.GetMute().map(|m| m.as_bool()).unwrap_or(false);
                        st.vol = v.GetMasterVolumeLevelScalar().unwrap_or(0.0);
                        st.sound = true;
                        l.vol = Some(v);
                    }
                    st.phones = false;
                    if let Ok(ps2) = dev.OpenPropertyStore(STGM_READ) {
                        let form_factor = PROPERTYKEY { fmtid: GUID::from_u128(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e), pid: 0 };
                        if let Ok(v) = ps2.GetValue(&form_factor) {
                            if let Ok(x) = u32::try_from(&v) {
                                st.phones = x == 3 || x == 5; // fone / headset
                            }
                        }
                    }
                }
            }
        }
    }
}
/// tudo acima pergunta a serviços do Windows e espera: uma thread só lê; a interface pega a última resposta
const WM_BARSTATUS: u32 = WM_APP + 42;
static ST_LIDO: Mutex<Option<Status>> = Mutex::new(None);
static PEDIDO: AtomicIsize = AtomicIsize::new(0);
fn pede_status() {
    // Os ajustes só são lidos na thread da interface.
    let usos = INDICADORES.iter().filter(|(_, chave, _, _)| shell::setting(chave, "0") == "1").map(|(bit, _, _, _)| bit).sum();
    USO_QUER.store(usos, Ordering::Relaxed);
    DETALHES_ABERTOS.store(medidores_painel::aberto(), Ordering::Relaxed);
    let mut detalhes = usos & 8; // conserva o histórico de E/S enquanto o indicador de disco está visível
    for &(bit, chave, _, aba) in &INDICADORES {
        if bit & usos == 0 || !ModoIndicador::ler(chave).mostra_valor() {
            continue;
        }
        let precisa = [true, false].into_iter()
            .flat_map(|superior| linhas_indicador(chave, aba, superior))
            .any(|id| matches!(id,
                "clock" | "vram" | "vram_total" | "temperatura" | "usada" | "disponivel" | "total" | "cache" | "comprometida"
            ));
        if precisa {
            detalhes |= bit;
        }
    }
    DETALHES_BARRA.store(detalhes, Ordering::Relaxed);
    if shell::foto() {
        // a foto lê na hora (sem a thread)
        let mut l = Leitor { wifi_at: 0, audio_at: 0, bt_at: 0, vol: None, uso: Uso::default() };
        let mut st = Status { cpu: -1, gpu: -1, ram: -1, disk: -1, ..Default::default() };
        ler_status(&mut st, &mut l);
        *ST_LIDO.lock().unwrap() = Some(st);
        return;
    }
    static UMA: std::sync::Once = std::sync::Once::new();
    UMA.call_once(|| unsafe {
        let ev = CreateEventW(None, false, false, PCWSTR::null()).unwrap_or_default();
        PEDIDO.store(ev.0 as isize, Ordering::Relaxed);
        let bar = s().bar.0 as isize;
        std::thread::spawn(move || {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let mut l = Leitor { wifi_at: 0, audio_at: 0, bt_at: 0, vol: None, uso: Uso::default() };
            let mut st = Status { cpu: -1, gpu: -1, ram: -1, disk: -1, ..Default::default() };
            let ev = HANDLE(PEDIDO.load(Ordering::Relaxed) as *mut c_void);
            while WaitForSingleObject(ev, INFINITE) == WAIT_OBJECT_0 {
                ler_status(&mut st, &mut l);
                let mudou = {
                    let mut g = ST_LIDO.lock().unwrap();
                    let m = g.as_ref() != Some(&st);
                    *g = Some(st.clone());
                    m
                };
                if bar != 0 && (mudou || USO_QUER.load(Ordering::Relaxed) != 0 || DETALHES_ABERTOS.load(Ordering::Relaxed)) {
                    let _ = PostMessageW(HWND(bar as *mut c_void), WM_BARSTATUS, WPARAM(0), LPARAM(0));
                }
            }
        });
    });
    unsafe {
        let _ = SetEvent(HANDLE(PEDIDO.load(Ordering::Relaxed) as *mut c_void));
    }
}
fn pega_status() {
    if let Some(st) = ST_LIDO.lock().unwrap().clone() {
        s().st = st;
    }
    // fonte de entrada (teclado) do app da frente
    unsafe {
        let fg = GetForegroundWindow();
        s().st.hkl = GetKeyboardLayout(if fg.0.is_null() { 0 } else { GetWindowThreadProcessId(fg, None) }).0 as isize;
    }
}
fn refresh_status() {
    // PR #178: a bateria dos dispositivos Bluetooth escolhidos para a barra
    if shell::setting("barra_bluetooth", "0") == "1" || !shell::setting("barra_baterias_bt", "").is_empty() {
        central::refresh_bluetooth_batteries();
    }
    pede_status();
    pega_status();
}
fn locale_name(lcid: u32) -> String {
    let mut name = [0u16; 85];
    unsafe {
        if LCIDToLocaleName(lcid, Some(&mut name), 0) > 0 {
            return from_w(&name);
        }
    }
    String::new()
}
/// "A" para o teclado americano (o "ABC" do Mac), senão a sigla do país do layout (BR, PT, ES…)
fn input_badge(hkl: isize) -> String {
    let mut layout = ((hkl as usize >> 16) & 0xFFFF) as u32;
    let lang = (hkl as usize & 0xFFFF) as u32;
    if layout & 0xF000 == 0xF000 {
        layout = lang; // layout alternativo: usa o idioma
    }
    if layout == 0x0409 {
        return "A".into();
    }
    let mut n = locale_name(layout);
    if n.is_empty() {
        n = locale_name(lang);
    }
    if n.is_empty() {
        return "?".into();
    }
    match n.find('-') {
        Some(d) => n[d + 1..].chars().take(2).collect::<String>().to_uppercase(),
        None => n.chars().take(2).collect::<String>().to_uppercase(),
    }
}
fn layout_name(hkl: isize) -> String {
    let name = locale_name((hkl as usize & 0xFFFF) as u32);
    let nw = wz(&name);
    let mut disp = [0u16; 128];
    unsafe { GetLocaleInfoEx(pc(&nw), LOCALE_SLOCALIZEDDISPLAYNAME, Some(&mut disp)) };
    let mut r = if disp[0] != 0 { from_w(&disp) } else { name };
    if (hkl as usize >> 16) & 0xFFFF == 0x0416 {
        r += " (ABNT2)";
    }
    r
}
fn clock_text() -> String {
    unsafe {
        let st = GetLocalTime();
        let loc = wz(idioma::locale());
        let fmt = |p: &str| {
            let pw = wz(p);
            let mut b = [0u16; 16];
            GetDateFormatEx(pc(&loc), ENUM_DATE_FORMATS_FLAGS(0), Some(&st), pc(&pw), Some(&mut b), None);
            from_w(&b)
        };
        let (mut d, mut m) = (fmt("ddd"), fmt("MMM"));
        if idioma::pt() && !d.is_empty() && !d.ends_with('.') {
            d.push('.');
        }
        if idioma::pt() && !m.is_empty() && !m.ends_with('.') {
            m.push('.');
        }
        if liquid::leopard() {
            // Leopard: só o dia da semana e a hora ("Mon 6:45 PM" na captura do 10.5)
            let mut tm = [0u16; 32];
            GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(&st), PCWSTR::null(), Some(&mut tm));
            let mut dd = d.trim_end_matches('.').to_string();
            let mut c = dd.chars();
            if let Some(f) = c.next() {
                dd = f.to_uppercase().collect::<String>() + c.as_str();
            }
            return format!("{dd} {}", from_w(&tm));
        }
        // relogio_segundos (issue #38), relogio_formato (issue #43)
        let hm = shell::hora(&st, shell::setting("relogio_segundos", "0") == "1", true);
        if shell::setting("relogio_curto", "0") == "1" {
            hm
        } else if idioma::en() {
            format!("{d} {m} {}  {hm}", st.wDay) // Tue Nov 10
        } else if idioma::pt() {
            format!("{d} {} de {m}  {hm}", st.wDay)
        } else {
            format!("{}  {hm}", idioma::date(&st, 1)) // ven. 20 nov., 11月20日(金)
        }
    }
}
/// o tamanho de verdade do HICON (16, 20, 24, 32...): a largura do bitmap colorido ou, nos monocromáticos, da máscara
fn icone_tamanho(ic: HICON) -> u32 {
    unsafe {
        let mut ii = ICONINFO::default();
        if GetIconInfo(ic, &mut ii).is_err() {
            return 0;
        }
        let mut bm = BITMAP::default();
        let alvo = if !ii.hbmColor.is_invalid() { ii.hbmColor } else { ii.hbmMask };
        let n = if !alvo.is_invalid() && GetObjectW(alvo, std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void)) != 0 { bm.bmWidth.max(0) as u32 } else { 0 };
        if !ii.hbmColor.is_invalid() {
            let _ = DeleteObject(ii.hbmColor);
        }
        if !ii.hbmMask.is_invalid() {
            let _ = DeleteObject(ii.hbmMask);
        }
        n
    }
}
/// ícones de status: HICON → BGRA pré-multiplicado (desenhado sobre preto e sobre branco, 4× maior e reduzido)
pub fn icon_pixels(ic: HICON, px: u32) -> Vec<u8> {
    if let Some(c) = s().icon_cache.iter().find(|c| c.0 == ic.0 as isize && c.1 == px) {
        return c.2.clone();
    }
    if s().icon_cache.len() > 64 {
        s().icon_cache.clear();
    }
    // PR #459 (Enesuygurs): o ícone pequeno da bandeja (16 px a 100%, 20/24/32 nas outras escalas) só um pouco menor
    // que px era esticado 16→17 e cada pixel virava a mistura de dois (borrado). Esse vai 1:1, centrado, sem esticar
    let nat = icone_tamanho(ic);
    let exato = nat != 0 && nat <= px && nat + 4 >= px;
    let ss: u32 = if exato { 1 } else { 4 };
    let r = px * ss;
    let off = if exato { ((px - nat) / 2) as i32 } else { 0 };
    let dsz = if exato { nat as i32 } else { r as i32 };
    let mut out = vec![0u8; (px * px * 4) as usize];
    unsafe {
        let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: r as i32, biHeight: -(r as i32), biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
        let dc = CreateCompatibleDC(None);
        let (mut pb, mut pw) = (std::ptr::null_mut(), std::ptr::null_mut());
        let b = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut pb, None, 0);
        let w = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut pw, None, 0);
        if let (Ok(b), Ok(w)) = (b, w) {
            if !pb.is_null() && !pw.is_null() {
                std::ptr::write_bytes(pw as *mut u8, 0xFF, (r * r * 4) as usize);
                let old = SelectObject(dc, b);
                let _ = DrawIconEx(dc, off, off, ic, dsz, dsz, 0, None, DI_NORMAL);
                SelectObject(dc, w);
                let _ = DrawIconEx(dc, off, off, ic, dsz, dsz, 0, None, DI_NORMAL);
                SelectObject(dc, old);
                let bb = std::slice::from_raw_parts(pb as *const u8, (r * r * 4) as usize);
                let ww = std::slice::from_raw_parts(pw as *const u8, (r * r * 4) as usize);
                for y in 0..px {
                    for x in 0..px {
                        let (mut sb, mut sg, mut sr, mut sa) = (0u32, 0u32, 0u32, 0u32);
                        for dy in 0..ss {
                            for dx in 0..ss {
                                let i = (((y * ss + dy) * r + (x * ss + dx)) * 4) as usize;
                                let a = 255 - (ww[i + 1] as i32 - bb[i + 1] as i32).clamp(0, 255); // alfa = 1 - (branco - preto)
                                sb += bb[i] as u32;
                                sg += bb[i + 1] as u32;
                                sr += bb[i + 2] as u32;
                                sa += a as u32;
                            }
                        }
                        let n = ss * ss;
                        let o = ((y * px + x) * 4) as usize;
                        out[o + 3] = ((sa + n / 2) / n) as u8;
                        out[o] = ((sb + n / 2) / n).min(out[o + 3] as u32) as u8;
                        out[o + 1] = ((sg + n / 2) / n).min(out[o + 3] as u32) as u8;
                        out[o + 2] = ((sr + n / 2) / n).min(out[o + 3] as u32) as u8;
                    }
                }
            }
            let _ = DeleteObject(b);
            let _ = DeleteObject(w);
        }
        let _ = DeleteDC(dc);
    }
    s().icon_cache.push((ic.0 as isize, px, out.clone()));
    out
}
// ---- desenho
/// logo próprio (não usamos a marca da Apple): quatro quadradinhos arredondados
unsafe fn draw_logo(rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, cx: f32, cy: f32) {
    let (sz, g) = (5.4f32, 1.6f32);
    for i in 0..4 {
        let x = cx - sz - g / 2.0 + (i % 2) as f32 * (sz + g);
        let y = cy - sz - g / 2.0 + (i / 2) as f32 * (sz + g);
        rt.FillRoundedRectangle(&comum::rr(rf(x, y, x + sz, y + sz), 1.5, 1.5), br);
    }
}
/// Central de Controle: duas chavinhas
unsafe fn draw_cc(rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, cx: f32, cy: f32) {
    for k in 0..2 {
        let y = cy - 3.6 + k as f32 * 7.2;
        rt.DrawRoundedRectangle(&comum::rr(rf(cx - 7.5, y - 2.8, cx + 7.5, y + 2.8), 2.8, 2.8), br, 1.2, None);
        let kx = if k == 0 { cx - 4.7 } else { cx + 4.7 };
        rt.FillEllipse(&ell(pt(kx, y), 2.0, 2.0), br);
    }
}
/// Ajustes > Transparência > "Mostrar fundo da barra de menus" (no Tahoe não tem fundo)
fn bar_background() -> bool {
    if backdrop::current().reduce || liquid::leopard() {
        return true; // Leopard: a barra translúcida clara sempre tem fundo
    }
    if embaixo() || backdrop::liquid() {
        return false;
    }
    shell::setting("barra_fundo", "1") != "0"
}
fn bar_glass(bar: HWND) {
    if bar.0.is_null() {
        return;
    }
    let leo_clear = liquid::leopard() && shell::setting("barra_translucida", "1") == "1";
    if liquid::leopard() && !leo_clear {
        ui::acrylic(bar, 0xFFE6_E6E6);
        return;
    }
    if !leo_clear && bar_background() {
        ui::acrylic(bar, if ui::dark() { 0x4014_1414 } else { 0x55F4_F4F4 }); // vidro bem claro, como no Mac
        return;
    }
    // sem fundo: o DWM só respeita o alfa do que a barra desenha (nada de desfoque)
    #[repr(C)]
    struct AccentPolicy {
        state: i32,
        flags: i32,
        gradient: u32,
        anim: i32,
    }
    #[repr(C)]
    struct WcaData {
        attr: i32,
        data: *mut c_void,
        size: usize,
    }
    unsafe {
        let Ok(u) = comum::windows::Win32::System::LibraryLoader::GetModuleHandleW(w!("user32.dll")) else { return };
        let Some(f) = comum::windows::Win32::System::LibraryLoader::GetProcAddress(u, s!("SetWindowCompositionAttribute")) else { return };
        let f: unsafe extern "system" fn(HWND, *mut WcaData) -> BOOL = std::mem::transmute(f);
        let mut ap = AccentPolicy { state: 2, flags: 2, gradient: 0, anim: 0 }; // ACCENT_ENABLE_TRANSPARENTGRADIENT
        let mut d = WcaData { attr: 19, data: &mut ap as *mut _ as *mut c_void, size: std::mem::size_of::<AccentPolicy>() };
        let _ = f(bar, &mut d);
    }
}
/// a claridade do que está atrás da barra: a faixa que a mesa desenhou; sem ela, o arquivo do papel de parede
fn wallpaper_top_dark(fallback: bool) -> bool {
    let baixo = embaixo();
    let prim = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
    let faixa = if baixo { reserved_bottom(prim) } else { height() };
    let Some((r, g, b)) = crate::mesa::top_color(faixa, baixo) else { return wallpaper_top_dark_file(fallback) };
    s().top = (r, g, b);
    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    static ADAPT: AtomicI32 = AtomicI32::new(-1);
    if liquid::on() {
        // histerese 0,40/0,60 (guia, seção 2.1)
        if luma > 0.60 {
            ADAPT.store(1, Ordering::Relaxed);
        } else if luma < 0.40 {
            ADAPT.store(0, Ordering::Relaxed);
        } else if ADAPT.load(Ordering::Relaxed) < 0 {
            ADAPT.store((luma >= 0.5) as i32, Ordering::Relaxed);
        }
        ADAPT.load(Ordering::Relaxed) == 0
    } else {
        luma < 0.72
    }
}
static ARQ_ESCURO: AtomicI32 = AtomicI32::new(-1);
static ARQ_RODANDO: AtomicBool = AtomicBool::new(false);
static ARQ_QUANDO: AtomicI32 = AtomicI32::new(0);
/// o arquivo do papel de parede numa thread (issue #32: o GetFileAttributes chegou a segurar a interface 11 s)
fn wallpaper_top_dark_file(fallback: bool) -> bool {
    let agora = unsafe { GetTickCount() } as i32;
    if shell::foto() {
        // a foto lê na hora
        let (d, rgb) = le_topo_do_arquivo(fallback);
        if let Some(c) = rgb {
            s().top = c;
        }
        return d;
    }
    let q = ARQ_QUANDO.load(Ordering::Relaxed);
    if !ARQ_RODANDO.load(Ordering::Relaxed) && (q == 0 || agora.wrapping_sub(q) > 4000) {
        ARQ_QUANDO.store(agora, Ordering::Relaxed);
        ARQ_RODANDO.store(true, Ordering::Relaxed);
        std::thread::spawn(move || {
            let ci = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let (d, rgb) = le_topo_do_arquivo(fallback);
            if ci.is_ok() {
                unsafe { CoUninitialize() };
            }
            shell::na_interface(Box::new(move || {
                ARQ_RODANDO.store(false, Ordering::Relaxed);
                let mut mudou = ARQ_ESCURO.swap(d as i32, Ordering::Relaxed) != d as i32;
                if let Some(c) = rgb {
                    if c != s().top {
                        s().top = c;
                        mudou = true;
                    }
                }
                if mudou {
                    render();
                }
            }));
        });
    }
    match ARQ_ESCURO.load(Ordering::Relaxed) {
        -1 => fallback,
        x => x == 1,
    }
}
/// o caminho do papel de parede do Windows (o que a mesa desenha)
pub fn papel_de_parede() -> String {
    unsafe {
        let mut path = [0u16; 260];
        let mut cb = (path.len() * 2) as u32;
        let ok = RegGetValueW(HKEY_CURRENT_USER, w!("Control Panel\\Desktop"), w!("WallPaper"), RRF_RT_REG_SZ, None, Some(path.as_mut_ptr() as *mut c_void), Some(&mut cb)).is_ok();
        let mut p = from_w(&path);
        if !ok || p.is_empty() || !std::path::Path::new(&p).exists() {
            let _ = SystemParametersInfoW(SPI_GETDESKWALLPAPER, 260, Some(path.as_mut_ptr() as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
            p = from_w(&path);
        }
        p
    }
}
/// roda numa thread (uma por vez): a claridade das 3 linhas de cima do papel de parede e a cor média
fn le_topo_do_arquivo(fallback: bool) -> (bool, Option<(f32, f32, f32)>) {
    static ULT: Mutex<(String, bool, Option<(f32, f32, f32)>)> = Mutex::new((String::new(), true, None));
    static ADAPT: AtomicI32 = AtomicI32::new(-1);
    let path = papel_de_parede();
    let Ok(md) = std::fs::metadata(&path) else {
        return (fallback, None);
    };
    let key = format!("{path}|{:?}", md.modified().ok());
    {
        let u = ULT.lock().unwrap();
        if u.0 == key {
            return (u.1, u.2);
        }
    }
    let mut dark = fallback;
    let mut rgb = None;
    unsafe {
        let r = (|| -> Result<()> {
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let pw = wz(&path);
            let dec = wic.CreateDecoderFromFilename(pc(&pw), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
            let fr = dec.GetFrame(0)?;
            let sc = wic.CreateBitmapScaler()?;
            const W: u32 = 96;
            const H: u32 = 54;
            sc.Initialize(&fr, W, H, WICBitmapInterpolationModeFant)?;
            let cv = wic.CreateFormatConverter()?;
            cv.Initialize(&sc, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            let mut px = vec![0u8; (W * 3 * 4) as usize]; // as 3 primeiras linhas (~5% de cima, onde fica a barra)
            let top = WICRect { X: 0, Y: 0, Width: W as i32, Height: 3 };
            cv.CopyPixels(&top, W * 4, &mut px)?;
            let (mut sum, mut sr, mut sg, mut sb) = (0f64, 0f64, 0f64, 0f64);
            for i in 0..(W * 3) as usize {
                sum += (0.0722 * px[i * 4] as f64 + 0.7152 * px[i * 4 + 1] as f64 + 0.2126 * px[i * 4 + 2] as f64) / 255.0;
                sb += px[i * 4] as f64 / 255.0;
                sg += px[i * 4 + 1] as f64 / 255.0;
                sr += px[i * 4 + 2] as f64 / 255.0;
            }
            let n = (W * 3) as f64;
            let luma = sum / n;
            rgb = Some(((sr / n) as f32, (sg / n) as f32, (sb / n) as f32));
            // Tahoe: histerese 0,40/0,60; Sequoia: limiar 0,72
            if liquid::on() {
                if luma > 0.60 {
                    ADAPT.store(1, Ordering::Relaxed);
                } else if luma < 0.40 {
                    ADAPT.store(0, Ordering::Relaxed);
                } else if ADAPT.load(Ordering::Relaxed) < 0 {
                    ADAPT.store((luma >= 0.5) as i32, Ordering::Relaxed);
                }
                dark = ADAPT.load(Ordering::Relaxed) == 0;
            } else {
                dark = luma < 0.72;
            }
            log!("barra de menus: topo do papel de parede com claridade {luma:.2} -> texto {}", if dark { "branco" } else { "preto" });
            Ok(())
        })();
        if let Err(e) = r {
            log!("barra de menus: não deu para ler o papel de parede ({:08X})", e.code().0 as u32);
        }
    }
    *ULT.lock().unwrap() = (key, dark, rgb);
    (dark, rgb)
}
unsafe fn gradient(rt: &ID2D1RenderTarget, stops: &[(f32, Cor)], a: Ponto, b: Ponto) -> Option<ID2D1LinearGradientBrush> {
    let st: Vec<D2D1_GRADIENT_STOP> = stops.iter().map(|(p, c)| D2D1_GRADIENT_STOP { position: *p, color: *c }).collect();
    let sc = rt.CreateGradientStopCollection(&st, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).ok()?;
    rt.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: a, endPoint: b }, None, &sc).ok()
}
unsafe fn txt(rt: &ID2D1RenderTarget, t: &str, tf: &IDWriteTextFormat, r: RectF, b: &ID2D1SolidColorBrush) {
    let w_ = w(t);
    rt.DrawText(&w_, tf, &r, b, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
}
fn bar_size(bar: HWND) -> (f32, f32, f32) {
    if let Some((w_, h)) = s().foto {
        let sc = ui::foto_scale();
        return (w_ * sc, h * sc, sc);
    }
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(bar, &mut rc);
    }
    (rc.right as f32, rc.bottom as f32, ui::scale(bar))
}
pub fn render() {
    if s().bar.0.is_null() && s().foto.is_none() {
        return;
    }
    let bar = cur();
    bs().s.hwnd = bar;
    let (rw, rh, sc) = bar_size(bar);
    let Some(rt) = ui::begin(&mut bs().s, rw as i32, rh as i32, sc) else { return };
    unsafe {
        render_on(&rt, bar, rw / sc, rh / sc, sc);
    }
    ui::end(&mut bs().s, false, POINT::default());
}

fn island_gap(bar: HWND, scale: f32) -> Option<(f32, f32)> {
    if bar.0.is_null() || bar != s().bar {
        return None;
    }
    let island = ilha::menu_bar_bounds()?;
    let mut window = RECT::default();
    unsafe { GetWindowRect(bar, &mut window).ok()?; }
    island_gap_on(window, island, scale)
}

fn island_gap_on(bar: RECT, island: RECT, scale: f32) -> Option<(f32, f32)> {
    let left = bar.left.max(island.left);
    let right = bar.right.min(island.right);
    if left >= right || bar.top.max(island.top) >= bar.bottom.min(island.bottom) {
        return None;
    }
    Some(((left - bar.left) as f32 / scale - 6.0, (right - bar.left) as f32 / scale + 6.0))
}

unsafe fn render_on(rt: &ID2D1RenderTarget, bar: HWND, wd: f32, hd: f32, sc: f32) {
    let (ww, hh) = (wd, hd);
    let mut dark = ui::dark();
    // sem fundo, ou no Tahoe: a cor do texto e dos ícones segue o papel de parede atrás
    let bg_on0 = bar_background();
    if !bg_on0 || liquid::on() {
        dark = wallpaper_top_dark(dark);
    }
    let leo = liquid::leopard();
    // Leopard: Lucida Grande 14 px no Mac; no Windows, a Lucida Sans Unicode
    thread_local! {
        static TF_LEO: (IDWriteTextFormat, IDWriteTextFormat) = (ui::format_face("Lucida Sans Unicode", 14.0, DWRITE_FONT_WEIGHT_NORMAL), ui::format_face("Lucida Sans Unicode", 14.0, DWRITE_FONT_WEIGHT_BOLD));
    }
    let (tf_n, tf_b) = if leo { TF_LEO.with(|t| (t.0.clone(), t.1.clone())) } else { (s().tf.clone().unwrap(), s().tf_bold.clone().unwrap()) };
    if leo {
        dark = false; // Leopard: a barra é sempre clara, com texto preto
    }
    // Menubar Image do macOS 26: branco 90 % no escuro, preto 85 % no claro
    let mut fgc = if dark { col(1.0, 1.0, 1.0, if liquid::on() { 0.90 } else { 0.92 }) } else { col(0.0, 0.0, 0.0, 0.85) };
    if liquid::on() && !bg_on0 {
        fgc = if dark { col(1.0, 1.0, 1.0, 0.96) } else { col(0.0, 0.0, 0.0, 0.90) };
    }
    let liq = backdrop::liquid();
    let bg_on = bar_background();
    let mut veil = if dark { col(0.06, 0.06, 0.07, 0.18) } else { col(1.0, 1.0, 1.0, 0.26) };
    if liq && !backdrop::current().tinted {
        veil.a *= 0.35;
    }
    if !bg_on || leo {
        veil.a = 0.0;
    }
    let Ok(br) = rt.CreateSolidColorBrush(&veil, None) else { return };
    // na foto, o fundo da barra é o acrílico do DWM: uma faixa do papel de parede desfocado com a tinta
    if ui::em_foto() && bg_on && !leo {
        if let Ok(dc) = rt.cast::<ID2D1DeviceContext>() {
            crate::backdrop::foto_vidro(&dc, rf(0.0, 0.0, ww, hh), 0.0, if ui::dark() { col(0.08, 0.08, 0.08, 0.25) } else { col(0.96, 0.96, 0.96, 0.33) });
        }
    }
    rt.FillRectangle(&rf(0.0, 0.0, ww, hh), &br); // tinta leve por cima do acrílico
    if leo {
        // Leopard: a barra translúcida do 10.5 — 248 no alto -> 214 embaixo, o fio de luz e a linha escura embaixo
        let px = 1.0 / sc;
        let op = if shell::setting("barra_translucida", "1") == "1" { 1.0 } else { 1.12 };
        let (a0, a1) = if op > 1.0 { (1.0, 1.0) } else { (0.74, 0.70) };
        if let Some(lb) = gradient(rt, &[(0.0, col(248.0 / 255.0, 248.0 / 255.0, 248.0 / 255.0, a0)), (1.0, col(214.0 / 255.0, 214.0 / 255.0, 214.0 / 255.0, a1))], pt(0.0, 0.0), pt(0.0, hh)) {
            rt.FillRectangle(&rf(0.0, 0.0, ww, hh), &lb);
        }
        br.SetColor(&col(1.0, 1.0, 1.0, 0.75));
        rt.FillRectangle(&rf(0.0, 0.0, ww, px), &br);
        br.SetColor(&col(0.0, 0.0, 0.0, 0.62));
        rt.FillRectangle(&rf(0.0, hh - px, ww, hh), &br);
    }
    if liq && bg_on {
        // Liquid Glass: só um fio fraco embaixo, como no Tahoe
        br.SetColor(&col(1.0, 1.0, 1.0, if dark { 0.08 } else { 0.18 }));
        rt.FillRectangle(&rf(0.0, hh - 1.0 / sc, ww, hh), &br);
    }
    bs().hits.clear();
    bs().tray_ids.clear();
    // embaixo, o meio da linha é do Dock: a esquerda acaba em lim_e e a direita começa em lim_d
    let (mut lim_e, mut lim_d) = (ww, 0.0f32);
    if s().vao_d > s().vao_e && bar == s().bar {
        lim_e = s().vao_e as f32 / sc - 6.0;
        lim_d = s().vao_d as f32 / sc + 6.0;
    }
    let gap = island_gap(bar, sc);
    if let Some((left, _)) = gap {
        lim_e = lim_e.min(left);
    }
    let lit_now = &std::cell::Cell::new(false);
    let highlight = |r: RectF| {
        if leo {
            // Leopard: o destaque azul do Aqua de ponta a ponta na altura da barra
            lit_now.set(true);
            if let Some(lb) = gradient(rt, &[(0.0, col(0.39, 0.56, 0.95, 1.0)), (1.0, col(0.13, 0.35, 0.86, 1.0))], pt(0.0, 0.0), pt(0.0, hh)) {
                rt.FillRectangle(&rf(r.left, 0.0, r.right, hh - 1.0 / sc), &lb);
            }
            return;
        }
        if liquid::on() {
            // Tahoe: o item aberto ganha uma cápsula de vidro clara
            br.SetColor(&if dark { col(1.0, 1.0, 1.0, 0.24) } else { col(1.0, 1.0, 1.0, 0.55) });
            let rad = (hh - 4.0) / 2.0;
            rt.FillRoundedRectangle(&comum::rr(rf(r.left + 1.0, 2.0, r.right - 1.0, hh - 2.0), rad, rad), &br);
            br.SetColor(&col(1.0, 1.0, 1.0, if dark { 0.18 } else { 0.45 }));
            rt.DrawRoundedRectangle(&comum::rr(rf(r.left + 1.5, 2.5, r.right - 1.5, hh - 2.5), rad - 0.5, rad - 0.5), &br, 0.8, None);
            return;
        }
        br.SetColor(&if dark { col(1.0, 1.0, 1.0, 0.20) } else { col(0.0, 0.0, 0.0, 0.10) });
        rt.FillRoundedRectangle(&comum::rr(rf(r.left, 2.0, r.right, hh - 2.0), 4.0, 4.0), &br);
    };
    let highlight_hit = |r: RectF, k: Kind, index: usize| {
        lit_now.set(false);
        let lit = (k == Kind::Sound && (som::is_open() || som::hud_lit()))
            || (k == Kind::Cc && central::is_open())
            || (k == Kind::Clock && (notificacoes::is_open() || (liquid::on() && notificacoes::banner_visible())))
            || (k == Kind::Spot && spotlight::is_open())
            || (k == Kind::Siri && siri::aberta())
            || matches!(k, Kind::Stats(aba) if medidores_painel::aberto_em(bar, aba));
        if lit || (bar == s().open_bar && s().open == Some((k, bs().hits[index].index))) {
            highlight(r);
        }
    };
    let add = |r: RectF, k: Kind, i: i32| {
        let index = bs().hits.len();
        bs().hits.push(Hit { r, kind: k, index: i });
        highlight_hit(r, k, index);
    };
    let white = col(1.0, 1.0, 1.0, 1.0);
    let fg_or_lit = || if lit_now.get() { white } else { fgc };
    // esquerda (Tahoe: o menu Apple em x 10, com 34 de largura)
    let mut x = if liquid::on() { 10.0 } else { 8.0 };
    add(rf(x, 0.0, x + 34.0, hh), Kind::Logo, 0);
    br.SetColor(&fg_or_lit());
    let maca = rf(x + 10.0, hh / 2.0 - 7.5, x + 24.0, hh / 2.0 + 6.5);
    if shell::setting("logo_barra", "apple") == "windows" {
        // issue #150: logo do Windows no lugar da maçã: quatro quadrados retos
        let (cx, cy, sq, gp) = (x + 17.0, hh / 2.0, 6.2f32, 1.2f32);
        for i in 0..4 {
            let qx = cx - sq - gp / 2.0 + (i % 2) as f32 * (sq + gp);
            let qy = cy - sq - gp / 2.0 + (i / 2) as f32 * (sq + gp);
            rt.FillRectangle(&rf(qx, qy, qx + sq, qy + sq), &br);
        }
    } else if leo && !lit_now.get() {
        // Leopard: a maçã grafite brilhante do 10.5
        let ok = gradient(rt, &[(0.0, col(0.62, 0.62, 0.63, 1.0)), (0.45, col(0.36, 0.36, 0.37, 1.0)), (1.0, col(0.16, 0.16, 0.17, 1.0))], pt(0.0, hh / 2.0 - 7.5), pt(0.0, hh / 2.0 + 6.5)).map(|lb| simbolo::draw(rt, "apple.logo", maca, &lb.cast().unwrap())).unwrap_or(false);
        if !ok {
            br.SetColor(&col(0.30, 0.30, 0.31, 1.0));
            draw_logo(rt, &br, x + 17.0, hh / 2.0);
        }
    } else if !simbolo::draw(rt, "apple.logo", maca, &br.cast().unwrap()) {
        draw_logo(rt, &br, x + 17.0, hh / 2.0);
    }
    x += 34.0;
    let app_name = s().app_name.clone();
    let aw = ui::text_width(&tf_b, &app_name) + 20.0;
    if x + aw <= lim_e {
        add(rf(x, 0.0, x + aw, hh), Kind::App, 0);
        br.SetColor(&fg_or_lit());
        txt(rt, &app_name, &tf_b, rf(x + 10.0, 0.0, x + aw, hh), &br);
        x += aw;
    }
    let left_end = x;
    // direita (da borda para dentro), na ordem do Mac
    let mut r = ww - 10.0;
    let padd = pad();
    let br = &br;
    let bb: ID2D1Brush = br.cast().unwrap();
    let bb = &bb;
    let tf_icon = s().tf_icon.clone().unwrap();
    let tf_icon = &tf_icon;
    let st = s().st.clone();
    let mut baterias: Vec<Bateria> = Vec::new();
    thread_local! {
        static TF_LINHA: IDWriteTextFormat = ui::format(FONTE_LINHA, DWRITE_FONT_WEIGHT_SEMI_BOLD, false, DWRITE_TEXT_ALIGNMENT_CENTER);
        static TF_LINHA_MENOR: IDWriteTextFormat = ui::format(FONTE_LINHA_MENOR, DWRITE_FONT_WEIGHT_SEMI_BOLD, false, DWRITE_TEXT_ALIGNMENT_CENTER);
        static TF_LINHA_UNICA: IDWriteTextFormat = ui::format(11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false, DWRITE_TEXT_ALIGNMENT_CENTER);
    }
    let tf_dupla = if usa_fonte_menor(hh) { TF_LINHA_MENOR.with(Clone::clone) } else { TF_LINHA.with(Clone::clone) };
    let tf_unica = TF_LINHA_UNICA.with(Clone::clone);
    let (tf_dupla, tf_unica) = (&tf_dupla, &tf_unica);
    // Mede na ordem padrão (inclusive quando falta espaço), pinta nas posições escolhidas.
    let desenhos = std::cell::RefCell::new(Vec::<(usize, Box<dyn FnOnce(f32)>)>::new());
    let add_status = |r: RectF, kind: Kind, index: i32| {
        bs().hits.push(Hit { r, kind, index });
    };
    macro_rules! status_draw {
        ($left:expr, |$offset:ident| $body:block) => {
            if $left >= 0.0 {
                desenhos.borrow_mut().push((bs().hits.len() - 1, Box::new(move |$offset| $body)));
            }
        };
        ($left:expr, $body:block) => {
            status_draw!($left, |_offset| $body);
        };
    }
    // inset: a folga à direita do símbolo (padrão: padd); o grupo do Bluetooth com baterias encosta na fonte de entrada
    let slot_in = |icon_w: f32, k: Kind, i: i32, r: &mut f32, inset: f32| -> RectF {
        let w_ = icon_w + padd + inset;
        if *r - w_ < lim_d {
            return rf(-1000.0, 0.0, -1000.0 + icon_w, hh); // o Dock ocupa o lugar: fica de fora
        }
        add_status(rf(*r - w_, 0.0, *r, hh), k, i);
        let bx = rf(*r - w_ + padd, 0.0, *r - inset, hh);
        *r -= w_;
        bx
    };
    let slot = |icon_w: f32, k: Kind, i: i32, r: &mut f32| -> RectF { slot_in(icon_w, k, i, r, padd) };
    let tf_n = &tf_n;
    let sym = |name: &str, bx: RectF, h: f32| simbolo::draw(rt, name, rf(bx.left, hh / 2.0 - h / 2.0, bx.right, hh / 2.0 + h / 2.0), bb);
    let glyph = |g: u16, bx: RectF| {
        let gg = [g];
        rt.DrawText(&gg, tf_icon, &bx, br, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
    };
    // Leopard (captura do 10.5): a lupa do Spotlight é o último item, na ponta direita
    if leo && shell::setting("barra_spotlight", "1") == "1" {
        let bx = slot(15.0, Kind::Spot, 0, &mut r);
        status_draw!(bx.left, {
            if !sym("magnifyingglass", bx, 15.0) {
                glyph(0xE721, bx);
            }
        });
    }
    {
        let mut t = clock_text();
        let mut w_ = ui::text_width(&tf_n, &t) + 2.0 * padd;
        if r - w_ - (18.0 + 2.0 * padd) < lim_d {
            // embaixo com pouco espaço: só a hora, para a Central de Controle caber
            t = shell::hora(&GetLocalTime(), false, true);
            w_ = ui::text_width(&tf_n, &t) + 2.0 * padd;
        }
        add_status(rf(r - w_, 0.0, r, hh), Kind::Clock, 0);
        let clock_rect = rf(r - w_ + padd, 0.0, r, hh);
        status_draw!(r - w_, {
            txt(rt, &t, tf_n, clock_rect, br);
        });
        r -= w_;
    }
    let (capture_flags, seconds) = recording_status();
    let gravando = capture_flags & 1 != 0 || s().st.gravando;
    if gravando || shell::setting("barra_captura", "0") == "1" {
        let time = (capture_flags & 1 != 0).then(|| {
            if seconds >= 3600 { format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60) }
            else { format!("{}:{:02}", seconds / 60, seconds % 60) }
        });
        let time_width = time.as_ref().map_or(0.0, |time| ui::text_width(&tf_n, time) + 7.0);
        let bx = slot(16.0 + time_width, Kind::Capture, 0, &mut r);
        status_draw!(bx.left, {
            if gravando {
                let antes = br.GetColor();
                let centro = pt(bx.left + 8.0, hh / 2.0);
                br.SetColor(&col(0.94, 0.19, 0.23, 1.0));
                rt.DrawEllipse(&ell(centro, 6.0, 6.0), br, 1.3, None);
                if capture_flags & 2 != 0 {
                    for off in [-2.5, 0.5] {
                        rt.FillRectangle(&rf(centro.x + off, centro.y - 3.0, centro.x + off + 2.0, centro.y + 3.0), br);
                    }
                } else {
                    rt.FillEllipse(&ell(centro, 3.5, 3.5), br);
                }
                br.SetColor(&antes);
                if let Some(time) = time {
                    txt(rt, &time, tf_n, rf(bx.left + 21.0, bx.top, bx.right, bx.bottom), br);
                }
            } else {
                desenha_icone_captura(rt, br, bx.left + 8.0, hh / 2.0);
            }
        });
    }
    if shell::setting("barra_cafeina", "1") == "1" {
        let bx = slot(16.0, Kind::Caffeine, 0, &mut r);
        let active = crate::keepawake::status().is_some();
        status_draw!(bx.left, {
            let arrastando = TRAY_PRESS.get().as_ref().is_some_and(|p| {
                p.dragging && p.item == StatusItem::Native(Kind::Caffeine)
            });
            if arrastando {
                br.SetOpacity(0.32);
            }
            caffeine_menu::draw(rt, br, (bx.left + bx.right) / 2.0, hh / 2.0, active);
            if arrastando {
                br.SetOpacity(1.0);
            }
        });
    }
    // #342: a letra da música à esquerda do relógio (a linha que está tocando, cortada se for longa). Sem faixa ou sem
    // letra nada ocupa o lugar; barra_letra=0 tira
    if shell::setting("barra_letra", "1") != "0" {
        let mut t = ilha::letra_texto();
        if !t.is_empty() {
            const MAX_W: f32 = 260.0;
            if ui::text_width(&tf_n, &t) > MAX_W {
                let mut corte: Vec<char> = t.chars().collect();
                while !corte.is_empty() && ui::text_width(&tf_n, &format!("{}…", corte.iter().collect::<String>())) > MAX_W {
                    corte.pop();
                }
                t = format!("{}…", corte.iter().collect::<String>());
            }
            let w_ = ui::text_width(&tf_n, &t).min(MAX_W) + 2.0 * padd;
            if r - w_ > lim_d {
                add_status(rf(r - w_, 0.0, r, hh), Kind::Letra, 0);
                let lyric_rect = rf(r - w_ + padd, 0.0, r - padd, hh);
                status_draw!(r - w_, {
                    txt(rt, &t, tf_n, lyric_rect, br);
                });
                r -= w_;
            }
        }
    }
    let privacidade = if shell::setting("barra_privacidade", "1") != "0" {
        ilha::privacidade()
    } else {
        0
    };
    let ancora_privacidade = bs().hits.len() - 1;
    // a Siri entre o relógio e a Central de Controle (só com um serviço escolhido; barra_siri=0 tira)
    if siri::pronta() && shell::setting("barra_siri", "1") != "0" {
        let bx = slot(16.0, Kind::Siri, 0, &mut r);
        status_draw!(bx.left, {
            if !sym("apple.intelligence", bx, 16.0) {
                rt.DrawEllipse(&ell(pt((bx.left + bx.right) / 2.0, hh / 2.0), 6.5, 6.5), br, 1.6, None);
            }
        });
    }
    {
        let bx = slot(18.0, Kind::Cc, 0, &mut r);
        status_draw!(bx.left, {
            if !sym("switch.2", bx, 14.0) {
                draw_cc(rt, br, (bx.left + bx.right) / 2.0, hh / 2.0);
            }
        });
    }
    if !leo && shell::setting("barra_spotlight", "1") == "1" {
        let bx = slot(15.0, Kind::Spot, 0, &mut r);
        status_draw!(bx.left, {
            if !sym("magnifyingglass", bx, 15.0) {
                glyph(0xE721, bx);
            }
        });
    }
    if shell::setting("barra_teclado", "1") == "1" {
        // fonte de entrada: a sigla num quadradinho (como o "A" do ABC)
        let t = input_badge(st.hkl);
        let tfb = s().tf_badge.clone().unwrap();
        let tw = 15f32.max(ui::text_width(&tfb, &t) + 7.0);
        let bx = slot(tw, Kind::Input, 0, &mut r);
        status_draw!(bx.left, {
            let kk = rf(bx.left, hh / 2.0 - 7.5, bx.right, hh / 2.0 + 7.5);
            rt.FillRoundedRectangle(&comum::rr(kk, 3.5, 3.5), br);
            br.SetColor(&if dark { col(0.13, 0.13, 0.14, 1.0) } else { col(0.96, 0.96, 0.96, 1.0) });
            txt(rt, &t, &tfb, rf(kk.left, kk.top - 0.5, kk.right, kk.bottom - 0.5), br);
        });
    }
    // PR #178: o Bluetooth e a bateria dos dispositivos escolhidos (menu do Bluetooth > "Mostrar na barra de menus");
    // com baterias o grupo fica logo depois da fonte de entrada; sem elas, o símbolo fica no lugar de antes
    let show_bt = st.bt && shell::setting("barra_bluetooth", "0") == "1";
    struct Bateria {
        simbolo: Option<&'static str>,
        reserva: u16,
        pct: String,
        w: f32,
    }
    let (icon_w, icon_gap, device_gap, bt_gap) = (14.0f32, 3.0f32, 7.0f32, 4.0f32);
    let mut bt_w = if show_bt { 9.0f32 } else { 0.0 };
    let escolhidos = shell::setting("barra_baterias_bt", "");
    let bt_inset = if bs().hits.last().map(|h| h.kind == Kind::Input).unwrap_or(false) { padd.min(2.0) } else { padd };
    if !escolhidos.is_empty() {
        for d in central::bluetooth_batteries() {
            if !escolhidos.contains(&format!("|{}|", d.address)) {
                continue;
            }
            let nome = d.name.to_lowercase();
            let (mut simbolo, mut reserva) = (Some("battery.100percent"), 0xE850u16);
            if ["headphone", "headset", "earbud", "airpods"].iter().any(|n| nome.contains(n)) {
                (simbolo, reserva) = (Some("headphones"), 0xE7F6);
            } else if ["controller", "gamepad", "xbox", "dualsense"].iter().any(|n| nome.contains(n)) {
                (simbolo, reserva) = (Some("gamecontroller.fill"), 0xE7FC);
            } else if nome.contains("phone") || nome.contains("galaxy") {
                (simbolo, reserva) = (None, 0xE8EA);
            } else if nome.contains("keyboard") {
                simbolo = Some("keyboard.fill");
            } else if nome.contains("mouse") {
                simbolo = Some("computermouse.fill");
            }
            let pct = format!("{}%", d.battery);
            let w = icon_w + icon_gap + ui::text_width(&tf_n, &pct) + 1.0;
            let gap = if baterias.is_empty() { if show_bt { bt_gap } else { 0.0 } } else { device_gap };
            if r - bt_w - gap - w - padd - bt_inset < lim_d.max(left_end) {
                continue;
            }
            bt_w += gap + w;
            baterias.push(Bateria { simbolo, reserva, pct, w });
        }
    }
    // o rádio e as baterias abrem o mesmo menu e dividem a mesma área de clique
    let baterias = &baterias;
    let draw_bluetooth = |r: &mut f32| {
        let grupo = slot_in(bt_w, Kind::Bt, 0, r, if baterias.is_empty() { padd } else { bt_inset });
        status_draw!(grupo.left, {
            let mut x = grupo.left;
            if show_bt {
                // o símbolo do Bluetooth do Mac (não está no SF Symbols público)
                let (cx, cy, h2, w2) = (x + 4.5, hh / 2.0, 7.2f32, 3.9f32);
                if let Ok(g) = ui::d2d().CreatePathGeometry() {
                    if let Ok(sk) = g.Open() {
                        sk.BeginFigure(pt(cx - w2, cy - h2 * 0.48), D2D1_FIGURE_BEGIN_HOLLOW);
                        sk.AddLines(&[pt(cx + w2, cy + h2 * 0.48), pt(cx, cy + h2), pt(cx, cy - h2), pt(cx + w2, cy - h2 * 0.48), pt(cx - w2, cy + h2 * 0.48)]);
                        sk.EndFigure(D2D1_FIGURE_END_OPEN);
                        let _ = sk.Close();
                        let props = D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_ROUND, lineJoin: D2D1_LINE_JOIN_ROUND, ..Default::default() };
                        let stroke = ui::d2d().CreateStrokeStyle(&props, None).ok();
                        rt.DrawGeometry(&g, br, 1.5, stroke.as_ref());
                    }
                }
                x += 9.0 + bt_gap;
            }
            for b in baterias {
                let icon = rf(x, 0.0, x + icon_w, hh);
                if !b.simbolo.map(|s| sym(s, icon, 12.0)).unwrap_or(false) {
                    glyph(b.reserva, icon);
                }
                txt(rt, &b.pct, tf_n, rf(icon.right + icon_gap, 0.0, x + b.w, hh), br);
                x += b.w + device_gap;
            }
        });
    };
    if !baterias.is_empty() {
        draw_bluetooth(&mut r);
    }
    // PR #458 (Enesuygurs, issue #409): o ícone de rede aparece sempre com "Mostrar na Barra de Menus" ligado. Antes sumia
    // no cabo com o Wi-Fi desconectado e em quem não tem placa Wi-Fi, e não havia ícone de Ethernet.
    // Wi-Fi conectado > cabo (Ethernet) > Wi-Fi riscado
    if shell::setting("barra_wifi", "1") == "1" {
        let bx = slot(18.0, Kind::Net, 0, &mut r);
        let (wired, wifi_on) = (st.wired, st.wifi_on);
        status_draw!(bx.left, {
            if wired && !wifi_on {
                glyph(0xE839, bx); // Ethernet (Segoe Fluent Icons e MDL2 Assets)
            } else if !sym(if wifi_on { "wifi" } else { "wifi.slash" }, bx, 14.0) {
                glyph(0xE701, bx);
            }
        });
    }
    if st.batt && shell::setting("barra_bateria", "1") == "1" {
        let name = if st.charging {
            "battery.100percent.bolt"
        } else if st.pct > 87 {
            "battery.100percent"
        } else if st.pct > 62 {
            "battery.75percent"
        } else if st.pct > 37 {
            "battery.50percent"
        } else if st.pct > 12 {
            "battery.25percent"
        } else {
            "battery.0percent"
        };
        if liquid::golden() {
            // macOS 27: a porcentagem DENTRO do ícone (corpo cheio 25 × 12, número vazado, raio quando carrega)
            let bx = slot(29.0, Kind::Batt, 0, &mut r);
            let (pct, charging) = (st.pct, st.charging);
            status_draw!(bx.left, {
                let cy = hh / 2.0;
                let body = rf(bx.left, cy - 6.0, bx.left + 25.0, cy + 6.0);
                rt.FillRoundedRectangle(&comum::rr(body, 4.0, 4.0), br);
                rt.FillRoundedRectangle(&comum::rr(rf(body.right + 1.0, cy - 2.5, body.right + 2.8, cy + 2.5), 1.0, 1.0), br);
                let tfb = ui::format(9.5, DWRITE_FONT_WEIGHT_BOLD, false, DWRITE_TEXT_ALIGNMENT_CENTER);
                br.SetColor(&if dark { col(0.15, 0.13, 0.12, 0.92) } else { col(1.0, 1.0, 1.0, 0.95) });
                let trr = rf(body.left, body.top - 0.5, body.right - if charging { 6.0 } else { 0.0 }, body.bottom - 0.5);
                txt(rt, &pct.clamp(0, 100).to_string(), &tfb, trr, br);
                if charging {
                    let bx0 = body.right - 6.5;
                    if let Ok(g) = ui::d2d().CreatePathGeometry() {
                        if let Ok(sk) = g.Open() {
                            sk.BeginFigure(pt(bx0 + 2.6, cy - 4.5), D2D1_FIGURE_BEGIN_FILLED);
                            sk.AddLines(&[pt(bx0, cy + 0.6), pt(bx0 + 1.9, cy + 0.6), pt(bx0 + 1.1, cy + 4.5), pt(bx0 + 3.8, cy - 0.8), pt(bx0 + 1.9, cy - 0.8)]);
                            sk.EndFigure(D2D1_FIGURE_END_CLOSED);
                            let _ = sk.Close();
                            rt.FillGeometry(&g, br, None);
                        }
                    }
                }
            });
        } else {
            let bx = slot(27.0, Kind::Batt, 0, &mut r);
            status_draw!(bx.left, {
                sym(name, bx, 13.0);
            });
        }
    }
    if shell::setting("barra_som", "1") == "1" {
        let name = if !st.sound || st.muted {
            "speaker.slash.fill"
        } else if st.phones {
            "headphones"
        } else if st.vol < 0.01 {
            "speaker.fill"
        } else if st.vol < 0.34 {
            "speaker.wave.1.fill"
        } else if st.vol < 0.67 {
            "speaker.wave.2.fill"
        } else {
            "speaker.wave.3.fill"
        };
        let bx = slot(if st.phones { 16.0 } else { 21.0 }, Kind::Sound, 0, &mut r);
        let altura = if st.phones { 16.0 } else { 14.0 };
        let mudo = !st.sound || st.muted;
        status_draw!(bx.left, {
            if !sym(name, bx, altura) {
                glyph(if mudo { 0xE74F } else { 0xE767 }, bx);
            }
        });
    }
    if baterias.is_empty() && show_bt {
        draw_bluetooth(&mut r);
    }
    let icons = tray::icons();
    let vis_tray = crate::barraicones::ordered_visible(&icons);
    let usos = USO_QUER.load(Ordering::Relaxed);
    let centro = hh / 2.0;
    let mut indicadores = Vec::new();
    for (i, &(bit, chave, nome, aba)) in INDICADORES.iter().enumerate().rev() {
        if usos & bit == 0 {
            continue;
        }
        let modo = ModoIndicador::ler(chave);
        let layout = LayoutIndicador::ler(chave);
        let mut linhas = Vec::new();
        let grade = if modo.mostra_valor() && layout.grade() {
            let rotulo = (layout == LayoutIndicador::Rotulo).then(|| tr(nome));
            let valores = [true, false].map(|superior| linhas_indicador(chave, aba, superior)
                .into_iter().map(|id| valor_linha(&st, aba, nome, id)).collect());
            Some(GradeIndicador::medir(
                rotulo,
                valores,
                |texto| ui::text_width(tf_unica, texto),
                |texto| ui::text_width(tf_dupla, texto),
            ))
        } else {
            if modo.mostra_valor() {
                for superior in [true, false] {
                    let ids = linhas_indicador(chave, aba, superior);
                    if !ids.is_empty() {
                        linhas.push(texto_linha(&st, aba, nome, &ids));
                    }
                }
            }
            None
        };
        let tf = if linhas.len() == 2 { tf_dupla } else { tf_unica };
        let largura_texto = grade.as_ref().map_or_else(|| linhas.iter()
            .map(|linha| mede_linha(linha, |texto| ui::text_width(tf, texto)))
            .fold(0.0, f32::max), GradeIndicador::largura);
        indicadores.push((i, aba, modo, linhas, grade, largura_texto));
    }
    let limite = lim_d.max(left_end + 8.0);
    let largura_indicador = |texto: f32, modo: ModoIndicador, curva: f32| {
        let grafico = if modo.mostra_curva() {
            curva + if texto == 0.0 { 19.0 } else { 5.0 }
        } else if texto == 0.0 {
            16.0
        } else {
            0.0
        };
        texto + grafico + 12.0
    };
    let largura_total = |curva: f32| -> f32 {
        indicadores.iter().map(|(_, _, modo, _, _, largura)| largura_indicador(*largura, *modo, curva)).sum()
    };
    let disponivel = (r - limite).max(0.0);
    let sobra = (disponivel - largura_total(12.0)).max(0.0);
    let reserva_bandeja = if vis_tray.is_empty() { 0.0 } else {
        ((vis_tray.len().min(3) as f32 * (17.0 + 2.0 * padd)) + 42.0).min(sobra)
    };
    let largura_curva = [30.0, 20.0, 12.0].into_iter()
        .find(|&curva| largura_total(curva) <= disponivel - reserva_bandeja).unwrap_or(12.0);
    let mut tem_indicador = false;
    for (i, aba, modo, linhas, grade, largura_texto) in indicadores {
        let esquerda = r - largura_indicador(largura_texto, modo, largura_curva);
        if esquerda < limite {
            continue;
        }
        add_status(rf(esquerda, 0.0, r, hh), Kind::Stats(aba), 0);
        let historico = &st.historico_uso[i];
        status_draw!(esquerda, {
            let cor = fg_or_lit();
            if tem_indicador {
                br.SetColor(&col(cor.r, cor.g, cor.b, 0.30));
                rt.DrawLine(pt(r, centro - 5.5), pt(r, centro + 5.5), br, 0.7, None);
            }
            br.SetColor(&cor);
            let texto_x = esquerda + 6.0;
            if let Some(grade) = grade {
                if let Some(rotulo) = &grade.rotulo {
                    txt(rt, rotulo, tf_unica, rf(texto_x - 2.0, 0.0, texto_x + grade.largura_identidade + 2.0, hh), br);
                } else {
                    desenha_icone_uso(rt, br, aba, texto_x + grade.largura_identidade / 2.0, centro);
                }
                for (linha, (top, bottom)) in grade.linhas.iter().zip(faixa_linhas(hh)) {
                    for (coluna, valor) in linha.iter().enumerate() {
                        let cx = texto_x + grade.inicio_coluna(coluna);
                        if coluna == 1 {
                            br.SetColor(&col(cor.r, cor.g, cor.b, 0.28));
                            let divisor = cx - ESPACO_GRADE / 2.0;
                            rt.DrawLine(pt(divisor, top + 1.0), pt(divisor, bottom - 1.0), br, 0.65, None);
                            br.SetColor(&cor);
                        }
                        txt(rt, valor, tf_dupla, rf(cx - 2.0, top, cx + grade.larguras[coluna] + 2.0, bottom), br);
                    }
                }
            } else if linhas.is_empty() {
                desenha_icone_uso(rt, br, aba, texto_x + 7.0, centro);
            } else if linhas.len() == 1 {
                txt(rt, &linhas[0].0, tf_unica, rf(texto_x - 2.0, 0.0, texto_x + largura_texto + 2.0, hh), br);
            } else {
                for ((texto, _), (top, bottom)) in linhas.iter().zip(faixa_linhas(hh)) {
                    txt(rt, texto, tf_dupla, rf(texto_x - 2.0, top, texto_x + largura_texto + 2.0, bottom), br);
                }
            }
            if modo.mostra_curva() {
                let curva_x = texto_x + if largura_texto == 0.0 { 19.0 } else { largura_texto + 5.0 };
                if historico.iter().any(Option::is_some) {
                    br.SetColor(&if dark || lit_now.get() { col(0.35, 0.68, 1.0, 1.0) } else { col(0.05, 0.42, 0.97, 1.0) });
                    desenha_curva_uso(rt, br, historico, aba, rf(curva_x, centro - 5.0, curva_x + largura_curva, centro + 4.0));
                } else {
                    txt(rt, "—", tf_unica, rf(curva_x, 0.0, curva_x + largura_curva, hh), br);
                }
            }
        });
        tem_indicador = true;
        r = esquerda;
    }
    let mut name = s().desktop_name.clone();
    let name_width = (r - lim_d.max(left_end + 8.0) - 2.0 * padd).clamp(0.0, 144.0).floor();
    if !name.is_empty() && name_width >= 18.0 {
        let mut width = ui::text_width(&tf_n, &name).ceil();
        if width > name_width && name_width < 64.0 {
            name = format!("{}{}", tr("Mesa "), s().desktop_number);
            width = ui::text_width(&tf_n, &name).ceil();
            if width > name_width {
                name = s().desktop_number.to_string();
                width = ui::text_width(&tf_n, &name).ceil();
            }
        } else if width > name_width {
            while let Some((end, _)) = name.char_indices().next_back() {
                name.truncate(end);
                width = ui::text_width(&tf_n, &format!("{name}…")).ceil();
                if width <= name_width {
                    break;
                }
            }
            name.push('…');
        }
        let bx = slot(width.min(name_width), Kind::Desktop, 0, &mut r);
        status_draw!(bx.left, {
            txt(rt, &name, tf_n, bx, br);
        });
    }
    let px = (17.0 * sc).round() as u32;
    for &i in vis_tray.iter().rev() {
        let t = icons[i].clone();
        if r - 37.0 < if lim_d > 0.0 { lim_d + 34.0 } else { left_end + 60.0 } {
            s().overflow = true; // sem espaço: o ícone passa para a gaveta
            break;
        }
        let bx = slot(17.0, Kind::Tray, i as i32, &mut r);
        bs().tray_ids.insert(i, TrayIdentity::of(&t));
        status_draw!(bx.left, |offset| {
            // PR #358: o ícone mínimo embutido, o escolhido pela pessoa ou o original (com o filtro cinza, se ligado)
            let mono = crate::barraicones::resolve(&t, px, dark, false);
            if let Some(bmp) = ui::bitmap(rt, px, px, &mono) {
                // no pixel inteiro (1:1 com o bitmap)
                let (cxp, cyp) = ((bx.left + bx.right) / 2.0 * sc + offset * sc, hh / 2.0 * sc);
                let (l0, t0) = ((cxp - px as f32 / 2.0).round() / sc - offset, (cyp - px as f32 / 2.0).round() / sc);
                let arrastando = TRAY_PRESS.get().as_ref().is_some_and(|p| p.dragging && p.item == StatusItem::Tray(TrayIdentity::of(&t)));
                rt.DrawBitmap(&bmp, Some(&rf(l0, t0, l0 + px as f32 / sc, t0 + px as f32 / sc)), if arrastando { 0.32 } else { 1.0 }, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None);
            }
        });
    }

    let any_hidden = icons.iter().any(|t| !t.hidden && !t.icon.0.is_null() && !is_shown(t) && !tray::is_privacy(t));
    let arrastando = TRAY_PRESS.get().as_ref().is_some_and(|p| p.dragging && !p.control && matches!(p.item, StatusItem::Tray(_)));
    let golden = liquid::golden();
    let largura_gaveta = if golden { 14.0 } else { 8.0 };
    let largura_slot = largura_gaveta + 2.0 * padd;
    let reserva_gaveta = if !vis_tray.is_empty() || any_hidden || arrastando { largura_slot } else { 0.0 };
    let status_order = status_order();
    let mut posicoes = if status_order.is_empty() && gap.is_none() {
        HashMap::new()
    } else {
        status_positions(bs(), &crate::barraicones::order_keys(&icons), &status_order, gap, limite + reserva_gaveta, left_end + 60.0)
    };
    let mut ocultos = Vec::new();
    if gap.is_some() {
        r = posicoes.values().copied().fold(ww - 10.0, f32::min);
    }
    let mut original = mat::ident();
    rt.GetTransform(&mut original);
    let desenhos = desenhos.into_inner();
    for (index, draw) in desenhos {
        let h = &mut bs().hits[index];
        let posicao = posicoes.remove(&index);
        if gap.is_some() && posicao.is_none() {
            if h.kind == Kind::Tray {
                s().overflow = true;
                let tray_index = h.index as usize;
                bs().tray_ids.remove(&tray_index);
            }
            ocultos.push(index);
            continue;
        }
        let offset = posicao.unwrap_or(h.r.left) - h.r.left;
        h.r.left += offset;
        h.r.right += offset;
        let (r, kind) = (h.r, h.kind);
        rt.SetTransform(&original);
        highlight_hit(r, kind, index);
        br.SetColor(&fg_or_lit());
        rt.SetTransform(&mat::mul(&mat::trans(offset, 0.0), &original));
        draw(offset);
    }
    rt.SetTransform(&original);
    if privacidade != 0 && !ocultos.contains(&ancora_privacidade) {
        let r = bs().hits[ancora_privacidade].r.left;
        br.SetColor(&if privacidade & 2 != 0 { col(0.20, 0.78, 0.35, 1.0) } else { col(1.0, 0.58, 0.0, 1.0) });
        rt.FillEllipse(&ell(pt(r, hh / 2.0), 3.0, 3.0), br);
    }
    let mut index = 0;
    bs().hits.retain(|_| {
        let visible = ocultos.binary_search(&index).is_err();
        index += 1;
        visible
    });
    let br = br.clone();
    let tf_n = tf_n.clone();
    let tem_bandeja = bs().hits.iter().any(|h| h.kind == Kind::Tray);
    let mostra_gaveta = arrastando || (gap.is_some() && s().overflow)
        || if golden { s().overflow || any_hidden } else { any_hidden && shell::setting("barra_seta", "0") == "1" };
    let destacar_gaveta = |bx: RectF| {
        if arrastando && bx.left >= 0.0 {
            br.SetColor(&col(0.12, 0.50, 1.0, 0.20));
            rt.FillRoundedRectangle(&comum::rr(rf(bx.left - 4.0, 3.0, bx.right + 4.0, hh - 3.0), 5.0, 5.0), &br);
            br.SetColor(&fg_or_lit());
        }
    };
    let borda_gaveta = status_right_edge(r, largura_slot, gap);
    let cabe_gaveta = borda_gaveta - largura_slot >= if gap.is_some() { limite } else { lim_d };
    if mostra_gaveta && (gap.is_none() || cabe_gaveta) {
        r = borda_gaveta;
        let bx = slot(largura_gaveta, Kind::More, 0, &mut r);
        destacar_gaveta(bx);
        let (cx, cy) = ((bx.left + bx.right) / 2.0, hh / 2.0);
        if golden {
            for k in 0..2 {
                let ox = cx - 3.5 + k as f32 * 5.5;
                rt.DrawLine(pt(ox - 2.2, cy - 4.5), pt(ox + 2.2, cy), &br, 1.5, None);
                rt.DrawLine(pt(ox + 2.2, cy), pt(ox - 2.2, cy + 4.5), &br, 1.5, None);
            }
        } else if !sym("chevron.left", bx, 12.0) {
            rt.DrawLine(pt(cx + 2.0, cy - 5.0), pt(cx - 2.5, cy), &br, 1.6, None);
            rt.DrawLine(pt(cx - 2.5, cy), pt(cx + 2.0, cy + 5.0), &br, 1.6, None);
        }
    } else if tem_bandeja && cabe_gaveta {
        // A gaveta vazia aparece durante o arrasto sem mover os demais itens.
        r = borda_gaveta - largura_slot;
    }
    s().overflow = false;
    let azul = col(0.12, 0.50, 1.0, 1.0);
    match *TRAY_DROP.get() {
        Some(TrayDrop::Insert { bar: alvo, item, before }) if alvo == bar => {
            let b = bs();
            if let Some(h) = b.hits.iter().find(|h| status_item(b, h) == Some(item)) {
                let marca = if before { h.r.left + 1.0 } else { h.r.right - 1.0 };
                br.SetColor(&azul);
                rt.DrawLine(pt(marca, 4.0), pt(marca, hh - 4.0), &br, 2.0, None);
            }
        }
        Some(TrayDrop::Hide { bar: alvo, button }) if alvo == bar => {
            if let Some(h) = bs().hits.iter().find(|h| h.kind == button) {
                br.SetColor(&azul);
                let contorno = rf(h.r.left + 2.0, 3.0, h.r.right - 2.0, hh - 3.0);
                rt.DrawRoundedRectangle(&comum::rr(contorno, 5.0, 5.0), &br, 1.5, None);
            }
        }
        Some(TrayDrop::Pin(alvo)) if alvo == bar => {
            let r = status_right_edge(r + 8.0, 16.0, gap) - 8.0;
            br.SetColor(&azul);
            rt.DrawLine(pt(r - 8.0, hh - 2.0), pt(r + 8.0, hh - 2.0), &br, 2.0, None);
        }
        _ => {}
    }
    // menus do app (entre o nome e os ícones)
    for (i, t) in s().titles.clone().iter().enumerate() {
        let w_ = ui::text_width(&tf_n, t) + 20.0;
        if x + w_ > (r - 8.0).min(lim_e) {
            break;
        }
        add(rf(x, 0.0, x + w_, hh), Kind::Menu, i as i32);
        br.SetColor(&fg_or_lit());
        txt(rt, t, &tf_n, rf(x + 10.0, 0.0, x + w_, hh), &br);
        x += w_;
    }
}
// ---- menus
/// menus próprios para os apps sem menu Win32 (os itens mandam o atalho do Windows do app); 0 = separador
struct MenuDef {
    title: &'static str,
    ids: &'static [i32],
}
static BROWSER: &[MenuDef] = &[
    MenuDef { title: "Arquivo", ids: &[1020, 1001, 5001, 5002, 0, 5003, 5004, 0, 5005, 5006, 5007, 0, 1005] },
    MenuDef { title: "Editar", ids: &[1010, 5070, 0, 1012, 1013, 1014, 1015, 0, 1016] },
    MenuDef { title: "Visualizar", ids: &[5010, 0, 5011, 5012, 5013, 0, 5014, 5015, 5016, 5017, 0, 5018, 5019] },
    MenuDef { title: "Histórico", ids: &[5020, 1040, 1041, 0, 5021, 5022] },
    MenuDef { title: "Favoritos", ids: &[5030, 0, 5031, 5032] },
    MenuDef { title: "Aba", ids: &[5040, 5041] },
    MenuDef { title: "Janela", ids: &[5050, 5051] },
    MenuDef { title: "Ajuda", ids: &[5060] },
];
static DISCORD: &[MenuDef] = &[MenuDef { title: "Editar", ids: &[1010, 5070, 0, 1012, 1013, 1014, 1015] }, MenuDef { title: "Visualizar", ids: &[5071, 5072, 0, 5015, 5016, 5017] }, MenuDef { title: "Janela", ids: &[] }, MenuDef { title: "Ajuda", ids: &[5073] }];
static WHATSAPP: &[MenuDef] = &[
    MenuDef { title: "Arquivo", ids: &[5080, 5081, 0, 1003] },
    MenuDef { title: "Editar", ids: &[1010, 1011, 0, 1012, 1013, 1014, 1015, 0, 1016] },
    MenuDef { title: "Visualizar", ids: &[5015, 5016, 5017] },
    MenuDef { title: "Janela", ids: &[] },
    MenuDef { title: "Ajuda", ids: &[] },
];
static ELECTRON: &[MenuDef] = &[
    MenuDef { title: "Arquivo", ids: &[1001, 0, 1003] },
    MenuDef { title: "Editar", ids: &[1010, 5070, 0, 1012, 1013, 1014, 1015] },
    MenuDef { title: "Visualizar", ids: &[5071, 0, 5015, 5016, 5017] },
    MenuDef { title: "Janela", ids: &[] },
    MenuDef { title: "Ajuda", ids: &[] },
];
static SPOTIFY: &[MenuDef] = &[
    MenuDef { title: "Arquivo", ids: &[5100, 0, 1003] },
    MenuDef { title: "Editar", ids: &[1010, 1011, 0, 1012, 1013, 1014, 1015, 0, 5108] },
    MenuDef { title: "Visualizar", ids: &[5015, 5016, 5017] },
    MenuDef { title: "Reprodução", ids: &[5101, 5102, 5103, 0, 5104, 5105, 0, 5106, 5107] },
    MenuDef { title: "Janela", ids: &[] },
    MenuDef { title: "Ajuda", ids: &[] },
];
static VSCODE: &[MenuDef] = &[
    MenuDef { title: "Arquivo", ids: &[5120, 5121, 0, 1002, 0, 1004, 5122, 0, 5123] },
    MenuDef { title: "Editar", ids: &[1010, 1011, 0, 1012, 1013, 1014, 0, 1016, 5124, 0, 5125] },
    MenuDef { title: "Seleção", ids: &[1015] },
    MenuDef { title: "Visualizar", ids: &[5126, 0, 5127, 5125, 5128, 5129, 0, 5134, 0, 5016, 5017, 5015] },
    MenuDef { title: "Ir", ids: &[5130, 5131] },
    MenuDef { title: "Executar", ids: &[5132, 5133] },
    MenuDef { title: "Janela", ids: &[] },
    MenuDef { title: "Ajuda", ids: &[] },
];
fn app_menus(app: Option<&App>) -> Option<&'static [MenuDef]> {
    // o programa da janela ativa (o App do Chrome casa pelo AUMID e pode vir sem o .exe)
    static CACHE: Global<(isize, String)> = Global::new((0, String::new()));
    let c = CACHE.get();
    let mut path = app.map(|a| a.exe.clone()).unwrap_or_default();
    let fg = s().fg;
    if !fg.0.is_null() && fg.0 as isize == c.0 {
        if !c.1.is_empty() {
            path = c.1.clone();
        }
    } else if !fg.0.is_null() {
        let mut pid = 0;
        if unsafe { GetWindowThreadProcessId(fg, Some(&mut pid)) } != 0 && pid != 0 {
            *c = (fg.0 as isize, crate::apps::exe_of_pid(pid));
            if !c.1.is_empty() {
                path = c.1.clone();
            }
        }
    }
    if path.is_empty() {
        return None;
    }
    let n = path.rsplit(['\\', '/']).next().unwrap_or("").to_lowercase();
    match n.as_str() {
        "chrome.exe" | "msedge.exe" | "brave.exe" | "vivaldi.exe" => Some(BROWSER),
        "discord.exe" | "discordptb.exe" | "discordcanary.exe" => Some(DISCORD),
        "claude.exe" => Some(ELECTRON),
        "spotify.exe" => Some(SPOTIFY),
        "code.exe" | "cursor.exe" | "code - insiders.exe" => Some(VSCODE),
        _ if n.contains("whatsapp") => Some(WHATSAPP),
        _ => None,
    }
}
fn generic_titles(app: Option<&App>) -> Vec<String> {
    if !s().finder_active {
        if let Some(defs) = app_menus(app) {
            return defs.iter().map(|d| tr(d.title)).collect();
        }
    }
    if s().finder_active {
        return ["Arquivo", "Editar", "Visualizar", "Ir", "Janela", "Ajuda"].iter().map(|t| tr(t)).collect();
    }
    ["Arquivo", "Editar", "Janela", "Ajuda"].iter().map(|t| tr(t)).collect()
}
fn generic_menu(title: &str, app: Option<&App>) -> Vec<Item> {
    let mut pre: Vec<Item> = Vec::new(); // Janela: itens do app antes dos comuns
    if !s().finder_active {
        if let Some(defs) = app_menus(app) {
            if let Some(d) = defs.iter().find(|d| tr(d.title) == title) {
                let mut v: Vec<Item> = d.ids.iter().map(|&id| if id != 0 { kc(id) } else { sep() }).collect();
                if title != tr("Janela") {
                    if v.is_empty() {
                        v.push(it(&tr("Nenhum item"), 0).disabled(true));
                    }
                    return v;
                }
                if !v.is_empty() {
                    pre = v;
                    pre.push(sep());
                }
            }
        }
    }
    if title == tr("Arquivo") {
        if s().finder_active {
            return vec![kc(1001), kc(1020), kc(1021), sep(), kc(1002), kc(1003), sep(), kc(1022), sep(), kc(1023)];
        }
        return vec![kc(1001), kc(1002), sep(), kc(1003), kc(1004), sep(), kc(1005)];
    }
    if title == tr("Editar") {
        return vec![kc(1010), kc(1011), sep(), kc(1012), kc(1013), kc(1014), kc(1015), sep(), kc(1016)];
    }
    if title == tr("Visualizar") {
        return vec![kc(1030), kc(1031), kc(1032), kc(1033), sep(), kc(1034)];
    }
    if title == tr("Ir") {
        return vec![kc(1040), kc(1041), kc(1042), sep(), kc(1043), sep(), it(&tr("Recentes"), 1100), it(&tr("Documentos"), 1101), it(&tr("Mesa"), 1102), it(&tr("Downloads"), 1103), it(&tr("Início"), 1104), it(&tr("Este Computador"), 1105), it(&tr("Aplicativos"), 1106)];
    }
    if title == tr("Janela") {
        let mut v = pre;
        v.extend([it(&tr("Minimizar"), 1200), it(&tr("Zoom"), 1201), sep(), it(&tr("Trazer Tudo para a Frente"), 1202)]);
        if let Some(a) = app {
            if !a.wins.is_empty() {
                v.push(sep());
                for (k, w_) in a.wins.iter().enumerate().take(20) {
                    v.push(it(&w_.title, 3000 + k as i32).checked(w_.hwnd == s().fg));
                }
            }
        }
        return v;
    }
    if title == tr("Ajuda") {
        return vec![kc(1050)];
    }
    Vec::new()
}
/// os atalhos mais novos de shell:Recent
fn recentes() -> Vec<String> {
    let dir = known_folder(&FOLDERID_Recent);
    let mut files: Vec<(std::time::SystemTime, String)> = std::fs::read_dir(&dir)
        .map(|rd| rd.flatten().filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk"))).map(|e| (e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), e.path().to_string_lossy().into_owned())).collect())
        .unwrap_or_default();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files.into_iter().map(|x| x.1).collect()
}
pub fn known_folder(id: &GUID) -> String {
    unsafe {
        match SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) {
            Ok(p) => {
                let r = from_w(p.as_wide());
                CoTaskMemFree(Some(p.0 as *const c_void));
                r
            }
            Err(_) => String::new(),
        }
    }
}
fn logo_menu() -> Vec<Item> {
    let mut recent: Vec<Item> = recentes().iter().take(10).enumerate().map(|(k, f)| {
        let n = f.rsplit('\\').next().unwrap_or("").trim_end_matches(".lnk").to_string();
        it(&n, 4000 + k as i32)
    }).collect();
    if recent.is_empty() {
        recent.push(it(&tr("Nenhum item"), 0).disabled(true));
    }
    let mut user = [0u16; 128];
    let mut n = 128u32;
    unsafe {
        let _ = GetUserNameW(PWSTR(user.as_mut_ptr()), &mut n);
    }
    vec![
        it(&tr("Sobre Este Mac"), 100),
        it(&tr("Novidades do WacOS"), 110),
        sep(),
        it(&tr("Ajustes do Sistema…"), 101),
        it(&tr("Microsoft Store…"), 102),
        sep(),
        it(&tr("Itens Recentes"), 0).sub(recent),
        sep(),
        it(&tr("Forçar Encerrar…"), 103),
        sep(),
        it(&tr("Repousar"), 104),
        it(&tr("Reiniciar…"), 105),
        it(&tr("Desligar…"), 106),
        sep(),
        it(&tr("Bloquear Tela"), 107),
        it(&format!("{}{}…", tr("Encerrar Sessão de "), from_w(&user)), 108),
        sep(),
        it(&tr("Sair do Shell (voltar à barra do Windows)"), 109),
    ]
}
fn app_menu(a: Option<&App>) -> Vec<Item> {
    let n = a.map(|a| a.name.clone()).unwrap_or_else(|| s().app_name.clone());
    vec![it(&format!("{}{n}", tr("Sobre ")), 200), sep(), kc(1051), sep(), it(&format!("{}{n}", tr("Ocultar ")), 201), it(&tr("Ocultar Outros"), 202), it(&tr("Mostrar Tudo"), 203), sep(), it(&format!("{}{n}", tr("Encerrar ")), 204)]
}
fn shutdown(how: EXIT_WINDOWS_FLAGS) {
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut tok).is_ok() {
            let mut tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
            let _ = LookupPrivilegeValueW(PCWSTR::null(), SE_SHUTDOWN_NAME, &mut tp.Privileges[0].Luid);
            tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
            let _ = AdjustTokenPrivileges(tok, false, Some(&tp), 0, None, None);
            let _ = CloseHandle(tok);
        }
        let _ = ExitWindowsEx(how, SHTDN_REASON_FLAG_PLANNED);
    }
}
fn open(what: &str, args: &str) {
    if what.starts_with("ms-settings:") {
        shell::open_settings(what); // o nosso Ajustes do Sistema
        return;
    }
    shell::abrir(Some("open"), what, args, "", SW_SHOWNORMAL);
}
fn open_finder(args: &str) {
    if let Some(a) = apps::list().iter().find(|a| a.finder) {
        shell::abrir(Some("open"), &a.launch, args, "", SW_SHOWNORMAL);
    }
}
fn icone_pc() -> &'static str {
    if shell::setting("sobre_mac", "pc") == "macstudio" {
        "pack:macstudio"
    } else {
        "sym:pc"
    }
}
fn run(id: i32, app: Option<&mut App>) {
    if let Some(k) = KEY_CMDS.iter().find(|k| k.id == id) {
        // atalho de teclado para o app ativo
        unsafe {
            if !s().fg.0.is_null() {
                let _ = SetForegroundWindow(s().fg);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
        send_keys(k.keys);
        return;
    }
    if (1000..1100).contains(&id) {
        return;
    }
    let fg = s().fg;
    unsafe {
        match id {
            100 => sobre::show(),
            110 => crate::novidades::show(),
            101 => shell::open_settings(""),
            102 => open("ms-windows-store:", ""),
            103 => shell::open_force_quit(false),
            104 => {
                let _ = SetSuspendState(false, false, false);
            }
            // como no Mac: alerta com o ícone do computador, Cancelar | Reiniciar/Desligar
            105 => alertas::confirm(&tr("Tem certeza de que deseja reiniciar o computador agora?"), "", &tr("Reiniciar"), Box::new(|| shutdown(EWX_REBOOT)), icone_pc()),
            106 => alertas::confirm(&tr("Tem certeza de que deseja desligar o computador agora?"), "", &tr("Desligar"), Box::new(|| shutdown(EWX_POWEROFF)), icone_pc()),
            107 => bloqueio::lock(),
            108 => alertas::confirm(&tr("Tem certeza de que deseja encerrar todos os aplicativos e sair agora?"), "", &tr("Encerrar Sessão"), Box::new(|| {
                let _ = ExitWindowsEx(EWX_LOGOFF, SHUTDOWN_REASON(0));
            }), icone_pc()),
            109 => crate::quit("menu do logo"),
            200 => {
                // issue #548: o Sobre do Finder (e dos apps do WacOS) abria as Propriedades do Windows do .exe, uma
                // folha que ficava presa na tela. Agora é um aviso próprio com o ícone, o nome e a versão do WacOS
                let dir = shell::dir().to_lowercase();
                let proprio = app.as_ref().is_none_or(|a| a.finder || a.exe.is_empty() || a.exe.to_lowercase().starts_with(&dir));
                if proprio {
                    let nome = app.as_ref().map(|a| if a.finder { "Finder".to_string() } else { a.name.clone() }).unwrap_or_else(|| "Finder".into());
                    let exe = app.as_ref().filter(|a| !a.finder && !a.exe.is_empty()).map(|a| a.exe.clone()).unwrap_or_else(|| format!("{}\\{}", shell::dir(), comum::nomes::EXE_FINDER));
                    let v = crate::novidades::versao();
                    let texto = format!("{} {}\nWacOS", tr("Versão"), if v.is_empty() { "dev".to_string() } else { v });
                    crate::alertas::informar(&nome, &texto, &exe);
                } else if let Some(a) = &app {
                    shell::abrir(Some("properties"), &a.exe, "", "", SW_SHOWNORMAL);
                }
            }
            201 => {
                if let Some(a) = app {
                    apps::hide(a);
                }
                return;
            }
            202 => {
                let me = app.map(|a| a.id.clone());
                for a in apps::list().iter_mut() {
                    if Some(&a.id) != me.as_ref() {
                        apps::hide(a);
                    }
                }
                return;
            }
            203 => {
                for a in apps::list().iter() {
                    for w_ in &a.wins {
                        if w_.minimized {
                            let _ = ShowWindow(w_.hwnd, SW_SHOWNOACTIVATE);
                        }
                    }
                }
            }
            204 => {
                if let Some(a) = app {
                    apps::quit(a);
                }
                return;
            }
            1100 => open_finder("shell:Recent"),
            1101 => open_finder("shell:Personal"),
            1102 => open_finder("shell:Desktop"),
            1103 => open_finder("shell:Downloads"),
            1104 => open_finder("shell:Profile"),
            1105 => open_finder("shell:MyComputerFolder"),
            1106 => open_finder("shell:Common Programs"),
            1200 => {
                if !fg.0.is_null() {
                    let _ = ShowWindow(fg, SW_MINIMIZE);
                }
            }
            1201 => {
                if !fg.0.is_null() {
                    let _ = ShowWindow(fg, if IsZoomed(fg).as_bool() { SW_RESTORE } else { SW_MAXIMIZE });
                }
            }
            1202 => {
                if let Some(a) = app {
                    apps::activate(a);
                }
                return;
            }
            _ => {}
        }
        if (3000..3100).contains(&id) {
            if let Some(a) = app {
                if let Some(w_) = a.wins.get((id - 3000) as usize) {
                    if IsIconic(w_.hwnd).as_bool() {
                        shell::restaurar(w_.hwnd);
                    }
                    let _ = SetForegroundWindow(w_.hwnd);
                }
            }
        }
    }
}
fn show_at(hit: i32, items: &[Item]) -> i32 {
    with_menu_at(hit, |owner, p| ctxmenu::show_items(owner, p, items))
}
fn with_menu_at<T>(hit: i32, show: impl FnOnce(HWND, POINT) -> T) -> T {
    let original = bs().hits[hit as usize];
    let bar = cur();
    s().open = Some((original.kind, original.index));
    s().open_bar = bar;
    render();
    let sc = ui::scale(cur());
    let mut wr = RECT::default();
    unsafe {
        let _ = GetWindowRect(cur(), &mut wr);
    }
    let h = bs().hits.iter().find(|h| h.kind == original.kind && h.index == original.index).copied().unwrap_or(original);
    let mut p = POINT { x: wr.left + (h.r.left * sc).round() as i32, y: wr.bottom };
    // Tahoe: o menu abre 1 pt abaixo da barra e 4 pt à esquerda do título
    if liquid::on() {
        p = POINT { x: wr.left + ((h.r.left + 6.0) * sc).round() as i32, y: wr.bottom + sc.round() as i32 };
    }
    if cur() == s().bar && embaixo() {
        // na linha do Dock os menus sobem, centrados no item
        p = POINT { x: wr.left + ((h.r.left + h.r.right) / 2.0 * sc).round() as i32, y: wr.top - (4.0 * sc).round() as i32 };
        ctxmenu::above_next();
    }
    unsafe {
        let _ = ShowWindow(s().owner, SW_SHOWNA); // escondida fora do menu: visível, recebia o foco ao minimizar a janela da frente (#199)
        let _ = SetForegroundWindow(s().owner); // o menu fecha se a janela dona não estiver na frente
    }
    let result = show(s().owner, p);
    unsafe {
        let _ = ShowWindow(s().owner, SW_HIDE);
    }
    s().closed_hit = Some((bar, original.kind, original.index));
    s().closed_hit_at = unsafe { GetTickCount() };
    s().open = None;
    render();
    if s().trocando {
        s().trocando = false;
    } else if !s().fg.0.is_null() && unsafe { IsWindow(s().fg).as_bool() } {
        unsafe {
            let _ = SetForegroundWindow(s().fg);
        }
    }
    result
}

// A barra não ativa. Se o Windows negar a transferência de permissão de
// primeiro plano, usa a mesma janela que recebe o foco dos menus da barra.
pub fn allow_tray_foreground(pid: u32) {
    unsafe {
        if pid == 0 || AllowSetForegroundWindow(pid).is_ok() {
            return;
        }
        let owner = s().owner;
        if !owner.0.is_null() && !IsWindowVisible(owner).as_bool() {
            let _ = ShowWindow(owner, SW_SHOWNA);
            let _ = SetForegroundWindow(owner);
            let _ = AllowSetForegroundWindow(pid);
            let _ = ShowWindow(owner, SW_HIDE);
        }
    }
}

pub fn tray_icon_rect(icon: &TrayIcon) -> Option<RECT> {
    let item = StatusItem::Tray(TrayIdentity::of(icon));
    for bar in std::iter::once(cur()).chain(std::iter::once(s().bar)).chain(s().extras.clone()) {
        let Some(b) = s().state.get(&(bar.0 as isize)) else { continue };
        let Some(hit) = b.hits.iter().find(|h| status_item(b, h) == Some(item)) else { continue };
        unsafe {
            let mut r = RECT::default();
            if IsWindowVisible(bar).as_bool() && GetWindowRect(bar, &mut r).is_ok() {
                let sc = ui::scale(bar);
                return Some(RECT {
                    left: r.left + (hit.r.left * sc).round() as i32,
                    top: r.top + (hit.r.top * sc).round() as i32,
                    right: r.left + (hit.r.right * sc).round() as i32,
                    bottom: r.top + (hit.r.bottom * sc).round() as i32,
                });
            }
        }
    }
    None
}

fn tray_available(t: &TrayIcon) -> bool {
    !t.hidden && !t.icon.0.is_null() && !tray::is_privacy(t) && unsafe { IsWindow(t.hwnd).as_bool() }
}

fn tray_menu_item(t: &TrayIcon, id: i32) -> Item {
    let name = tray_key(t);
    let mut item = it(&if name.is_empty() { tr("(sem nome)") } else { name }, id);
    item.img = 32;
    item.img_px = crate::barraicones::resolve(t, 32, ui::dark() && !liquid::leopard(), true);
    item
}

fn tray_current_row(original: &TrayIcon, icons: &[TrayIcon]) -> Option<usize> {
    TrayIdentity::of(original).index(icons)
}

#[derive(Clone, Copy, PartialEq)]
struct TrayIdentity {
    hwnd: HWND,
    uid: u32,
    guid: GUID,
}

impl TrayIdentity {
    fn of(icon: &TrayIcon) -> Self {
        Self { hwnd: icon.hwnd, uid: icon.uid, guid: icon.guid }
    }

    fn index(self, icons: &[TrayIcon]) -> Option<usize> {
        icons.iter().position(|t| Self::of(t) == self && tray_available(t))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum StatusItem {
    Native(Kind),
    Tray(TrayIdentity),
}

fn status_key(kind: Kind) -> Option<&'static str> {
    Some(match kind {
        Kind::Net => "wifi",
        Kind::Spot => "spotlight",
        Kind::Cc => "control-center",
        Kind::Clock => "clock",
        Kind::Desktop => "desktop",
        Kind::Letra => "lyrics",
        Kind::Batt => "battery",
        Kind::Sound => "sound",
        Kind::Bt => "bluetooth",
        Kind::Input => "keyboard",
        Kind::Siri => "siri",
        Kind::Capture => "capture",
        Kind::Caffeine => "caffeine",
        Kind::Stats(tab) => INDICADORES.iter().find(|i| i.3 == tab)?.1,
        _ => return None,
    })
}

fn status_item(b: &BarState, h: &Hit) -> Option<StatusItem> {
    if h.kind == Kind::Tray {
        Some(StatusItem::Tray(*b.tray_ids.get(&(h.index as usize))?))
    } else {
        status_key(h.kind).map(|_| StatusItem::Native(h.kind))
    }
}

fn status_key_for_hit(h: &Hit, tray_keys: &[(String, String)]) -> Option<String> {
    if h.kind == Kind::Tray {
        Some(format!("tray:{}", tray_keys.get(h.index as usize)?.1))
    } else {
        status_key(h.kind).map(str::to_owned)
    }
}

fn status_order() -> Vec<String> {
    shell::setting("barra_ordem_status", "").split('|').filter(|key| !key.is_empty())
        .map(str::to_owned).collect()
}

// Itens sem posição salva conservam seu lugar padrão até o próximo arrasto.
fn status_layout_order(default: &[String], saved: &[String]) -> Vec<String> {
    let mut conhecidos = saved.iter().filter(|key| default.contains(key));
    default.iter().map(|key| {
        if saved.contains(key) {
            conhecidos.next().cloned().unwrap_or_else(|| key.clone())
        } else {
            key.clone()
        }
    }).collect()
}

fn status_right_edge(right: f32, width: f32, gap: Option<(f32, f32)>) -> f32 {
    match gap {
        Some((left, end)) if right > left && right - width < end => left,
        _ => right,
    }
}

fn status_positions(b: &BarState, tray_keys: &[(String, String)], saved: &[String], gap: Option<(f32, f32)>, limite: f32, limite_bandeja: f32) -> HashMap<usize, f32> {
    let mut posicoes = HashMap::new();
    if saved.is_empty() && gap.is_none() {
        return posicoes;
    }
    let mut items: Vec<_> = b.hits.iter().enumerate().filter_map(|(i, h)| {
        status_key_for_hit(h, tray_keys).map(|key| (key, i, h.r))
    }).collect();
    items.sort_by(|a, b| a.2.left.total_cmp(&b.2.left));
    let Some((_, _, first)) = items.first() else { return posicoes };
    let default: Vec<_> = items.iter().map(|(key, _, _)| key.clone()).collect();
    let ordem = status_layout_order(&default, saved);
    if gap.is_some() {
        // Encaixa os itens já reordenados, da direita para a esquerda, sem dividir nenhum item.
        let mut direita = items.last().unwrap().2.right;
        for key in ordem.iter().rev() {
            if let Some((_, index, rect)) = items.iter().find(|(k, _, _)| k == key) {
                let largura = rect.right - rect.left;
                let esquerda = status_right_edge(direita, largura, gap) - largura;
                let min = if b.hits[*index].kind == Kind::Tray { limite.max(limite_bandeja) } else { limite };
                if esquerda >= min {
                    posicoes.insert(*index, esquerda);
                    direita = esquerda;
                }
            }
        }
        return posicoes;
    }
    let mut esquerda = first.left;
    for key in ordem {
        if let Some((_, index, rect)) = items.iter().find(|(k, _, _)| k == &key) {
            posicoes.insert(*index, esquerda);
            esquerda += rect.right - rect.left;
        }
    }
    posicoes
}

fn status_save_order(reordered: &[String]) {
    let mut salvos = status_order();
    for key in reordered {
        if !salvos.contains(key) {
            salvos.push(key.clone());
        }
    }
    let mut ordered = reordered.iter();
    for key in &mut salvos {
        if reordered.contains(key) {
            if let Some(next) = ordered.next() {
                *key = next.clone();
            }
        }
    }
    shell::set_setting("barra_ordem_status", &salvos.join("|"));
}

#[derive(Clone, Copy, PartialEq)]
enum TrayDrop {
    Insert { bar: HWND, item: StatusItem, before: bool },
    Pin(HWND),
    Hide { bar: HWND, button: Kind },
    Drawer,
}

struct TrayPress {
    bar: HWND,
    item: StatusItem,
    start: POINT,
    dragging: bool,
    control: bool,
}

static TRAY_PRESS: Global<Option<TrayPress>> = Global::new(None);
static TRAY_DROP: Global<Option<TrayDrop>> = Global::new(None);
static DRAWER_ROWS: Global<Vec<TrayIcon>> = Global::new(Vec::new());
static TRAY_GHOST: Global<Option<ui::Surface>> = Global::new(None);
#[derive(Clone, Copy)]
enum DragIcon<'a> {
    Tray(&'a TrayIcon),
    Caffeine(bool),
}
#[derive(Clone, Copy, PartialEq)]
enum DragIconImage {
    Tray(HICON),
    Caffeine(bool),
}
static TRAY_GHOST_IMAGE: Global<Option<(u32, DragIconImage, bool, bool)>> = Global::new(None);
const TIMER_TRAY_DRAG: usize = 3;

fn tray_bar_point(bar: HWND, p: POINT) -> Option<Ponto> {
    unsafe {
        let mut r = RECT::default();
        if !IsWindowVisible(bar).as_bool() || GetWindowRect(bar, &mut r).is_err() || !PtInRect(&r, p).as_bool() {
            return None;
        }
        let x = p.x - r.left;
        if bar == s().bar && x >= s().vao_e && x < s().vao_d {
            return None;
        }
        let sc = ui::scale(bar);
        Some(pt(x as f32 / sc, (p.y - r.top) as f32 / sc))
    }
}

fn tray_hit(h: &Hit, p: Ponto) -> bool {
    p.x >= h.r.left && p.x < h.r.right && p.y >= h.r.top && p.y < h.r.bottom
}

fn tray_bar_press(bar: HWND, p: POINT) -> bool {
    tray_bar_point(bar, p).is_some_and(|p| {
        s().state.get(&(bar.0 as isize)).is_some_and(|b| b.hits.iter().any(|h| h.kind == Kind::Tray && tray_hit(h, p)))
    })
}

fn tray_insert_before(b: &BarState, target: &Hit, x: f32, source: Option<StatusItem>) -> bool {
    let mid = (target.r.left + target.r.right) / 2.0;
    if (x - mid).abs() <= 1.0 {
        if let Some(from) = source.and_then(|source| b.hits.iter().find(|h| status_item(b, h) == Some(source))) {
            return from.r.left > target.r.left;
        }
    }
    x < mid
}

fn tray_drop_at(p: POINT, from_drawer: bool, can_hide: bool, source: Option<StatusItem>) -> Option<TrayDrop> {
    if can_hide && ctxmenu::draggable_panel_rect().is_some_and(|r| unsafe { PtInRect(&r, p).as_bool() }) {
        return Some(TrayDrop::Drawer);
    }
    for bar in std::iter::once(s().bar).chain(s().extras.clone()) {
        let Some(p) = tray_bar_point(bar, p) else { continue };
        if island_gap(bar, ui::scale(bar)).is_some_and(|(left, right)| p.x >= left && p.x < right) {
            continue;
        }
        let b = s().state.get(&(bar.0 as isize))?;
        let hit = b.hits.iter().find(|h| tray_hit(h, p));
        if let Some(h) = hit {
            if h.kind == Kind::More {
                return can_hide.then_some(TrayDrop::Hide { bar, button: Kind::More });
            }
            if let Some(item) = status_item(b, h) {
                if Some(item) == source {
                    return None;
                }
                return Some(TrayDrop::Insert { bar, item, before: tray_insert_before(b, h, p.x, source) });
            }
        }
        // A folga de cada lado aceita a inserção nas pontas.
        if hit.is_none() {
            let nearest = b.hits.iter().filter_map(|h| {
                status_item(b, h).map(|item| {
                    let before = p.x < h.r.left;
                    let distance = if before { h.r.left - p.x } else { p.x - h.r.right };
                    (distance, item, before)
                })
            }).min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((distance, item, before)) = nearest {
                if distance <= pad() + 2.0 && Some(item) != source {
                    return Some(TrayDrop::Insert { bar, item, before });
                }
            }
        }
        return from_drawer.then_some(TrayDrop::Pin(bar));
    }
    None
}

fn tray_move_order<T: PartialEq>(ordem: &mut Vec<T>, origem: T, alvo: T, antes: bool) -> bool {
    if origem == alvo {
        return false;
    }
    let Some(alvo_pos) = ordem.iter().position(|i| i == &alvo) else { return false };
    if let Some(origem_pos) = ordem.iter().position(|i| i == &origem) {
        let pos = alvo_pos + usize::from(!antes) - usize::from(origem_pos < alvo_pos);
        if pos == origem_pos {
            return false;
        }
        ordem.remove(origem_pos);
        ordem.insert(pos, origem);
    } else {
        ordem.insert(alvo_pos + usize::from(!antes), origem);
    }
    true
}

#[cfg(test)]
mod tests_tray_drag {
    use super::*;

    #[test]
    fn ordem_insere_dos_dois_lados_e_ignora_o_mesmo_icone() {
        let mut ordem = vec![0, 1, 2, 3];
        assert!(tray_move_order(&mut ordem, 3, 1, true));
        assert_eq!(ordem, [0, 3, 1, 2]);
        assert!(tray_move_order(&mut ordem, 0, 2, false));
        assert_eq!(ordem, [3, 1, 2, 0]);
        assert!(!tray_move_order(&mut ordem, 1, 1, true));
        assert!(!tray_move_order(&mut ordem, 2, 0, true));
    }

    #[test]
    fn ordem_mista_reposiciona_areas_de_larguras_diferentes() {
        let bar = BarState {
            hits: vec![
                Hit { kind: Kind::Cc, index: 0, r: rf(140.0, 0.0, 180.0, 30.0) },
                Hit { kind: Kind::Spot, index: 0, r: rf(110.0, 0.0, 140.0, 30.0) },
                Hit { kind: Kind::Capture, index: 0, r: rf(60.0, 0.0, 110.0, 30.0) },
                Hit { kind: Kind::Tray, index: 0, r: rf(20.0, 0.0, 60.0, 30.0) },
            ],
            ..Default::default()
        };
        let tray = [("app".to_owned(), "app".to_owned())];
        let saved = ["control-center", "capture", "sound", "tray:app"].map(str::to_owned);
        let x = status_positions(&bar, &tray, &saved, None, 0.0, 0.0);
        assert_eq!([x[&0], x[&1], x[&2], x[&3]], [20.0, 110.0, 60.0, 140.0]);
    }

    #[test]
    fn cafeina_reordena_ao_soltar_no_centro_do_item_vizinho() {
        let bar = BarState {
            hits: vec![
                Hit { kind: Kind::Clock, index: 0, r: rf(140.0, 0.0, 180.0, 30.0) },
                Hit { kind: Kind::Caffeine, index: 0, r: rf(110.0, 0.0, 140.0, 30.0) },
                Hit { kind: Kind::Capture, index: 0, r: rf(80.0, 0.0, 110.0, 30.0) },
            ],
            ..Default::default()
        };
        let cafeina = status_item(&bar, &bar.hits[1]);
        assert!(cafeina == Some(StatusItem::Native(Kind::Caffeine)));
        let original = ["capture", "caffeine", "clock"].map(str::to_owned).to_vec();
        let mut ordem = original.clone();
        let antes = tray_insert_before(&bar, &bar.hits[2], 95.0, cafeina);
        assert!(tray_move_order(&mut ordem, "caffeine".into(), "capture".into(), antes));
        let x = status_positions(&bar, &[], &ordem, None, 0.0, 0.0);
        assert_eq!([x[&0], x[&1], x[&2]], [140.0, 80.0, 110.0]);
        ordem = original;
        let antes = tray_insert_before(&bar, &bar.hits[0], 160.0, cafeina);
        assert!(tray_move_order(&mut ordem, "caffeine".into(), "clock".into(), antes));
        let x = status_positions(&bar, &[], &ordem, None, 0.0, 0.0);
        assert_eq!([x[&0], x[&1], x[&2]], [110.0, 150.0, 80.0]);
        let captura = status_item(&bar, &bar.hits[2]);
        assert!(!tray_insert_before(&bar, &bar.hits[1], 125.0, captura));
        assert!(tray_insert_before(&bar, &bar.hits[0], 141.0, cafeina));
        assert!(!tray_insert_before(&bar, &bar.hits[2], 109.0, cafeina));
    }

    #[test]
    fn ilha_desvia_itens_sem_perder_a_ordem_personalizada() {
        let bar = BarState {
            hits: vec![
                Hit { kind: Kind::Cc, index: 0, r: rf(200.0, 0.0, 240.0, 30.0) },
                Hit { kind: Kind::Spot, index: 0, r: rf(170.0, 0.0, 200.0, 30.0) },
                Hit { kind: Kind::Capture, index: 0, r: rf(120.0, 0.0, 170.0, 30.0) },
                Hit { kind: Kind::Tray, index: 0, r: rf(80.0, 0.0, 120.0, 30.0) },
            ],
            ..Default::default()
        };
        let tray = [("app".to_owned(), "app".to_owned())];
        let saved = ["control-center", "capture", "tray:app"].map(str::to_owned);
        let gap = Some((155.0, 185.0));
        let x = status_positions(&bar, &tray, &saved, gap, 25.0, 70.0);
        assert_eq!([x[&0], x[&1], x[&2], x[&3]], [35.0, 125.0, 75.0, 200.0]);
        let x = status_positions(&bar, &tray, &saved, gap, 75.0, 75.0);
        assert_eq!([x[&1], x[&2], x[&3]], [125.0, 75.0, 200.0]);
        assert!(!x.contains_key(&0));
        let x = status_positions(&bar, &tray, &[], gap, 25.0, 100.0);
        assert!(!x.contains_key(&3));
        assert_eq!(status_right_edge(190.0, 26.0, gap), 155.0);
    }

    #[test]
    fn ilha_reserva_espaco_so_na_barra_que_intercepta_em_pixels_de_tela() {
        let bar = RECT { left: -1200, top: -60, right: 0, bottom: -15 };
        let island = RECT { left: -750, top: -58, right: -450, bottom: 60 };
        assert_eq!(island_gap_on(bar, island, 1.5), Some((294.0, 506.0)));
        let lower = RECT { top: 100, bottom: 145, ..bar };
        let other = RECT { left: 0, right: 1200, ..bar };
        assert_eq!(island_gap_on(lower, island, 1.5), None);
        assert_eq!(island_gap_on(other, island, 1.5), None);
    }

    #[test]
    #[ignore = "fixture isolada cria janelas Win32 fora da área de trabalho"]
    fn bandeja_soltar_move_fixa_e_oculta_em_duas_barras() {
        shell::set_foto();
        shell::settings_foto(&[("barra_icones", ""), ("barra_icones_todos", "1"), ("barra_icones_ocultos", ""), ("barra_icones_ordem", ""), ("barra_ordem_status", "")]);
        unsafe {
            let criar = |x| CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("STATIC"), w!(""),
                WS_POPUP | WS_VISIBLE, x, -800, 360, 48, None, None, None, None,
            ).unwrap();
            let esquerda = criar(-1800);
            let direita = criar(-1200);
            let handle = LoadIconW(None, IDI_APPLICATION).unwrap();
            let icons: Vec<_> = (0..3).map(|i| TrayIcon {
                hwnd: esquerda, uid: i, guid: GUID::from_u128(10 + i as u128),
                icon: handle, tip: format!("Fixture {i}"), ..Default::default()
            }).collect();
            s().bar = esquerda;
            s().extras = vec![direita];
            for bar in [esquerda, direita] {
                let mut b = BarState::default();
                b.hits.push(Hit { kind: Kind::Tray, index: 0, r: rf(72.0, 0.0, 112.0, 24.0) });
                b.tray_ids.insert(0, TrayIdentity::of(&icons[0]));
                b.hits.push(Hit { kind: Kind::More, index: 0, r: rf(33.0, 0.0, 70.0, 24.0) });
                s().state.insert(bar.0 as isize, b);
            }
            let pt_barra = |bar, x: f32, y: f32| {
                let dpi = ui::scale(bar);
                let mut r = RECT::default();
                GetWindowRect(bar, &mut r).unwrap();
                POINT { x: r.left + (x * dpi).round() as i32, y: r.top + (y * dpi).round() as i32 }
            };
            let gaveta = pt_barra(esquerda, 45.0, 10.0);
            assert!(tray_drop_at(gaveta, false, false, None).is_none());
            let ocultar = tray_drop_at(gaveta, false, true, None).unwrap();
            assert!(matches!(ocultar, TrayDrop::Hide { bar, button: Kind::More } if bar == esquerda));
            let item = StatusItem::Tray(TrayIdentity::of(&icons[1]));
            tray_apply_drop(&icons, item, ocultar, false);
            assert!(!is_shown(&icons[1]));
            assert!(tray_drop_at(pt_barra(direita, 80.0, 60.0), true, false, None).is_none());
            let inserir = tray_drop_at(pt_barra(direita, 80.0, 10.0), true, false, None).unwrap();
            assert!(matches!(inserir, TrayDrop::Insert { bar, before: true, .. } if bar == direita));
            tray_apply_drop(&icons, item, inserir, true);
            assert!(is_shown(&icons[1]));
            let keys = crate::barraicones::order_keys(&icons);
            let keys: Vec<_> = keys.iter().map(|(_, key)| format!("tray:{key}")).collect();
            assert_eq!(status_order(), [keys[1].clone(), keys[0].clone()]);
            let mover = tray_drop_at(pt_barra(direita, 104.0, 10.0), false, false, Some(item)).unwrap();
            tray_apply_drop(&icons, item, mover, false);
            assert_eq!(status_order(), [keys[0].clone(), keys[1].clone()]);
            assert!(ui::init());
            tray_show_ghost(DragIcon::Tray(&icons[1]), gaveta, true);
            let ghost = TRAY_GHOST.get().as_ref().unwrap().hwnd;
            assert!(IsWindowVisible(ghost).as_bool());
            assert_ne!(GetWindowLongW(ghost, GWL_EXSTYLE) & WS_EX_TRANSPARENT.0 as i32, 0);
            let mut origem = RECT::default();
            GetWindowRect(ghost, &mut origem).unwrap();
            let deslocado = POINT { x: gaveta.x + 35, y: gaveta.y + 22 };
            tray_show_ghost(DragIcon::Tray(&icons[1]), deslocado, true);
            let mut destino = RECT::default();
            GetWindowRect(ghost, &mut destino).unwrap();
            assert_eq!(destino.left - origem.left, 35);
            assert_eq!(destino.top - origem.top, 22);
            let _ = ShowWindow(ghost, SW_HIDE);
            assert!(!IsWindowVisible(ghost).as_bool());
            ui::free(&mut TRAY_GHOST.get().take().unwrap());
            DestroyWindow(ghost).unwrap();
            s().state.clear();
            s().extras.clear();
            s().bar = HWND::default();
            DestroyWindow(direita).unwrap();
            DestroyWindow(esquerda).unwrap();
        }
    }
}

fn tray_apply_drop(icons: &[TrayIcon], item: StatusItem, target: TrayDrop, from_drawer: bool) {
    let icon = match item {
        StatusItem::Tray(id) => {
            let Some(index) = id.index(icons) else { return };
            Some(&icons[index])
        }
        StatusItem::Native(_) => None,
    };
    match target {
        TrayDrop::Drawer | TrayDrop::Hide { .. } => {
            if let Some(icon) = icon {
                set_shown(icon, false);
                if ctxmenu::draggable_panel_rect().is_some() {
                    ctxmenu::close();
                }
            }
        }
        TrayDrop::Pin(_) => {
            if let Some(icon) = icon.filter(|icon| !is_shown(icon)) {
                set_shown(icon, true);
            }
        }
        TrayDrop::Insert { bar, item: dest, before } => {
            let chaves = crate::barraicones::order_keys(icons);
            let key = |item: StatusItem| match item {
                StatusItem::Native(kind) => status_key(kind).map(str::to_owned),
                StatusItem::Tray(id) => id.index(icons).map(|index| format!("tray:{}", chaves[index].1)),
            };
            let (Some(source), Some(dest)) = (key(item), key(dest)) else { return };
            let Some(b) = s().state.get(&(bar.0 as isize)) else { return };
            // Índices da bandeja podem mudar entre a pintura e o release.
            let mut visiveis: Vec<_> = b.hits.iter().filter_map(|h| {
                key(status_item(b, h)?).map(|key| (h.r.left, key))
            }).collect();
            visiveis.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut ordem: Vec<_> = visiveis.into_iter().map(|(_, key)| key).collect();
            if from_drawer {
                if let Some(icon) = icon.filter(|icon| !is_shown(icon)) {
                    set_shown(icon, true);
                }
            }
            if tray_move_order(&mut ordem, source, dest, before) {
                status_save_order(&ordem);
            }
        }
    }
}

unsafe fn tray_show_ghost(icon: DragIcon<'_>, p: POINT, valid: bool) {
    let ghost = TRAY_GHOST.get();
    if ghost.is_none() {
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            w!("STATIC"), w!(""), WS_POPUP, 0, 0, 1, 1, None, None, shell::inst(), None,
        ) else { return };
        apps::ours().push(hwnd);
        *ghost = Some(ui::Surface { hwnd, ..Default::default() });
    }
    let ghost = ghost.as_mut().unwrap();
    let monitor = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
    let (mut dpi_x, mut dpi_y) = (96, 96);
    let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
    let sc = dpi_x as f32 / 96.0;
    let tam = (30.0 * sc).round() as i32;
    let dark = ui::dark();
    let pos = POINT { x: p.x + (9.0 * sc).round() as i32, y: p.y + (7.0 * sc).round() as i32 };
    let imagem = (dpi_x, match icon {
        DragIcon::Tray(icon) => DragIconImage::Tray(icon.icon),
        DragIcon::Caffeine(active) => DragIconImage::Caffeine(active),
    }, dark, valid);
    if *TRAY_GHOST_IMAGE.get() == Some(imagem) {
        let _ = SetWindowPos(ghost.hwnd, HWND_TOPMOST, pos.x, pos.y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        return;
    }
    if let Some(rt) = ui::begin(ghost, tam, tam, sc) {
        let cor = if valid { col(0.10, 0.41, 0.81, 0.94) }
            else if dark { col(0.20, 0.20, 0.23, 0.92) }
            else { col(0.95, 0.95, 0.97, 0.92) };
        if let Ok(brush) = rt.CreateSolidColorBrush(&cor, None) {
            rt.FillRoundedRectangle(&comum::rr(rf(0.5, 0.5, 29.5, 29.5), 7.0, 7.0), &brush);
        }
        match icon {
            DragIcon::Tray(icon) => {
                let px = (18.0 * sc).round() as u32;
                let pixels = crate::barraicones::resolve(icon, px, dark || valid, false);
                if let Some(bmp) = ui::bitmap(&rt, px, px, &pixels) {
                    rt.DrawBitmap(&bmp, Some(&rf(6.0, 6.0, 24.0, 24.0)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                }
            }
            DragIcon::Caffeine(active) => {
                let ink = if dark || valid { col(1.0, 1.0, 1.0, 1.0) } else { col(0.13, 0.13, 0.15, 1.0) };
                if let Ok(brush) = rt.CreateSolidColorBrush(&ink, None) {
                    caffeine_menu::draw(&rt, &brush, 15.0, 15.0, active);
                }
            }
        }
        ui::end(ghost, true, pos);
        *TRAY_GHOST_IMAGE.get() = Some(imagem);
        if !IsWindowVisible(ghost.hwnd).as_bool() {
            let _ = SetWindowPos(ghost.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }
}

fn tray_update_drag(icon: Option<DragIcon<'_>>, p: POINT, from_drawer: bool, can_hide: bool, source: Option<StatusItem>) {
    let alvo = tray_drop_at(p, from_drawer, can_hide, source);
    if *TRAY_DROP.get() != alvo {
        *TRAY_DROP.get() = alvo;
        ctxmenu::highlight_draggable_panel(alvo == Some(TrayDrop::Drawer));
        render_all();
    }
    unsafe {
        if let Some(icon) = icon {
            tray_show_ghost(icon, p, alvo.is_some());
        }
        SetCursor(LoadCursorW(None, if alvo.is_some() { IDC_SIZEALL } else { IDC_NO }).unwrap_or_default());
    }
}

fn tray_clear_drag() {
    if let Some(ghost) = TRAY_GHOST.get() {
        unsafe { let _ = ShowWindow(ghost.hwnd, SW_HIDE); }
    }
    TRAY_GHOST_IMAGE.get().take();
    TRAY_DROP.get().take();
    ctxmenu::highlight_draggable_panel(false);
    render_all();
}

fn tray_drawer_move(id: i32, p: POINT) {
    if let Some(original) = DRAWER_ROWS.get().get((id - 1) as usize).cloned() {
        let icons = tray::icons();
        if let Some(i) = tray_current_row(&original, &icons) {
            tray_update_drag(Some(DragIcon::Tray(&icons[i])), p, true, false, None);
        }
    }
}

unsafe fn tray_press_start(bar: HWND, p: Ponto, mut start: POINT) -> bool {
    let b = bs();
    let Some(item) = b.hits.iter().find(|h| tray_hit(h, p)).and_then(|h| status_item(b, h)) else { return false };
    let _ = ClientToScreen(bar, &mut start);
    *TRAY_PRESS.get() = Some(TrayPress { bar, item, start, dragging: false, control: GetAsyncKeyState(VK_CONTROL.0 as i32) < 0 });
    SetCapture(bar);
    SetTimer(bar, TIMER_TRAY_DRAG, 30, None);
    true
}

unsafe fn tray_press_move(bar: HWND, p: POINT) {
    let Some(press) = TRAY_PRESS.get().as_mut().filter(|press| press.bar == bar) else { return };
    let dpi = GetDpiForWindow(bar).max(96);
    let novo = !press.dragging && (
        (p.x - press.start.x).abs() >= GetSystemMetricsForDpi(SM_CXDRAG, dpi).max(1)
        || (p.y - press.start.y).abs() >= GetSystemMetricsForDpi(SM_CYDRAG, dpi).max(1)
    );
    if novo {
        press.dragging = true;
    }
    if press.dragging {
        let item = press.item;
        let control = press.control;
        if novo {
            render_all();
        }
        match item {
            StatusItem::Tray(id) => {
                let icons = tray::icons();
                if let Some(i) = id.index(&icons) {
                    tray_update_drag(Some(DragIcon::Tray(&icons[i])), p, false, !control, Some(item));
                } else {
                    tray_press_finish(bar, None);
                }
            }
            StatusItem::Native(Kind::Caffeine) => {
                let active = crate::keepawake::status().is_some();
                tray_update_drag(Some(DragIcon::Caffeine(active)), p, false, false, Some(item));
            }
            StatusItem::Native(_) => tray_update_drag(None, p, false, false, Some(item)),
        }
    }
}

unsafe fn tray_press_finish(bar: HWND, soltar: Option<POINT>) {
    let press = TRAY_PRESS.get();
    if !press.as_ref().is_some_and(|press| press.bar == bar) {
        return;
    }
    let press = press.take().unwrap();
    let _ = KillTimer(bar, TIMER_TRAY_DRAG);
    if GetCapture() == bar {
        let _ = ReleaseCapture();
    }
    if press.dragging {
        let can_hide = matches!(press.item, StatusItem::Tray(_)) && !press.control;
        if let Some(alvo) = soltar.and_then(|p| tray_drop_at(p, false, can_hide, Some(press.item))) {
            tray_apply_drop(&tray::icons(), press.item, alvo, false);
        }
        tray_clear_drag();
    } else if let Some(local) = soltar.and_then(|p| tray_bar_point(bar, p)) {
        if press.control && matches!(press.item, StatusItem::Tray(_)) {
            return;
        }
        let mesmo = s().state.get(&(bar.0 as isize)).is_some_and(|b| {
            b.hits.iter().any(|h| status_item(b, h) == Some(press.item) && tray_hit(h, local))
        });
        if mesmo {
            if ctxmenu::draggable_panel_rect().is_some() {
                ctxmenu::close();
            }
            let keep = s().cur;
            s().cur = bar;
            click(local, false);
            s().cur = keep;
        }
    }
}

fn open_tray_drawer(hit: i32) {
    use ctxmenu::PointerSelection::{Activate, Context, Drop};
    let b = bs();
    let displayed: Vec<_> = b.hits.iter().filter(|h| h.kind == Kind::Tray)
        .filter_map(|h| b.tray_ids.get(&(h.index as usize)).copied()).collect();
    let rows: Vec<TrayIcon> = tray::icons().into_iter()
        .filter(|t| !displayed.contains(&TrayIdentity::of(t)) && tray_available(t)).collect();
    if rows.is_empty() {
        return;
    }
    let items: Vec<_> = rows.iter().enumerate().map(|(i, t)| tray_menu_item(t, i as i32 + 1)).collect();
    *DRAWER_ROWS.get() = rows.clone();
    let selection = with_menu_at(hit, |owner, p| ctxmenu::show_draggable_items(
        owner, p, &items, ctxmenu::DrawerDrag { moved: tray_drawer_move, keep_open_on_press: tray_bar_press },
    ));
    DRAWER_ROWS.get().clear();
    let press_bar = TRAY_PRESS.get().as_ref().map(|press| press.bar);
    if let Some(bar) = press_bar {
        unsafe { tray_press_finish(bar, None); }
    }
    tray_clear_drag();
    let Some(selection) = selection else { return };
    let id = match selection {
        Activate(id, _) | Context(id, _) | Drop(id, _) => id,
    };
    let icons = tray::icons();
    let Some(index) = rows.get((id - 1) as usize).and_then(|row| tray_current_row(row, &icons)) else { return };
    match selection {
        Activate(_, p) => tray::click(index, WM_LBUTTONUP, p),
        Context(_, p) => tray::click(index, WM_RBUTTONUP, p),
        Drop(_, p) => {
            if let Some(alvo) = tray_drop_at(p, true, false, None) {
                tray_apply_drop(&icons, StatusItem::Tray(TrayIdentity::of(&icons[index])), alvo, true);
                render_all();
            }
        }
    }
}
fn gravacao_ativa() -> bool {
    recording_status().0 & 1 != 0
        || find_window("WacOSIndicadorGravacao").is_some_and(|wnd| unsafe { IsWindowVisible(wnd).as_bool() })
}

static GRAVACAO: Global<(usize, usize, u32)> = Global::new((0, 0, 0));

fn recording_status() -> (usize, usize) {
    let (flags, seconds, last) = *GRAVACAO.get();
    if unsafe { GetTickCount() }.wrapping_sub(last) <= 5_000 {
        (flags, seconds)
    } else {
        (0, 0)
    }
}

pub fn capture_status(flags: usize, duration: isize) {
    let before = recording_status();
    let suppressed = capture_presentation();
    let next = (flags & 7, duration.max(0) as usize);
    *GRAVACAO.get() = (next.0, next.1, unsafe { GetTickCount() });
    if !suppressed && capture_presentation() {
        crate::notificacoes::silence_banners();
    }
    if next != before {
        render_all();
    }
}

pub fn capture_presentation() -> bool {
    recording_status().0 & 5 == 5
}

#[path = "capture_popup.rs"]
mod capture_popup;

fn menu_captura(hit: i32) {
    static VIDEO: Global<bool> = Global::new(false);
    if !gravacao_ativa() {
        let bar = cur();
        let scale = ui::scale(bar);
        let item = bs().hits[hit as usize].r;
        let above = bar == s().bar && embaixo();
        let mut rect = RECT::default();
        unsafe { let _ = GetWindowRect(bar, &mut rect); }
        let anchor = POINT {
            x: rect.left + ((item.left + item.right) * scale / 2.0).round() as i32,
            y: if above { rect.top } else { rect.bottom },
        };
        let op = with_menu_at(hit, |owner, _| {
            // The common menu marks its next opening as upward when the bar is at the bottom.
            if above { ctxmenu::clear_above_next(); }
            capture_popup::show(owner, anchor, scale, above, VIDEO.get())
        });
        if op != -1 {
            executar_captura(op);
            return;
        }
    }
    menu_captura_avancada(hit);
}

fn menu_captura_avancada(hit: i32) {
    let gravando = gravacao_ativa();
    let pasta = |nome, id, padrao| {
        it(&tr(nome), 0).sub(vec![
            it(&tr("Abrir pasta de destino"), id),
            it(&tr("Alterar pasta de destino…"), id + 1),
            it(&tr("Restaurar pasta padrão"), id + 2).disabled(padrao),
        ])
    };
    let mut itens = Vec::new();
    if gravando {
        if recording_status().0 & 1 != 0 {
            if recording_status().0 & 2 != 0 {
                itens.push(it(&tr("Retomar gravação"), 9));
            } else {
                itens.push(it(&tr("Pausar gravação"), 13));
            }
        }
        itens.extend([it(&tr("Parar gravação"), 6), sep()]);
    }
    itens.extend([
        it(&tr("Capturar a tela inteira"), 1),
        it(&tr("Capturar uma janela"), 2),
        it(&tr("Capturar uma região"), 3),
        sep(),
        it(&tr("Gravar a tela inteira"), 4).disabled(gravando),
        it(&tr("Gravar uma janela"), 14).disabled(gravando),
        it(&tr("Gravar uma região"), 5).disabled(gravando),
        sep(),
        it(&tr("Controles de captura…"), 37).disabled(gravando),
        it(&tr("Outras capturas"), 0).sub(vec![
            it(&tr("Captura com rolagem vertical"), 30),
            it(&tr("Captura com rolagem horizontal"), 31),
            it(&tr("Extrair texto de uma região"), 32),
            it(&tr("Ler código QR de uma região"), 33),
        ]),
        it(&tr("Histórico de capturas"), 7),
        it(&tr("Restaurar última miniatura"), 34),
        it(&tr("Imagens fixadas"), 0).sub(vec![
            it(&tr("Desbloquear imagens fixadas"), 35),
            it(&tr("Fechar imagens fixadas"), 36),
        ]),
        it(&tr("Atalhos de captura…"), 8),
        pasta("Pasta das capturas de imagem", 10, capture_destination::png_destination().0 == 3),
        pasta("Pasta das gravações de vídeo", 20, shell::setting(capture_destination::VIDEO_FOLDER_SETTING, "").is_empty()),
    ]);
    executar_captura(show_at(hit, &itens));
}

fn executar_captura(op: i32) {
    let comando = match op {
        1 => "--tela --pasta-capturas",
        2 => "--janela --pasta-capturas",
        3 => "--regiao --pasta-capturas",
        4 => "--gravar-tela",
        5 => "--gravar-regiao",
        6 => "--parar-gravacao",
        7 => "--historico",
        8 => "--raccourcis",
        9 => "--retomar-gravacao",
        13 => "--pause-gravacao",
        14 => "--gravar-janela",
        30 => "--scroll-vertical",
        31 => "--scroll-horizontal",
        32 => "--extract-text",
        33 => "--scan-qr",
        34 => "--restore-thumbnail",
        35 => "--unlock-pins",
        36 => "--close-pins",
        37 => "--barra",
        10..=12 | 20..=22 => {
            let tipo = if op < 20 { CaptureKind::Screenshot } else { CaptureKind::Recording };
            if let Err(erro) = pasta_captura(tipo, op % 10) {
                let exe = std::path::PathBuf::from(shell::dir()).join(nomes::EXE_SCREENSHOT);
                alertas::informar(&tr("Não foi possível acessar a pasta de destino."), &erro.to_string(), &exe.to_string_lossy());
            }
            return;
        }
        _ => return,
    };
    abrir_captura(comando);
}

fn abrir_captura(comando: &str) {
    let exe = std::path::PathBuf::from(shell::dir()).join(nomes::EXE_SCREENSHOT);
    shell::abrir_simples(&exe.to_string_lossy(), comando);
}

fn pasta_captura(tipo: CaptureKind, op: i32) -> std::io::Result<()> {
    match op {
        0 => {
            let pasta = capture_destination::capture_folder(tipo)?;
            open(&pasta.to_string_lossy(), "");
        }
        1 => {
            let atual = capture_destination::capture_folder(tipo).ok();
            if let Some(pasta) = capture_destination::pick_folder(cur(), atual.as_deref()) {
                capture_destination::validate_folder(&pasta)?;
                match tipo {
                    CaptureKind::Screenshot => capture_destination::set_png_destination(4, Some(&pasta))?,
                    CaptureKind::Recording => {
                        let valor = pasta.to_str().ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
                        shell::set_setting(capture_destination::VIDEO_FOLDER_SETTING, valor);
                        shell::espera_ajustes();
                    }
                }
            }
        }
        2 => match tipo {
            CaptureKind::Screenshot => capture_destination::set_png_destination(3, None)?,
            CaptureKind::Recording => {
                shell::set_setting(capture_destination::VIDEO_FOLDER_SETTING, "");
                shell::espera_ajustes();
            }
        }
        _ => {}
    }
    Ok(())
}

fn submenu_linha_indicador(
    aba: MonitorTab,
    layout: LayoutIndicador,
    superior: bool,
    escolhidas: &[&str],
) -> Item {
    let (base, titulo) = if superior { (10, "Linha superior") } else { (20, "Linha inferior") };
    it(&tr(titulo), 0).sub(opcoes_linha(aba).iter().enumerate()
        .filter_map(|(i, (valor, rotulo))| {
            if layout.grade() && *valor == "nome" {
                return None;
            }
            let (rotulo, marcada) = if *valor == "nenhum" {
                ("Limpar linha", escolhidas.is_empty())
            } else {
                (*rotulo, escolhidas.contains(valor))
            };
            let cheia = layout.grade() && escolhidas.len() >= 2 && !marcada && *valor != "nenhum";
            Some(it(&tr(rotulo), base + i as i32).checked(marcada).disabled(cheia))
        })
        .collect())
}

fn menu_indicador(hit: i32, aba: MonitorTab) {
    let chave = chave_indicador(aba);
    let modo = ModoIndicador::ler(chave);
    let layout = LayoutIndicador::ler(chave);
    let mut itens: Vec<_> = ModoIndicador::OPCOES.iter().enumerate()
        .map(|(i, (opcao, _, rotulo))| it(&tr(rotulo), i as i32 + 1).checked(modo == *opcao))
        .collect();
    let clique_chave = format!("{chave}_clique");
    let abre_monitor = shell::setting(&clique_chave, "painel") == "monitor";
    itens.extend([
        sep(),
        it(&tr("Disposição"), 0).sub(LayoutIndicador::OPCOES.iter().enumerate()
            .map(|(i, (opcao, _, rotulo))| it(&tr(rotulo), 33 + i as i32).checked(layout == *opcao))
            .collect()),
        submenu_linha_indicador(aba, layout, true, &linhas_indicador(chave, aba, true)),
        submenu_linha_indicador(aba, layout, false, &linhas_indicador(chave, aba, false)),
        it(&tr("Ao clicar"), 0).sub(vec![
            it(&tr("Mostrar detalhes"), 30).checked(!abre_monitor),
            it(&tr("Abrir Monitor de Atividade"), 31).checked(abre_monitor),
        ]),
        sep(),
        it(&tr("Abrir Monitor de Atividade"), 32),
    ]);
    let escolhido = show_at(hit, &itens);
    s().closed_hit = None;
    match escolhido {
        1..=3 => {
            shell::set_setting(&format!("{chave}_modo"), ModoIndicador::OPCOES[(escolhido - 1) as usize].1);
            pede_status();
        }
        10..=29 => {
            let superior = escolhido < 20;
            let base = if superior { 10 } else { 20 };
            if let Some((valor, _)) = opcoes_linha(aba).get((escolhido - base) as usize) {
                toggle_linha_indicador(aba, superior, valor);
            }
        }
        30 => shell::set_setting(&clique_chave, "painel"),
        31 => shell::set_setting(&clique_chave, "monitor"),
        32 => shell::open_monitor_tab(aba),
        33..=35 => set_layout_indicador(aba, LayoutIndicador::OPCOES[(escolhido - 33) as usize].0),
        _ => return,
    }
    render_if_changed();
}

fn click(p: Ponto, right: bool) {
    let achado = bs().hits.iter().position(|h| p.x >= h.r.left && p.x < h.r.right);
    // PR #552 (Enesuygurs): clicar na barra fecha os painéis abertos pelos outros botões (Som, Central de Controle,
    // Notificações): a barra não ativa, então eles não percebiam o clique. O botão do próprio painel continua alternando
    let selecionado = achado.map(|i| bs().hits[i]);
    let tipo = selecionado.map(|h| h.kind);
    let tray_id = selecionado.filter(|h| h.kind == Kind::Tray)
        .and_then(|h| bs().tray_ids.get(&(h.index as usize)).copied());
    if tipo != Some(Kind::Sound) && som::is_open() {
        som::toggle(RECT::default());
    }
    if !(tipo == Some(Kind::Cc) && !right) && central::is_open() {
        central::toggle();
    }
    if !(tipo == Some(Kind::Clock) && !right) && notificacoes::is_open() {
        notificacoes::toggle();
    }
    if !matches!(tipo, Some(Kind::Stats(_))) || right {
        medidores_painel::fechar();
    }
    let Some(hit) = achado else { return };
    let hit = hit as i32;
    let closed = s().closed_hit.take();
    if !right && !matches!(tipo, Some(Kind::Tray | Kind::Caffeine))
        && selecionado.is_some_and(|h| closed == Some((cur(), h.kind, h.index)))
        && unsafe { GetTickCount() }.wrapping_sub(s().closed_hit_at) < 400 {
        return;
    }
    let h = selecionado.unwrap();
    let sc = ui::scale(cur());
    let mut wr = RECT::default();
    unsafe {
        let _ = GetWindowRect(cur(), &mut wr);
    }
    let spt = POINT { x: wr.left + ((h.r.left + h.r.right) / 2.0 * sc).round() as i32, y: wr.bottom };
    match h.kind {
        Kind::Logo => {
            let id = show_at(hit, &logo_menu());
            if (4000..4010).contains(&id) {
                if let Some(f) = recentes().get((id - 4000) as usize) {
                    open(f, "");
                }
            } else if id != 0 {
                run(id, active_app());
            }
        }
        Kind::App => {
            let items = app_menu(active_app().as_deref());
            let id = show_at(hit, &items);
            if id != 0 {
                run(id, active_app());
            }
        }
        Kind::Menu => unsafe {
            let hm = s().hmenu;
            if !hm.0.is_null() && IsMenu(hm).as_bool() {
                let sub = GetSubMenu(hm, h.index);
                if sub.0.is_null() {
                    return;
                }
                // a leitura vai para uma thread (issue #115); o resultado volta pela WM_BARMENU
                if LENDO_MENU.swap(true, Ordering::SeqCst) {
                    return; // já lendo outro menu
                }
                let (target, bar, top, sub_, idx) = (s().fg.0 as isize, cur().0 as isize, hm.0 as isize, sub.0 as isize, h.index);
                std::thread::spawn(move || {
                    let (target, sub) = (HWND(target as *mut _), HMENU(sub_ as *mut _));
                    let mut r = 0usize;
                    SendMessageTimeoutW(target, WM_INITMENU, WPARAM(top as usize), LPARAM(0), SMTO_ABORTIFHUNG, 200, Some(&mut r));
                    SendMessageTimeoutW(target, WM_INITMENUPOPUP, WPARAM(sub_ as usize), LPARAM(idx as isize), SMTO_ABORTIFHUNG, 200, Some(&mut r));
                    ITENS_DO_APP.lock().unwrap_or_else(|e| e.into_inner()).clear(); // um menu aberto por vez
                    let items = if IsMenu(sub).as_bool() { from_hmenu(sub, 0, target, GetTickCount().wrapping_add(3000)) } else { Vec::new() };
                    let lido = Box::into_raw(Box::new(MenuLido { items, index: idx, target: target.0 as isize }));
                    if PostMessageW(HWND(bar as *mut _), WM_BARMENU, WPARAM(0), LPARAM(lido as isize)).is_err() {
                        drop(Box::from_raw(lido)); // a barra já morreu
                        LENDO_MENU.store(false, Ordering::SeqCst);
                    }
                });
            } else {
                let t = s().titles.get(h.index as usize).cloned().unwrap_or_default();
                let items = generic_menu(&t, active_app().as_deref());
                let id = show_at(hit, &items);
                if id != 0 {
                    run(id, active_app());
                }
            }
        },
        Kind::Tray => {
            let icons = tray::icons();
            if let Some(i) = tray_id.and_then(|id| id.index(&icons)) {
                let click_point = POINT {
                    x: wr.left + (p.x * sc).round() as i32,
                    y: wr.top + (p.y * sc).round() as i32,
                };
                tray::click(i, if right { WM_RBUTTONUP } else { WM_LBUTTONUP }, click_point);
            }
        }
        Kind::More if right => open_tray_drawer(hit),
        Kind::Cc | Kind::More if h.kind == Kind::More || right => {
            // lista dos ícones guardados: abrir, menu do app, mostrar na barra (botão direito da Central também)
            let icons = tray::icons();
            let mut items = Vec::new();
            // PR #517 (Enesuygurs): os ícones já desenhados na barra vão para um submenu "Barra de Menus", para não
            // aparecerem duas vezes na lista (a gaveta mostra primeiro os que não couberam)
            let na_barra: Vec<i32> = bs().hits.iter().filter(|x| x.kind == Kind::Tray).map(|x| x.index).collect();
            let mut da_barra = Vec::new();
            for (i, t) in icons.iter().enumerate() {
                if !tray_available(t) {
                    continue;
                }
                let mut item = tray_menu_item(t, 0);
                let i = i as i32;
                // PR #358: também o ícone estilizado, um ícone próprio e voltar ao padrão
                let (embutido, estilizado, restaurar) = crate::barraicones::menu_flags(t);
                item.sub = vec![it(&tr("Abrir"), 1000 + i * 8), it(&tr("Menu do App"), 1001 + i * 8), sep(), it(&tr("Mostrar na barra de menus"), 1002 + i * 8).checked(is_shown(t)), sep()];
                if embutido {
                    item.sub.push(it(&tr("Usar Ícone Estilizado"), 1003 + i * 8).checked(estilizado));
                }
                item.sub.push(it(&tr("Alterar Ícone…"), 1004 + i * 8));
                item.sub.push(it(&tr("Restaurar Ícone Padrão"), 1005 + i * 8).disabled(!restaurar));
                // issue #447: fechar o app de segundo plano direto daqui (antes só pelo "Menu do App", achando o Sair dele)
                item.sub.push(sep());
                item.sub.push(it(&tr("Encerrar"), 1006 + i * 8));
                if na_barra.contains(&i) {
                    da_barra.push(item);
                } else {
                    items.push(item);
                }
            }
            if !da_barra.is_empty() {
                if !items.is_empty() {
                    items.push(sep());
                }
                let mut barra = it(&tr("Barra de Menus"), 0);
                barra.sub = da_barra;
                items.push(barra);
            }
            let id = show_at(hit, &items);
            if id >= 1000 {
                let (i, op) = (((id - 1000) / 8) as usize, (id - 1000) % 8);
                let current = tray::icons();
                if let Some(i) = icons.get(i).and_then(|t| tray_current_row(t, &current)) {
                    let t = &current[i];
                    match op {
                        2 => set_shown(t, !is_shown(t)),
                        3 => crate::barraicones::toggle_stylized(t),
                        4 => {
                            let mut name = tray_key(t);
                            if name.is_empty() {
                                name = tr("(sem nome)");
                            }
                            crate::barraicones::choose(&name, &crate::barraicones::file_key(t));
                        }
                        5 => crate::barraicones::restore(t),
                        6 => encerra_bandeja(t),
                        _ => tray::click(i, if op == 1 { WM_RBUTTONUP } else { WM_LBUTTONUP }, spt),
                    }
                }
            }
        }
        Kind::Cc => central::toggle(),
        Kind::Spot => spotlight::toggle(),
        Kind::Siri => siri::abrir(false),
        Kind::Capture => menu_captura(hit),
        Kind::Caffeine if right => caffeine_menu::menu(hit),
        Kind::Caffeine => caffeine_menu::toggle(),
        Kind::Stats(aba) => {
            if right {
                menu_indicador(hit, aba);
            } else if shell::setting(&format!("{}_clique", chave_indicador(aba)), "painel") == "monitor" {
                medidores_painel::fechar();
                shell::open_monitor_tab(aba);
            } else {
                let ancora = RECT {
                    left: wr.left + (h.r.left * sc).round() as i32,
                    top: wr.top,
                    right: wr.left + (h.r.right * sc).round() as i32,
                    bottom: wr.bottom,
                };
                let detalhes = s().st.detalhes.clone();
                medidores_painel::abrir(cur(), ancora, aba, cur() == s().bar && embaixo(), &detalhes);
                pede_status();
            }
            render_if_changed();
        }
        Kind::Net => {
            let st = s().st.clone();
            let ssid = if st.ssid.is_empty() { tr("Conectado") } else { st.ssid };
            // o ícone aparece também sem conexão nenhuma: aí o menu diz que o Wi-Fi não está conectado (PR #458)
            let t = if st.wifi_on { format!("Wi-Fi: {ssid}") } else if st.wired { "Ethernet".into() } else { tr("Wi-Fi: Não conectado") };
            if show_at(hit, &[it(&t, 0).disabled(true), sep(), it(&tr("Ajustes de Rede…"), 1)]) != 0 {
                open("ms-settings:network", "");
            }
        }
        Kind::Sound => {
            let ir = RECT { left: wr.left + (h.r.left * sc).round() as i32, top: wr.top, right: wr.left + (h.r.right * sc).round() as i32, bottom: wr.bottom };
            som::toggle(ir);
        }
        Kind::Bt => {
            // PR #178: os dispositivos com bateria, para escolher quais aparecem na barra
            central::refresh_bluetooth_batteries();
            let devices = central::bluetooth_batteries();
            let mut escolhidos = shell::setting("barra_baterias_bt", "");
            let mut items = vec![it(&tr("Bluetooth"), 0).disabled(true)];
            if !devices.is_empty() {
                items.push(sep());
                items.push(it(&tr("Mostrar na barra de menus"), 0).disabled(true));
                for (i, d) in devices.iter().enumerate() {
                    let chave = format!("|{}|", d.address);
                    items.push(it(&format!("{} {}%", d.name, d.battery), i as i32 + 3).checked(escolhidos.contains(&chave)));
                }
            }
            if !escolhidos.is_empty() {
                items.push(it(&tr("Limpar"), 2));
            }
            items.push(sep());
            items.push(it(&tr("Ajustes de Bluetooth…"), 1));
            let id = show_at(hit, &items);
            if id == 1 {
                shell::open_settings("bluetooth");
            } else if id == 2 {
                shell::set_setting("barra_baterias_bt", "");
            } else if id >= 3 && ((id - 3) as usize) < devices.len() {
                let chave = format!("|{}|", devices[(id - 3) as usize].address);
                if let Some(p) = escolhidos.find(&chave) {
                    escolhidos.replace_range(p..p + chave.len(), "");
                } else {
                    escolhidos.push_str(&chave);
                }
                shell::set_setting("barra_baterias_bt", &escolhidos);
            }
        }
        Kind::Batt => {
            let st = s().st.clone();
            let b = tr("Bateria: %d%%").replace("%d%%", &format!("{}%", st.pct));
            let fonte = tr(if st.charging { "Fonte de Energia: Carregador" } else { "Fonte de Energia: Bateria" });
            if show_at(hit, &[it(&b, 0).disabled(true), it(&fonte, 0).disabled(true), sep(), it(&tr("Ajustes de Bateria…"), 1)]) != 0 {
                shell::open_settings("energia");
            }
        }
        Kind::Input => unsafe {
            // as fontes de entrada instaladas; a escolhida vai para o app da frente
            let mut list = [HKL::default(); 32];
            let n = GetKeyboardLayoutList(Some(&mut list)) as usize;
            let mut items: Vec<Item> = (0..n).map(|i| it(&format!("{}   {}", input_badge(list[i].0 as isize), layout_name(list[i].0 as isize)), 100 + i as i32).checked(list[i].0 as isize == s().st.hkl)).collect();
            items.push(sep());
            items.push(it(&tr("Abrir Ajustes de Teclado…"), 1));
            let target = s().fg;
            let id = show_at(hit, &items);
            if id == 1 {
                shell::open_settings("teclado");
                return;
            }
            if id >= 100 && ((id - 100) as usize) < n && !target.0.is_null() {
                let _ = PostMessageW(target, WM_INPUTLANGCHANGEREQUEST, WPARAM(0), LPARAM(list[(id - 100) as usize].0 as isize));
            }
            refresh_status();
            render();
        },
        Kind::Letra => ilha::letra_toggle(), // #342: liga/desliga a letra (na ilha e aqui em cima)
        Kind::Desktop => {
            if let Some(list) = crate::mesas::list() {
                let items: Vec<Item> = list.desktops.iter().enumerate()
                    .map(|(i, desk)| it(&desk.name, i as i32 + 1).checked(desk.id == list.current))
                    .collect();
                let selected = show_at(hit, &items);
                if let Some(desk) = selected.checked_sub(1).and_then(|i| list.desktops.get(i as usize)) {
                    crate::mesas::switch_to(desk.id);
                    refresh_desktop();
                    render_if_changed();
                }
            }
        }
        Kind::Clock => {
            if !right {
                notificacoes::toggle(); // clique: Central de Notificações; botão direito: data e ajustes
                return;
            }
            let full = unsafe {
                let st = GetLocalTime();
                let loc = wz(idioma::locale());
                let mut b = [0u16; 128];
                GetDateFormatEx(pc(&loc), DATE_LONGDATE, Some(&st), PCWSTR::null(), Some(&mut b), None);
                from_w(&b)
            };
            if show_at(hit, &[it(&full, 0).disabled(true), sep(), it(&tr("Ajustes de Data e Hora…"), 1)]) != 0 {
                open("ms-settings:dateandtime", "");
            }
        }
        Kind::More => {}
    }
}
/// desenha todas as barras (a principal por último)
/// PR #358: o ícone da bandeja sendo arrastado com Ctrl (índice, barra); -1 = nenhum
pub fn render_all() {
    let keep = s().cur;
    for b in s().extras.clone() {
        if unsafe { IsWindowVisible(b).as_bool() } {
            s().cur = b;
            render();
        }
    }
    s().cur = HWND::default();
    render();
    s().cur = keep;
}
fn refresh_desktop() {
    let current = if shell::setting("barra_mesa", "1") != "0" {
        crate::mesas::list()
            .and_then(|list| list.desktops.into_iter().enumerate().find(|(_, desk)| desk.id == list.current))
            .map(|(index, desk)| (desk.name, index + 1))
    } else {
        None
    };
    (s().desktop_name, s().desktop_number) = current.unwrap_or_default();
}
/// redesenha só quando algo visível mudou
fn render_if_changed() {
    let st = &s().st;
    let mut sig = format!("{}|{}|{}|{}", s().app_name, clock_text(), ui::dark() as i32, s().titles.join(""));
    sig += &format!("|{}{}{}{}{}{}{}{}|{}|{}|{}|{}", st.wlan as i32, st.wifi_on as i32, st.wired as i32, st.batt as i32, st.charging as i32, st.bt as i32, st.sound as i32, st.muted as i32, st.pct, (st.vol * 3.0).round(), st.hkl, st.phones as i32);
    for t in tray::icons() {
        sig += &format!("|{}{}{}", t.icon.0 as isize, t.hidden as i32, is_shown(&t) as i32);
    }
    sig += &format!("|{}", crate::barraicones::assinatura());
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(s().bar, &mut rc);
    }
    sig += &format!("{}x{}", rc.right, rc.bottom);
    for b in &s().extras {
        unsafe {
            let _ = GetClientRect(*b, &mut rc);
            sig += &format!("|{}x{}", rc.right, IsWindowVisible(*b).as_bool() as i32);
        }
    }
    sig += &format!("|{}-{}", s().vao_e, s().vao_d);
    sig += &format!("|{}:{}", s().desktop_number, s().desktop_name);
    sig += &format!("|{}:{}", shell::setting("barra_cafeina", "1"), crate::keepawake::status().is_some());
    let usos = USO_QUER.load(Ordering::Relaxed);
    sig += &format!("|{usos}");
    for (i, &(bit, chave, nome, aba)) in INDICADORES.iter().enumerate() {
        if usos & bit != 0 {
            let modo = ModoIndicador::ler(chave);
            sig += &format!("|{}", modo as u8);
            for b in std::iter::once(s().bar).chain(s().extras.iter().copied()) {
                sig += if medidores_painel::aberto_em(b, aba) { "+" } else { "-" };
            }
            if modo.mostra_curva() {
                sig += &format!("{:?}", st.historico_uso[i]);
            }
            if modo.mostra_valor() {
                sig += &format!("|{:?}", LayoutIndicador::ler(chave));
                for superior in [true, false] {
                    let ids = linhas_indicador(chave, aba, superior);
                    if !ids.is_empty() {
                        let (valores, referencias) = texto_linha(st, aba, nome, &ids);
                        sig += &format!("|{superior}:{ids:?}:{valores}:{referencias}");
                    }
                }
            }
        }
    }
    if sig == s().last_sig {
        return;
    }
    s().last_sig = sig;
    render_all();
}
const WM_BARDISPLAYS: u32 = WM_APP + 41;
/// estado da leitura assíncrona do menu do app (issue #115): um clique por vez; o resultado volta pela WM_BARMENU.
/// Enquanto uma leitura está no ar, outro clique em título de menu é ignorado (a barra e o Dock seguem respondendo).
const WM_BARMENU: u32 = WM_APP + 46; // lParam: Box<MenuLido>
struct MenuLido {
    items: Vec<Item>,
    index: i32,
    target: isize,
}
static LENDO_MENU: AtomicBool = AtomicBool::new(false);
/// a barra principal no lugar dela: o topo do monitor, ou (barra_embaixo, issue #29) o meio da linha do Dock, com um
/// buraco na janela onde o Dock está
fn assenta() {
    if s().bar.0.is_null() {
        return;
    }
    static ERA: Global<(bool, RECT)> = Global::new((false, RECT { left: 0, top: 0, right: 0, bottom: 0 }));
    let baixo = embaixo();
    unsafe {
        let hm = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(hm, &mut mi).as_bool() {
            return;
        }
        let mut q = mi.rcMonitor;
        let alt = height_on(hm);
        if baixo {
            q.top = q.bottom - reserved_bottom(hm) / 2 - alt / 2;
        }
        q.bottom = q.top + alt;
        let era = ERA.get();
        let mudou = baixo != era.0;
        let moveu = baixo && q != era.1;
        let (mut e, mut d) = (0, 0);
        if baixo {
            // com o ponteiro em cima, o Dock está ampliado: o vão fica como estava
            if let Some(v) = crate::dock::vidro() {
                if v.bottom > q.top && v.top < q.bottom {
                    e = (v.left - q.left).max(0);
                    d = (q.right - q.left).min(v.right - q.left);
                    let mut p = POINT::default();
                    let _ = GetCursorPos(&mut p);
                    if !mudou && !moveu && s().vao_d > s().vao_e && PtInRect(&v, p).as_bool() {
                        e = s().vao_e;
                        d = s().vao_d;
                    }
                }
            }
        }
        if !mudou && !moveu && e == s().vao_e && d == s().vao_d {
            return;
        }
        *era = (baixo, q);
        s().vao_e = e;
        s().vao_d = d;
        let _ = SetWindowPos(s().bar, HWND_TOPMOST, q.left, q.top, q.right - q.left, q.bottom - q.top, SWP_NOACTIVATE);
        let mut rg = HRGN::default();
        if d > e {
            rg = CreateRectRgn(0, 0, q.right - q.left, q.bottom - q.top);
            let furo = CreateRectRgn(e, 0, d, q.bottom - q.top);
            CombineRgn(rg, rg, furo, RGN_DIFF);
            let _ = DeleteObject(furo);
        }
        SetWindowRgn(s().bar, rg, true); // a janela fica dona da região
        if mudou {
            bar_glass(s().bar);
            log!("barra de menus: {}", if baixo { "embaixo, na linha do Dock" } else { "em cima" });
            displays();
            return;
        }
        render_all();
        if moveu {
            crate::apply_work_area();
        }
    }
}
// ---- barra de vidro (barra_vidro=1, só no Liquid Glass): uma janela logo atrás de cada barra com o vidro do backdrop
fn glass_bar_on() -> bool {
    backdrop::liquid() && !liquid::leopard() && shell::setting("barra_vidro", "0") == "1"
}
unsafe extern "system" fn vidro_proc(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(h, m, w_, l),
    }
}
fn sync_vidro(bar: HWND) {
    let key = bar.0 as isize;
    let v = s().vidro.get(&key).copied();
    unsafe {
        if !glass_bar_on() || !IsWindow(bar).as_bool() || !IsWindowVisible(bar).as_bool() {
            if let Some(v) = v {
                if !v.0.is_null() && IsWindowVisible(v).as_bool() {
                    let _ = ShowWindow(v, SW_HIDE);
                }
            }
            s().vidro_ult.remove(&key);
            return;
        }
        let v = match v {
            Some(v) if v.0.is_null() => return, // já falhou nesta barra
            Some(v) => v,
            None => {
                static REG: AtomicBool = AtomicBool::new(false);
                if !REG.swap(true, Ordering::Relaxed) {
                    let c = WNDCLASSW { lpfnWndProc: Some(vidro_proc), hInstance: shell::inst(), lpszClassName: w!("ShellBarraVidro"), ..Default::default() };
                    RegisterClassW(&c);
                }
                let v = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP, w!("ShellBarraVidro"), w!(""), WS_POPUP, 0, 0, 10, 10, None, None, shell::inst(), None).unwrap_or_default();
                if v.0.is_null() || !backdrop::attach(v) {
                    if !v.0.is_null() {
                        let _ = DestroyWindow(v);
                    }
                    s().vidro.insert(key, HWND::default());
                    log!("barra de menus: vidro indisponível");
                    return;
                }
                apps::ours().push(v);
                s().vidro.insert(key, v);
                v
            }
        };
        let mut r = RECT::default();
        let _ = GetWindowRect(bar, &mut r);
        let (w_, h) = (r.right - r.left, r.bottom - r.top);
        if w_ <= 0 || h <= 0 {
            let _ = ShowWindow(v, SW_HIDE);
            s().vidro_ult.remove(&key);
            return;
        }
        // tinta pela cor do texto: letras pretas -> vidro claro; brancas -> vidro escuro
        let white = wallpaper_top_dark(ui::dark());
        let same = s().vidro_ult.get(&key).is_some_and(|u| u.0 == r && u.1 == white) && IsWindowVisible(v).as_bool();
        if !same || GetWindow(bar, GW_HWNDNEXT).unwrap_or_default() != v {
            let _ = SetWindowPos(v, bar, r.left, r.top, w_, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        if same {
            return;
        }
        let tint = if white { col(0.12, 0.12, 0.13, 0.26) } else { col(0.98, 0.98, 0.99, 0.34) };
        backdrop::set(v, w_ as f32, h as f32, 0.0, tint);
        s().vidro_ult.insert(key, (r, white, true));
    }
}
fn drop_vidro(bar: HWND) {
    if let Some(v) = s().vidro.remove(&(bar.0 as isize)) {
        if !v.0.is_null() {
            backdrop::detach(v);
            unsafe {
                let _ = DestroyWindow(v);
            }
        }
    }
    s().vidro_ult.remove(&(bar.0 as isize));
}
fn lp_dip(h: HWND, l: LPARAM) -> Ponto {
    let sc = ui::scale(h);
    pt(get_x_lparam(l) as f32 / sc, get_y_lparam(l) as f32 / sc)
}
static CAFFEINE_HOVER: Global<HWND> = Global::new(HWND(std::ptr::null_mut()));
fn clear_caffeine_hover(h: HWND) {
    let hover = CAFFEINE_HOVER.get();
    if *hover == h {
        *hover = HWND::default();
        crate::dica::esconde();
    }
}

unsafe extern "system" fn bar_proc(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            let _ = EndPaint(h, &ps);
            let keep = s().cur;
            s().cur = h;
            render();
            s().cur = keep;
            return LRESULT(0);
        }
        WM_LBUTTONDOWN | WM_RBUTTONUP => {
            clear_caffeine_hover(h);
            let keep = s().cur;
            s().cur = h; // os menus abrem embaixo da barra clicada (no monitor dela)
            let p = lp_dip(h, l);
            if m == WM_LBUTTONDOWN && tray_press_start(h, p, POINT { x: get_x_lparam(l), y: get_y_lparam(l) }) {
                s().cur = keep;
                return LRESULT(0);
            }
            click(p, m == WM_RBUTTONUP);
            s().cur = keep;
            return LRESULT(0);
        }
        WM_LBUTTONUP if TRAY_PRESS.get().as_ref().is_some_and(|press| press.bar == h) => {
            let mut p = POINT { x: get_x_lparam(l), y: get_y_lparam(l) };
            let _ = ClientToScreen(h, &mut p);
            if GetAsyncKeyState(VK_ESCAPE.0 as i32) >= 0 {
                tray_press_move(h, p);
                tray_press_finish(h, Some(p));
            } else {
                tray_press_finish(h, None);
            }
            return LRESULT(0);
        }
        WM_CAPTURECHANGED | WM_CANCELMODE if TRAY_PRESS.get().as_ref().is_some_and(|press| press.bar == h) => {
            tray_press_finish(h, None);
            return LRESULT(0);
        }
        WM_TIMER if w_.0 == TIMER_TRAY_DRAG => {
            if GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0 || GetCapture() != h {
                tray_press_finish(h, None);
            } else {
                // A barra não ativa. Ao sair dela o Windows pode reservar o mouse
                // à janela em primeiro plano, mesmo se a captura continua nossa.
                let mut p = POINT::default();
                if GetCursorPos(&mut p).is_ok() {
                    if GetAsyncKeyState(VK_LBUTTON.0 as i32) >= 0 {
                        tray_press_move(h, p);
                        tray_press_finish(h, Some(p));
                    } else {
                        tray_press_move(h, p);
                    }
                }
            }
            return LRESULT(0);
        }
        WM_MBUTTONUP => {
            let p = lp_dip(h, l);
            let camera = s().state.get(&(h.0 as isize)).and_then(|barra| {
                barra.hits.iter().find(|t| t.kind == Kind::Capture && tray_hit(t, p)).map(|t| t.r)
            });
            if let Some(camera) = camera {
                let mut bar = RECT::default();
                if GetClientRect(h, &mut bar).is_ok() {
                    let mut anchor = POINT {
                        x: ((camera.left + camera.right) * 0.5 * ui::scale(h)).round() as i32,
                        y: bar.bottom,
                    };
                    if ClientToScreen(h, &mut anchor).as_bool() {
                        abrir_captura(&format!("--historico-rapido {},{}", anchor.x, anchor.y));
                    }
                }
                return LRESULT(0);
            }
        }
        WM_MOUSEMOVE if TRAY_PRESS.get().as_ref().is_some_and(|press| press.bar == h) => {
            let mut p = POINT { x: get_x_lparam(l), y: get_y_lparam(l) };
            let _ = ClientToScreen(h, &mut p);
            tray_press_move(h, p);
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let p = lp_dip(h, l);
            let hover = TRAY_PRESS.get().is_none() && s().open.is_none() && !ctxmenu::is_open()
                && s().state.get(&(h.0 as isize)).is_some_and(|b| {
                    b.hits.iter().any(|hit| hit.kind == Kind::Caffeine && tray_hit(hit, p))
                });
            if hover {
                if *CAFFEINE_HOVER.get() != h {
                    *CAFFEINE_HOVER.get() = h;
                    let mut leave = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut leave);
                }
                crate::dica::quer(h, &caffeine_menu::tooltip(), ui::dark());
            } else {
                clear_caffeine_hover(h);
            }
            // issue #58: com um menu da barra aberto, passar o ponteiro por outro título abre o menu dele, como no Mac
            let Some(open) = s().open else { return LRESULT(0) };
            if h != s().open_bar || !ctxmenu::is_open() {
                return LRESULT(0);
            }
            let hits = s().state.get(&(h.0 as isize)).map(|b| b.hits.clone()).unwrap_or_default();
            let menu_k = |k: Kind| matches!(k, Kind::Logo | Kind::App | Kind::Menu);
            if !menu_k(open.0) {
                return LRESULT(0);
            }
            let sc = ui::scale(h);
            for t in &hits {
                if (t.kind, t.index) == open || !menu_k(t.kind) || p.x < t.r.left || p.x >= t.r.right || p.y < t.r.top || p.y >= t.r.bottom {
                    continue;
                }
                s().trocando = true;
                ctxmenu::close();
                let (cx, cy) = (((t.r.left + t.r.right) / 2.0 * sc).round() as i32, ((t.r.top + t.r.bottom) / 2.0 * sc).round() as i32);
                let _ = PostMessageW(h, WM_LBUTTONDOWN, WPARAM(1), makelparam(cx, cy));
                break;
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            clear_caffeine_hover(h);
            return LRESULT(0);
        }
        WM_BARDISPLAYS => {
            displays();
            return LRESULT(0);
        }
        WM_BARMENU => {
            // menu do app lido pela thread auxiliar (issue #115)
            let r = Box::from_raw(l.0 as *mut MenuLido);
            LENDO_MENU.store(false, Ordering::SeqCst);
            let target = HWND(r.target as *mut _);
            if r.items.is_empty() || target != s().fg || !IsWindow(target).as_bool() {
                return LRESULT(0);
            }
            let keep = s().cur;
            s().cur = h;
            if let Some(hit) = bs().hits.iter().position(|t| t.kind == Kind::Menu && t.index == r.index) {
                let id = show_at(hit as i32, &r.items);
                if id != 0 {
                    manda_comando(target, id);
                }
            }
            s().cur = keep;
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => {
            if w_.0 == 2 {
                tique_ocultar();
                return LRESULT(0);
            }
            if desligada() {
                // issue #179 (PR #187): some a barra (e as dos outros monitores) mesmo depois de ligar a opção
                medidores_painel::fechar();
                DESLIGOU_BARRA.store(true, Ordering::Relaxed);
                for b in todas() {
                    if IsWindowVisible(b).as_bool() {
                        let _ = ShowWindow(b, SW_HIDE);
                    }
                }
                crate::apply_work_area();
                return LRESULT(0);
            }
            barra_volta();
            // issue #489: monitor ligado depois do Shell (dock, cabo, a tela acordando no login) ou o aviso do Windows
            // perdido: o segundo monitor ficava sem barra; confere a cada segundo
            static REFEZ_AT: AtomicI32 = AtomicI32::new(0);
            let agora = GetTickCount() as i32;
            if agora.wrapping_sub(REFEZ_AT.load(Ordering::Relaxed)) > 10000 && monitores_mudaram() {
                REFEZ_AT.store(agora, Ordering::Relaxed); // no máximo a cada 10 s (se um monitor nunca bater, não refaz sem parar)
                log!("barra de menus: os monitores mudaram sem aviso; refazendo");
                displays();
            }
            refresh_status();
            assenta();
            refresh_desktop();
            update();
            sync_vidro(s().bar);
            for b in s().extras.clone() {
                sync_vidro(b);
            }
            if shell::setting("relogio_segundos", "0") == "1" {
                // com segundos: o tique cai logo depois da virada do segundo
                let agora = GetLocalTime();
                SetTimer(h, 1, 1000 - agora.wMilliseconds as u32 + 15, None);
            }
            return LRESULT(0);
        }
        WM_WINDOWPOSCHANGED => sync_vidro(h),
        WM_DESTROY => {
            clear_caffeine_hover(h);
            drop_vidro(h);
        }
        WM_BARSTATUS => {
            pega_status();
            let detalhes = s().st.detalhes.clone();
            medidores_painel::atualizar(&detalhes);
            update();
            return LRESULT(0);
        }
        WM_SETTINGCHANGE => {
            if l.0 != 0 && PCWSTR(l.0 as *const u16).to_string().unwrap_or_default().eq_ignore_ascii_case("ImmersiveColorSet") {
                apply_theme();
                crate::dock::apply_theme();
            }
        }
        WM_DPICHANGED | WM_DISPLAYCHANGE => {
            // todas as barras recebem o aviso: só a principal refaz (depois, fora deste WndProc)
            let _ = PostMessageW(s().bar, WM_BARDISPLAYS, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(h, m, w_, l)
}
pub fn hwnd() -> HWND {
    s().bar
}
/// volume/mudo (ou, com device, a saída padrão) mudou, ou o menu Som abriu/fechou: redesenha
pub fn sound_changed(device: bool) {
    if s().bar.0.is_null() {
        return;
    }
    if device {
        AUDIO_STALE.store(true, Ordering::Relaxed);
    }
    refresh_status();
    if s().open.is_none() {
        render_all();
    }
}
/// onde está o ícone de som (tela); None se não está na barra
pub fn sound_icon() -> Option<RECT> {
    if s().bar.0.is_null() || !unsafe { IsWindowVisible(cur()).as_bool() } {
        return None;
    }
    let h = bs().hits.iter().find(|h| h.kind == Kind::Sound)?;
    let sc = ui::scale(cur());
    let mut wr = RECT::default();
    unsafe {
        let _ = GetWindowRect(cur(), &mut wr);
    }
    Some(RECT { left: wr.left + (h.r.left * sc).round() as i32, top: wr.top, right: wr.left + (h.r.right * sc).round() as i32, bottom: wr.bottom })
}
pub fn apply_theme() {
    if s().bar.0.is_null() {
        return;
    }
    static LAST_PT: Global<f32> = Global::new(0.0);
    let lp = LAST_PT.get();
    if *lp != 0.0 && *lp != bar_pt() {
        displays(); // tema trocado: a barra muda de altura
    }
    *lp = bar_pt();
    bar_glass(s().bar);
    unsafe {
        let _ = InvalidateRect(s().bar, None, false);
        for b in s().extras.clone() {
            bar_glass(b);
            let _ = InvalidateRect(b, None, false);
        }
    }
}
// ---- tela cheia e ocultar automaticamente
fn ocultar() -> bool {
    shell::setting("barra_ocultar", "0") == "1" && !embaixo()
}
/// barra de menus desligada (barra_desligada=1, PR #187 / issue #179): nunca aparece e não reserva o topo
fn desligada() -> bool {
    shell::setting("barra_desligada", "0") == "1"
}
/// a barra foi escondida pelo barra_desligada (barra_volta só devolve nesse caso)
static DESLIGOU_BARRA: AtomicBool = AtomicBool::new(false);
/// opção desligada de novo: a barra volta. Só quando foi ela que escondeu (a barra também some por outros motivos, como
/// a tela cheia e o ocultar automático, e esses cuidam da volta)
fn barra_volta() {
    if !DESLIGOU_BARRA.swap(false, Ordering::Relaxed) {
        return;
    }
    unsafe {
        if IsWindowVisible(s().bar).as_bool() || s().fs_on || ocultar() {
            crate::apply_work_area();
            return;
        }
        for b in todas() {
            let _ = ShowWindow(b, SW_SHOWNOACTIVATE);
        }
    }
    crate::apply_work_area();
}
fn escondida(_b: HWND, hm: HMONITOR) -> bool {
    if desligada() {
        return true;
    }
    if s().fs_on && (s().fs_mon.0.is_null() || s().fs_mon == hm) {
        return !(s().fs_revela && s().revelada);
    }
    ocultar() && !s().revelada
}
fn todas() -> Vec<HWND> {
    let mut all = vec![s().bar];
    all.extend(s().extras.iter().copied());
    all
}
fn revela(on: bool) {
    if on == s().revelada {
        return;
    }
    s().revelada = on;
    let alheias = shell::alheias_no_topo();
    unsafe {
        for b in todas() {
            let hide = escondida(b, MonitorFromWindow(b, MONITOR_DEFAULTTONEAREST));
            if hide == !IsWindowVisible(b).as_bool() {
                continue;
            }
            let _ = ShowWindow(b, if hide { SW_HIDE } else { SW_SHOWNOACTIVATE });
            if !hide {
                let _ = SetWindowPos(b, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }
    shell::devolve_alheias(&alheias);
}
/// ponteiro no topo de um monitor com barra por ~120 ms: mostra; fora dela por ~400 ms: esconde
fn tique_ocultar() {
    static T: Global<(u32, u32)> = Global::new((0, 0));
    if desligada() {
        return;
    }
    if !ocultar() && !(s().fs_on && s().fs_revela) {
        revela(true);
        unsafe {
            let _ = KillTimer(s().bar, 2);
        }
        return;
    }
    unsafe {
        let mut p = POINT::default();
        if GetCursorPos(&mut p).is_err() {
            return;
        }
        let hm = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(hm, &mut mi).as_bool() {
            return;
        }
        let tem_barra = mi.dwFlags & MONITORINFOF_PRIMARY != 0 || !s().extras.is_empty();
        let (no_topo, fora) = T.get();
        let agora = GetTickCount();
        let botao = GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0;
        if !s().revelada {
            let topo = tem_barra && p.y <= mi.rcMonitor.top + 1 && !botao && !(s().fs_on && !s().fs_revela && (s().fs_mon.0.is_null() || s().fs_mon == hm));
            if !topo {
                *no_topo = 0;
                return;
            }
            if *no_topo == 0 {
                *no_topo = agora;
            }
            if agora.wrapping_sub(*no_topo) >= 120 {
                *no_topo = 0;
                *fora = 0;
                revela(true);
            }
            return;
        }
        let perto = p.y <= mi.rcMonitor.top + height_on(hm) + 12 || s().open.is_some() || ctxmenu::is_open();
        if perto {
            *fora = 0;
            return;
        }
        if *fora == 0 {
            *fora = agora;
        }
        if agora.wrapping_sub(*fora) >= 400 {
            *fora = 0;
            revela(false);
        }
    }
}
/// app em tela cheia na frente: some (só no monitor dele; None = todos). issue #53: fora de jogos, aparece com o
/// ponteiro encostado no topo (barra_tela_cheia=1)
pub fn set_fullscreen(on: bool, mon: HMONITOR, janela: HWND) {
    if s().bar.0.is_null() {
        return;
    }
    let mut rev = false;
    unsafe {
        if on && !mon.0.is_null() && !bloqueio::active() && shell::setting("barra_tela_cheia", "1") == "1" {
            let d3d = SHQueryUserNotificationState().map(|q| q == QUNS_RUNNING_D3D_FULL_SCREEN).unwrap_or(false);
            // o app em tela cheia, mesmo com o foco em outro monitor (issue #126)
            let fg = if janela.0.is_null() { GetForegroundWindow() } else { janela };
            let cls = shell::class_name(fg);
            let mut pid = 0;
            GetWindowThreadProcessId(fg, Some(&mut pid));
            let path = crate::apps::exe_of_pid(pid);
            rev = !d3d && !crate::jogos::classe_de_jogo(&cls) && !path.is_empty() && !crate::jogos::programa_de_jogo(&path);
        }
        if on && (!s().fs_on || s().fs_mon != mon || rev != s().fs_revela) {
            s().revelada = false; // entrou em tela cheia: começa escondida
        }
        if !on && s().fs_on && !ocultar() {
            s().revelada = true;
        }
        s().fs_on = on;
        s().fs_mon = mon;
        s().fs_revela = rev;
        if rev {
            SetTimer(s().bar, 2, 50, None);
        }
        let alheias = shell::alheias_no_topo(); // as "sempre por cima" de outros apps (issue #33) voltam por cima no fim
        for b in todas() {
            let hide = escondida(b, MonitorFromWindow(b, MONITOR_DEFAULTTONEAREST));
            if hide == !IsWindowVisible(b).as_bool() {
                continue;
            }
            let _ = ShowWindow(b, if hide { SW_HIDE } else { SW_SHOWNOACTIVATE });
            if !hide {
                let _ = SetWindowPos(b, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
        shell::devolve_alheias(&alheias);
    }
}
pub fn height() -> i32 {
    if !s().bar.0.is_null() {
        (bar_pt() * ui::scale(s().bar)).round() as i32
    } else {
        (bar_pt() * unsafe { GetDpiForSystem() } as f32 / 96.0).round() as i32
    }
}
/// px da barra naquele monitor
pub fn height_on(mon: HMONITOR) -> i32 {
    let (mut dx, mut dy) = (96u32, 96u32);
    unsafe {
        if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_err() {
            dx = GetDpiForSystem();
        }
    }
    (bar_pt() * dx as f32 / 96.0).round() as i32
}
fn all_monitors() -> bool {
    shell::setting("barra_todos_monitores", "1") != "0"
}
/// o que a barra ocupa no topo do monitor (0: secundário sem barra, ocultar, ou barra embaixo)
pub fn reserved_on(mon: HMONITOR) -> i32 {
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let prim = unsafe { GetMonitorInfoW(mon, &mut mi).as_bool() } && mi.dwFlags & MONITORINFOF_PRIMARY != 0;
    if desligada() || embaixo() || ocultar() {
        return 0;
    }
    if prim {
        return height();
    }
    if all_monitors() {
        height_on(mon)
    } else {
        0
    }
}
/// barra_embaixo: a barra está na linha do Dock (Dock embaixo no monitor principal, fora do Leopard). Dock largo demais
/// (sem lugar dos lados): volta para cima até o Dock encolher (issue #29), com 30 pt de folga
pub fn embaixo() -> bool {
    if shell::setting("barra_embaixo", "0") != "1" || liquid::leopard() {
        return false;
    }
    if crate::dock::hwnd().0.is_null() || crate::dock::posicao() != 0 {
        return false;
    }
    unsafe {
        let prim = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        if crate::dock::monitor_handle() != prim {
            return false;
        }
        static CABIA: AtomicBool = AtomicBool::new(true);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        if let Some(v) = crate::dock::vidro() {
            if !PtInRect(&v, p).as_bool() && GetMonitorInfoW(prim, &mut mi).as_bool() {
                let sc = GetDpiForWindow(crate::dock::hwnd()) as f32 / 96.0;
                let (esq, dir) = ((v.left - mi.rcMonitor.left) as f32 / sc, (mi.rcMonitor.right - v.right) as f32 / sc);
                let precisa = if CABIA.load(Ordering::Relaxed) { 150.0 } else { 180.0 };
                CABIA.store(esq >= precisa && dir >= precisa, Ordering::Relaxed);
            }
        }
        CABIA.load(Ordering::Relaxed)
    }
}
/// px que a linha do Dock ocupa embaixo com a barra nela (0 = barra em cima)
pub fn reserved_bottom(mon: HMONITOR) -> i32 {
    if !embaixo() || mon != unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) } {
        return 0;
    }
    crate::dock::reserved_height().max(height_on(mon)) // com o Dock oculto sobra a altura da barra
}
/// px da barra no topo do monitor principal (0 com ela embaixo): de onde descem os painéis
pub fn top_inset() -> i32 {
    if embaixo() {
        0
    } else {
        height()
    }
}
/// quantas barras dos outros monitores faltam ou sobram (só a contagem: a posição é do WM_DISPLAYCHANGE; comparar a
/// posição refazia as barras a cada 10 s se uma nunca batesse, e cada refazer as punha por cima de tudo: #536)
fn monitores_mudaram() -> bool {
    let n = unsafe { GetSystemMetrics(SM_CMONITORS) }.max(1) as usize;
    let quer = if all_monitors() && !embaixo() { n - 1 } else { 0 };
    s().extras.len() != quer
}
/// uma barra em cada monitor (como no Mac)
pub fn displays() {
    if s().bar.0.is_null() {
        return;
    }
    unsafe {
        let mut mons: Vec<(HMONITOR, RECT, bool)> = Vec::new();
        unsafe extern "system" fn cb(hm: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> BOOL {
            let v = &mut *(l.0 as *mut Vec<(HMONITOR, RECT, bool)>);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(hm, &mut mi).as_bool() {
                v.push((hm, mi.rcMonitor, mi.dwFlags & MONITORINFOF_PRIMARY != 0));
            }
            TRUE
        }
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut mons as *mut _ as isize));
        let prim = mons.iter().find(|m| m.2).map(|m| (m.0, m.1)).unwrap_or_else(|| {
            let hm = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(hm, &mut mi);
            (hm, mi.rcMonitor)
        });
        let mut others: Vec<(HMONITOR, RECT)> = mons.iter().filter(|m| !m.2).map(|m| (m.0, m.1)).collect();
        let baixo = embaixo();
        if !all_monitors() || baixo {
            others.clear();
        }
        assenta();
        if !baixo {
            let alheias = shell::alheias_no_topo();
            let _ = SetWindowPos(s().bar, HWND_TOPMOST, prim.1.left, prim.1.top, prim.1.right - prim.1.left, height_on(prim.0), SWP_NOACTIVATE);
            shell::devolve_alheias(&alheias);
        }
        // sobrando (monitor desligado): fecha
        while s().extras.len() > others.len() {
            let b = s().extras.pop().unwrap();
            apps::ours().retain(|x| *x != b);
            if s().cur == b {
                s().cur = HWND::default();
            }
            if s().open_bar == b {
                s().open_bar = HWND::default();
            }
            let _ = DestroyWindow(b);
            s().state.remove(&(b.0 as isize));
        }
        // faltando (monitor novo): cria
        while s().extras.len() < others.len() {
            let Ok(b) = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("ShellBarraDeMenus"), w!("Barra de menus"), WS_POPUP, 0, 0, 100, 20, None, None, shell::inst(), None) else { break };
            s().extras.push(b);
            apps::ours().push(b);
            s().state.entry(b.0 as isize).or_default().s.hwnd = b;
            let corner = 1u32;
            let _ = DwmSetWindowAttribute(b, DWMWINDOWATTRIBUTE(33), &corner as *const _ as *const c_void, 4);
            bar_glass(b);
        }
        for (i, b) in s().extras.clone().iter().enumerate() {
            let r = others[i].1;
            let hide = escondida(*b, others[i].0);
            let _ = SetWindowPos(*b, HWND_TOPMOST, r.left, r.top, r.right - r.left, height_on(others[i].0), SWP_NOACTIVATE | if hide { SWP_HIDEWINDOW } else { SWP_SHOWWINDOW });
        }
        if ocultar() {
            s().revelada = false;
            for b in todas() {
                let _ = ShowWindow(b, SW_HIDE);
            }
            SetTimer(s().bar, 2, 50, None);
        } else {
            let _ = KillTimer(s().bar, 2);
            s().revelada = false;
            if !IsWindowVisible(s().bar).as_bool() && !escondida(s().bar, prim.0) {
                let _ = ShowWindow(s().bar, SW_SHOWNOACTIVATE);
            }
        }
        let lista: Vec<String> = mons.iter().map(|m| format!("{},{} {}x{}{}", m.1.left, m.1.top, m.1.right - m.1.left, m.1.bottom - m.1.top, if m.2 { " principal" } else { "" })).collect();
        log!("barra de menus: {} monitor(es) a mais ({}){}", s().extras.len(), lista.join("; "), if !all_monitors() { ", barra_todos_monitores=0" } else if baixo { ", barra embaixo" } else { "" });
    }
    render_all();
    crate::apply_work_area();
}
fn formats() {
    // o Mac desenha a barra com vibrância: as letras parecem mais cheias
    s().tf = Some(ui::fmt(13.5, DWRITE_FONT_WEIGHT_MEDIUM));
    s().tf_bold = Some(ui::fmt(13.5, DWRITE_FONT_WEIGHT_BOLD));
    s().tf_badge = Some(ui::format(10.0, DWRITE_FONT_WEIGHT_NORMAL, false, DWRITE_TEXT_ALIGNMENT_CENTER)); // sem negrito (issue #8)
    s().tf_icon = Some(ui::format(14.0, DWRITE_FONT_WEIGHT_NORMAL, true, DWRITE_TEXT_ALIGNMENT_CENTER));
}
unsafe extern "system" fn def_proc(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, m, w_, l)
}
pub fn create(hi: HINSTANCE) -> bool {
    unsafe {
        let wc = WNDCLASSW { lpfnWndProc: Some(bar_proc), hInstance: hi, lpszClassName: w!("ShellBarraDeMenus"), hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
        RegisterClassW(&wc);
        let oc = WNDCLASSW { lpfnWndProc: Some(def_proc), hInstance: hi, lpszClassName: w!("ShellDonoDosMenus"), ..Default::default() };
        RegisterClassW(&oc);
        s().owner = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_LAYERED, w!("ShellDonoDosMenus"), w!(""), WS_POPUP, -32000, -32000, 1, 1, None, None, hi, None).unwrap_or_default();
        let _ = SetLayeredWindowAttributes(s().owner, COLORREF(0), 0, LWA_ALPHA);
        let Ok(bar) = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("ShellBarraDeMenus"), w!("Barra de menus"), WS_POPUP, 0, 0, GetSystemMetrics(SM_CXSCREEN), height(), None, None, hi, None) else { return false };
        s().bar = bar;
        apps::ours().push(bar);
        apps::ours().push(s().owner);
        bs().s.hwnd = bar;
        let corner = 1u32; // sem cantos arredondados
        let _ = DwmSetWindowAttribute(bar, DWMWINDOWATTRIBUTE(33), &corner as *const _ as *const c_void, 4);
        bar_glass(bar);
        formats();
        refresh_status();
        refresh_desktop();
        let _ = ShowWindow(bar, SW_SHOWNOACTIVATE);
        SetTimer(bar, 1, 1000, None);
    }
    update();
    displays(); // uma barra igual em cada um dos outros monitores
    true
}
/// app ativo mudou, relógio, ícones
pub fn update() {
    unsafe {
        // na foto a janela da frente é a mesa (o Finder ativo), sem olhar o PC
        let mut fg = if shell::foto() { HWND::default() } else { GetForegroundWindow() };
        if !fg.0.is_null() && !apps::is_shell_window(fg) {
            let root = GetAncestor(fg, GA_ROOTOWNER);
            if !root.0.is_null() {
                fg = root;
            }
            let cls = shell::class_name(fg);
            let desktop = crate::mesa::is_desk_class(&cls) || cls == "Shell_TrayWnd";
            if desktop {
                s().finder_active = true;
                s().fg = HWND::default();
            } else if fg != s().fg {
                s().fg = fg;
                s().finder_active = apps::of_window(fg).is_some_and(|a| a.finder);
            }
        }
        let a = active_app();
        s().app_name = match &a {
            Some(a) if a.finder => a.name.clone(),
            Some(a) => apps::nome_visivel(&a.name, if a.exe.is_empty() { &a.id } else { &a.exe }),
            None => "Finder".into(),
        };
        if !s().fg.0.is_null() && shell::class_name(s().fg) == "AjustesJanela" {
            s().app_name = idioma::tr_pick("Ajustes do Sistema", "System Settings");
        }
        let fg = s().fg;
        s().hmenu = if !fg.0.is_null() && !s().finder_active { GetMenu(fg) } else { HMENU::default() };
        if s().hmenu.0.is_null() && !fg.0.is_null() && !s().finder_active {
            s().hmenu = HMENU(GetPropW(fg, w!("MacJanelaMenu")).0); // tirada da janela pela MacJanela.dll
        }
        s().titles.clear();
        let hm = s().hmenu;
        // menu desenhado pelo próprio app (owner-draw, sem texto: Adobe Acrobat, issue #486): os títulos saíam todos "?";
        // fica o menu genérico e o do app continua na janela dele
        let mut sem_texto = false;
        if !hm.0.is_null() && IsMenu(hm).as_bool() {
            let n = GetMenuItemCount(hm);
            for k in 0..n.max(0) {
                let mut buf = [0u16; 128];
                GetMenuStringW(hm, k as u32, Some(&mut buf), MF_BYPOSITION);
                if buf[0] == 0 {
                    let mut mi = MENUITEMINFOW { cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32, fMask: MIIM_FTYPE, ..Default::default() };
                    if GetMenuItemInfoW(hm, k as u32, true, &mut mi).is_ok() && mi.fType.0 & MFT_OWNERDRAW.0 != 0 {
                        sem_texto = true;
                    }
                }
                let t = if buf[0] != 0 { clean(&from_w(&buf)).0 } else { "?".into() };
                s().titles.push(t);
            }
        }
        if hm.0.is_null() || !IsMenu(hm).as_bool() || sem_texto {
            s().hmenu = HMENU::default();
            s().titles = generic_titles(a.as_deref());
        }
    }
    if s().open.is_none() && s().foto.is_none() {
        render_if_changed();
    }
}
/// modo foto: a barra do monitor principal desenhada no topo da tela da foto (w × h DIP)
pub fn foto(w_: f32) {
    formats();
    s().foto = Some((w_, bar_pt()));
    refresh_status();
    update();
    bs().s.foto_pos = (0.0, 0.0);
    render();
}
fn _uso(_: &Mutex<()>, _: HKEY) {}

/// "Encerrar" de um app da bandeja (issue #447): como o Encerrar do Dock, fecha o processo dono do ícone. O Explorador, o
/// próprio Shell e os processos do sistema ficam de fora.
fn encerra_bandeja(t: &tray::TrayIcon) {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(t.hwnd, Some(&mut pid));
        if pid == 0 || pid == GetCurrentProcessId() {
            return;
        }
        let exe = crate::apps::exe_of_pid(pid).to_lowercase();
        let nome = exe.rsplit(['\\', '/']).next().unwrap_or("").to_string();
        if nome.is_empty() || ["explorer.exe", "dwm.exe", "csrss.exe", "winlogon.exe", "svchost.exe", "sihost.exe", "taskhostw.exe"].contains(&nome.as_str()) || exe.contains("\\windows\\system32\\") {
            log!("bandeja: {nome} é do sistema; não é encerrado");
            return;
        }
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h, 1);
            let _ = CloseHandle(h);
            log!("bandeja: {nome} encerrado (pid {pid})");
        }
    }
}
