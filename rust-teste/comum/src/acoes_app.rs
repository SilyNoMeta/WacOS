//! Identidade dos aplicativos nos menus do Dock, Launchpad e Spotlight.
use crate::{from_w, pc, prop_text, wz};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_Link_TargetParsingPath};
use windows::Win32::Storage::FileSystem::{GetVolumeNameForVolumeMountPointW, GetVolumePathNameW};
use windows::Win32::Storage::Packaging::Appx::{
    GetPackagePathByFullName, GetPackagesByPackageFamily,
};
use windows::Win32::System::Com::StructuredStorage::{
    PropVariantGetElementCount, PropVariantToBuffer,
};
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Variant::{VT_UI1, VT_VECTOR};
use windows::Win32::UI::Shell::PropertiesSystem::{
    IPropertyStore, PSGetPropertyKeyFromName, PROPERTYKEY,
};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

#[derive(Default)]
pub struct AppResolvido {
    pub raccourci: Option<PathBuf>,
    pub cible: Option<PathBuf>,
    pub desinstalacao: Option<PlanoDesinstalacao>,
}

#[derive(Clone, Debug)]
pub struct PlanoDesinstalacao(Acao);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Acao {
    Steam(u32),
    Msi(String),
    Registrada(PathBuf, String),
    Local(PathBuf),
    VerboWindows(String),
    ReciclarPasta(PathBuf, PathBuf),
}

impl PlanoDesinstalacao {
    pub fn pasta_para_reciclar(&self) -> Option<&Path> {
        match &self.0 {
            Acao::ReciclarPasta(pasta, _) => Some(pasta),
            _ => None,
        }
    }

    /// Mede a pasta sem removê-la. Os dois valores, quando disponíveis, estão em bytes.
    pub fn excesso_limite_lixeira(&self) -> Result<Option<(u64, u64)>> {
        let Acao::ReciclarPasta(pasta, exe) = &self.0 else {
            return Err(Error::from(E_ACCESSDENIED));
        };
        excesso_limite_lixeira(pasta, exe)
    }

    /// O chamador confirma a ação antes de enviar uma pasta à Lixeira.
    pub fn executar(&self, owner: HWND) -> Result<()> {
        match &self.0 {
            Acao::Steam(id) => {
                shell_execute(owner, &wz(&format!("steam://uninstall/{id}")), "", None)
            }
            Acao::Msi(produto) => {
                let mut dir = [0u16; 32768];
                let n = unsafe { GetSystemDirectoryW(Some(&mut dir)) } as usize;
                let dir = dir
                    .get(..n)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| Error::from(E_FAIL))?;
                let exe = PathBuf::from(String::from_utf16_lossy(dir)).join("msiexec.exe");
                shell_execute(
                    owner,
                    &path_wide(&exe),
                    &format!("/x {produto}"),
                    exe.parent(),
                )
            }
            Acao::Registrada(exe, args) => {
                shell_execute(owner, &path_wide(exe), args, exe.parent())
            }
            Acao::Local(exe) => {
                if !exe.is_file() || !sem_redirecionamento(exe) {
                    return Err(Error::from(E_ACCESSDENIED));
                }
                shell_execute(owner, &path_wide(exe), "", exe.parent())
            }
            Acao::VerboWindows(item) => crate::ctxmenu::executar_verbo(owner, item, "uninstall"),
            Acao::ReciclarPasta(pasta, exe) => reciclar_pasta(pasta, exe),
        }
    }

    /// O chamador deve confirmar a exclusão definitiva separadamente.
    pub fn excluir_pasta_definitivamente(&self, owner: HWND) -> Result<()> {
        let Acao::ReciclarPasta(pasta, exe) = &self.0 else {
            return Err(Error::from(E_ACCESSDENIED));
        };
        validar_pasta_para_remocao(pasta, exe)?;
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(pc(&path_wide(pasta)), None)?;
            let operacao: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
            operacao.SetOwnerWindow(owner)?;
            operacao.SetOperationFlags(FOF_NOCONFIRMATION)?;
            operacao.DeleteItem(&item, None)?;
            let resultado = operacao.PerformOperations();
            if operacao.GetAnyOperationsAborted()?.as_bool() {
                return Err(Error::from(HRESULT::from_win32(ERROR_CANCELLED.0)));
            }
            resultado?;
        }
        confirmar_pasta_removida(pasta)
    }
}

fn validar_instalacao_local(pasta: &Path, exe: &Path) -> Option<(PathBuf, PathBuf)> {
    let real = caminho_real(pasta)?;
    let alvo = caminho_real(exe)?;
    if !Limites::carregar().pasta_de_app(&real)
        || !dentro(&alvo, &real)
        || !alvo.is_file()
        || !ext(&alvo, "exe")
        || interpretador(&alvo)
        || !sem_redirecionamento(pasta)
        || !sem_redirecionamento(exe)
    {
        return None;
    }
    Some((real, alvo))
}

fn desinstalador_local(pasta: &Path, exe: &Path) -> Option<PathBuf> {
    // Só procurar na raiz identificada: subpastas podem conter redistribuíveis.
    ["uninstall.exe", "unins000.exe", "uninstaller.exe", "uninst.exe"]
        .into_iter()
        .map(|nome| pasta.join(nome))
        .find(|p| !mesmo_caminho(p, exe) && p.is_file() && sem_redirecionamento(p))
}

pub fn plano_desinstalador_local(pasta: &Path, exe: &Path) -> Option<PlanoDesinstalacao> {
    let (pasta, exe) = validar_instalacao_local(pasta, exe)?;
    let desinstalador = desinstalador_local(&pasta, &exe)?;
    Some(PlanoDesinstalacao(Acao::Local(desinstalador)))
}

/// O catálogo fornece a raiz exclusiva, além do executável que identifica o jogo.
pub fn plano_jogo_local(pasta: &Path, exe: &Path) -> Option<PlanoDesinstalacao> {
    let (pasta, exe) = validar_instalacao_local(pasta, exe)?;
    let acao = if let Some(desinstalador) = desinstalador_local(&pasta, &exe) {
        Acao::Local(desinstalador)
    } else {
        Acao::ReciclarPasta(pasta, exe)
    };
    Some(PlanoDesinstalacao(acao))
}

fn sem_redirecionamento(path: &Path) -> bool {
    path.ancestors().all(|p| {
        fs::symlink_metadata(p).is_ok_and(|m| m.file_attributes() & 0x400 == 0)
    })
}

fn tamanho_arvore_sem_redirecionamento(pasta: &Path) -> Result<u64> {
    let mut pastas = vec![pasta.to_path_buf()];
    let mut tamanho = 0u64;
    while let Some(pasta) = pastas.pop() {
        for item in fs::read_dir(pasta)? {
            let path = item?.path();
            let meta = fs::symlink_metadata(&path)?;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(Error::from(E_ACCESSDENIED));
            }
            if meta.is_dir() {
                pastas.push(path);
            } else {
                tamanho = tamanho.saturating_add(meta.len());
            }
        }
    }
    Ok(tamanho)
}

fn validar_pasta_para_remocao(pasta: &Path, exe: &Path) -> Result<u64> {
    if plano_jogo_local(pasta, exe).is_none_or(|plano| plano.pasta_para_reciclar().is_none()) {
        return Err(Error::from(E_ACCESSDENIED));
    }
    tamanho_arvore_sem_redirecionamento(pasta)
}

fn limite_lixeira(pasta: &Path) -> Option<u64> {
    // O Explorer guarda o limite definido pelo usuário, em MiB, por GUID do volume.
    // Quando não há um limite explícito, a operação de reciclagem decide.
    let mut ponto = [0u16; 32768];
    let mut volume = [0u16; 64];
    unsafe {
        GetVolumePathNameW(pc(&path_wide(pasta)), &mut ponto).ok()?;
        GetVolumeNameForVolumeMountPointW(pc(&ponto), &mut volume).ok()?;
    }
    let nome = from_w(&volume);
    let guid = nome.strip_prefix(r"\\?\Volume")?.strip_suffix('\\')?;
    let path =
        format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{guid}");
    let chave = abrir_chave(HKEY_CURRENT_USER, &path, REG_SAM_FLAGS(0))?;
    let mib = reg_numero(chave.0, "MaxCapacity")?;
    (mib > 0).then_some(u64::from(mib) * 1024 * 1024)
}

fn excesso_limite_lixeira(pasta: &Path, exe: &Path) -> Result<Option<(u64, u64)>> {
    let tamanho = validar_pasta_para_remocao(pasta, exe)?;
    Ok(limite_lixeira(pasta)
        .filter(|&limite| tamanho > limite)
        .map(|limite| (tamanho, limite)))
}

fn reciclar_pasta(pasta: &Path, exe: &Path) -> Result<()> {
    if excesso_limite_lixeira(pasta, exe)?.is_some() {
        return Err(Error::from(COPYENGINE_E_RECYCLE_SIZE_TOO_BIG));
    }
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(pc(&path_wide(pasta)), None)?;
        let parent = item.GetParent()?;
        let source: ITransferSource = parent.BindToHandler(None, &BHID_Transfer)?;
        let bin: IShellItem = SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)?;
        source.RecycleItem(&item, &bin, TSF_NORMAL.0 as u32)?;
    }
    confirmar_pasta_removida(pasta)
}

fn confirmar_pasta_removida(pasta: &Path) -> Result<()> {
    match pasta.try_exists() {
        Ok(false) => Ok(()),
        Ok(true) => Err(Error::from(E_FAIL)),
        Err(erro) => Err(erro.into()),
    }
}

fn path_wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

fn shell_execute(owner: HWND, arquivo: &[u16], args: &str, pasta: Option<&Path>) -> Result<()> {
    let args = wz(args);
    let pasta = pasta.map(path_wide).unwrap_or_default();
    let mut op = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        hwnd: owner,
        lpFile: pc(arquivo),
        lpParameters: if args.len() > 1 {
            pc(&args)
        } else {
            PCWSTR::null()
        },
        lpDirectory: if pasta.is_empty() {
            PCWSTR::null()
        } else {
            pc(&pasta)
        },
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut op) }
}

/// Abre uma pasta ou mostra um arquivo selecionado no Finder do WacOS.
pub fn abrir_local(path: &Path) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let finder = exe.with_file_name(crate::nomes::EXE_FINDER);
    let mut cmd = std::process::Command::new(finder);
    if path.is_dir() {
        cmd.arg(path);
    } else if let (true, Some(pasta), Some(nome)) =
        (path.is_file(), path.parent(), path.file_name())
    {
        let mut selecionar = OsString::from("--selecionar=");
        selecionar.push(nome);
        cmd.arg(pasta).arg(selecionar);
    } else {
        return false;
    }
    cmd.spawn().is_ok()
}

fn ext(p: &Path, extensao: &str) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(extensao))
}

fn steam_id(s: &str) -> Option<u32> {
    let (protocolo, resto) = s.split_once("://")?;
    let (verbo, id) = resto.split_once('/')?;
    if !protocolo.eq_ignore_ascii_case("steam")
        || !(verbo.eq_ignore_ascii_case("rungameid") || verbo.eq_ignore_ascii_case("run"))
        || !id.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    id.parse().ok().filter(|id| *id != 0)
}

fn ler_texto(path: &Path, limite: u64) -> Option<String> {
    let mut buf = Vec::new();
    File::open(path)
        .ok()?
        .take(limite + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > limite {
        return None;
    }
    if buf.starts_with(&[0xFF, 0xFE]) {
        return Some(String::from_utf16_lossy(
            &buf[2..]
                .chunks_exact(2)
                .map(|w| u16::from_le_bytes([w[0], w[1]]))
                .collect::<Vec<_>>(),
        ));
    }
    Some(
        String::from_utf8_lossy(&buf)
            .trim_start_matches('\u{feff}')
            .to_owned(),
    )
}

fn ler_url(path: &Path) -> Option<String> {
    let texto = ler_texto(path, 64 * 1024)?;
    let mut internet = false;
    for linha in texto.lines().map(str::trim) {
        if linha.starts_with('[') {
            internet = linha.eq_ignore_ascii_case("[InternetShortcut]");
        } else if let Some((chave, valor)) = linha.split_once('=') {
            if internet && chave.trim().eq_ignore_ascii_case("URL") {
                return Some(valor.trim().to_owned());
            }
        }
    }
    None
}

#[derive(Default)]
pub struct AtalhoLnk {
    pub alvo: String,
    pub aumid: String,
    pub argumentos: String,
    pub pasta: String,
}

pub fn ler_lnk(path: &Path) -> AtalhoLnk {
    unsafe {
        let Ok(sl) = CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER)
        else {
            return AtalhoLnk::default();
        };
        let Ok(pf) = sl.cast::<IPersistFile>() else {
            return AtalhoLnk::default();
        };
        if pf.Load(pc(&path_wide(path)), STGM_READ).is_err() {
            return AtalhoLnk::default();
        }
        let mut buf = [0u16; 32768];
        let alvo = sl
            .GetPath(&mut buf, std::ptr::null_mut(), 0)
            .ok()
            .map(|_| from_w(&buf))
            .unwrap_or_default();
        buf[0] = 0;
        let argumentos = sl
            .GetArguments(&mut buf)
            .ok()
            .map(|_| from_w(&buf))
            .unwrap_or_default();
        buf[0] = 0;
        let pasta = sl
            .GetWorkingDirectory(&mut buf)
            .ok()
            .map(|_| from_w(&buf))
            .unwrap_or_default();
        let aumid = sl
            .cast::<IPropertyStore>()
            .ok()
            .map(|ps| prop_text(&ps, &PKEY_AppUserModel_ID))
            .unwrap_or_default();
        AtalhoLnk {
            alvo,
            aumid,
            argumentos,
            pasta,
        }
    }
}

const REG_UNINSTALL: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
const BASES: [(HKEY, REG_SAM_FLAGS); 3] = [
    (HKEY_CURRENT_USER, REG_SAM_FLAGS(0)),
    (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
    (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
];

struct Chave(HKEY);

impl Drop for Chave {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn abrir_chave(raiz: HKEY, path: &str, view: REG_SAM_FLAGS) -> Option<Chave> {
    let mut chave = HKEY::default();
    unsafe {
        RegOpenKeyExW(raiz, pc(&wz(path)), 0, KEY_READ | view, &mut chave)
            .ok()
            .ok()?;
    }
    Some(Chave(chave))
}

fn reg_texto(raiz: HKEY, path: &str, nome: &str) -> Option<String> {
    let mut buf = [0u16; 32768];
    let mut bytes = (buf.len() * 2) as u32;
    unsafe {
        RegGetValueW(
            raiz,
            pc(&wz(path)),
            pc(&wz(nome)),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
        .ok()
        .ok()?;
    }
    let s = from_w(&buf);
    (!s.is_empty()).then_some(s)
}

fn reg_numero(raiz: HKEY, nome: &str) -> Option<u32> {
    let mut n = 0u32;
    let mut bytes = 4;
    unsafe {
        RegGetValueW(
            raiz,
            PCWSTR::null(),
            pc(&wz(nome)),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut n as *mut u32).cast()),
            Some(&mut bytes),
        )
        .ok()
        .ok()?;
    }
    Some(n)
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        if p.is_null() {
            return None;
        }
        let path = PathBuf::from(p.to_string().unwrap_or_default());
        CoTaskMemFree(Some(p.0.cast()));
        Some(path)
    }
}

fn procurar_url_steam(id: u32) -> Option<PathBuf> {
    for pasta in [FOLDERID_Programs, FOLDERID_CommonPrograms]
        .iter()
        .filter_map(known_folder)
    {
        let mut fila = vec![pasta.join("Steam"), pasta];
        let mut examinadas = 0;
        while let Some(pasta) = fila.pop() {
            if examinadas >= 512 {
                break;
            }
            examinadas += 1;
            let Ok(entries) = fs::read_dir(pasta) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(tipo) = entry.file_type() else {
                    continue;
                };
                let path = entry.path();
                if tipo.is_dir() {
                    use std::os::windows::fs::MetadataExt;
                    if entry
                        .metadata()
                        .is_ok_and(|m| m.file_attributes() & 0x400 == 0)
                    {
                        fila.push(path);
                    }
                } else if tipo.is_file()
                    && ext(&path, "url")
                    && ler_url(&path).as_deref().and_then(steam_id) == Some(id)
                {
                    return Some(path);
                }
            }
        }
    }
    None
}

fn raiz_steam() -> Option<PathBuf> {
    let raiz = PathBuf::from(reg_texto(
        HKEY_CURRENT_USER,
        "Software\\Valve\\Steam",
        "SteamPath",
    )?);
    (raiz.is_absolute() && raiz.join("steam.exe").is_file()).then_some(raiz)
}

fn arquivo_vdf(path: &Path, chave: &str) -> Vec<String> {
    let Some(texto) = ler_texto(path, 8 * 1024 * 1024) else {
        return Vec::new();
    };
    // Pares de strings do VDF: desfaz apenas as sequências que o formato usa dentro das aspas.
    let mut resultado = Vec::new();
    for linha in texto.lines() {
        let mut partes = linha.trim().strip_prefix('"').unwrap_or("").splitn(2, '"');
        if !partes.next().is_some_and(|s| s.eq_ignore_ascii_case(chave)) {
            continue;
        }
        let Some(valor) = partes.next().and_then(|s| s.trim_start().strip_prefix('"')) else {
            continue;
        };
        let mut chars = valor.chars().peekable();
        let mut s = String::new();
        while let Some(c) = chars.next() {
            if c == '"' {
                resultado.push(s);
                break;
            }
            if c == '\\' && matches!(chars.peek(), Some('\\' | '"')) {
                s.push(chars.next().unwrap());
            } else {
                s.push(c);
            }
        }
    }
    resultado
}

fn jogo_steam(id: u32) -> Option<PathBuf> {
    for (raiz, view) in BASES {
        let Some(chave) = abrir_chave(raiz, &format!("{REG_UNINSTALL}\\Steam App {id}"), view)
        else {
            continue;
        };
        let Some(pasta) = reg_texto(chave.0, "", "InstallLocation").map(PathBuf::from) else {
            continue;
        };
        if pasta.is_absolute()
            && pasta.is_dir()
            && pasta
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|n| n.eq_ignore_ascii_case("common"))
            && pasta
                .parent()
                .and_then(Path::parent)
                .and_then(Path::file_name)
                .is_some_and(|n| n.eq_ignore_ascii_case("steamapps"))
        {
            return Some(pasta);
        }
    }
    let raiz = raiz_steam()?;
    let libs = arquivo_vdf(&raiz.join("steamapps\\libraryfolders.vdf"), "path");
    for lib in std::iter::once(raiz)
        .chain(libs.into_iter().map(PathBuf::from))
        .filter(|p| p.is_absolute())
    {
        let apps = lib.join("steamapps");
        let manifesto = apps.join(format!("appmanifest_{id}.acf"));
        if arquivo_vdf(&manifesto, "appid")
            .first()
            .and_then(|n| n.parse().ok())
            != Some(id)
        {
            continue;
        }
        let Some(nome) = arquivo_vdf(&manifesto, "installdir").into_iter().next() else {
            continue;
        };
        let mut partes = Path::new(&nome).components();
        if !matches!(partes.next(), Some(Component::Normal(_))) || partes.next().is_some() {
            continue;
        }
        let pasta = apps.join("common").join(nome);
        if pasta.is_dir() {
            return Some(pasta);
        }
    }
    None
}

fn local_absoluto(p: &Path) -> bool {
    p.is_absolute()
        && matches!(p.components().next(),
        Some(Component::Prefix(prefixo)) if matches!(prefixo.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
}

fn caminho_real(p: &Path) -> Option<PathBuf> {
    if !local_absoluto(p) {
        return None;
    }
    let real = p.canonicalize().ok()?;
    // O prefixo estendido não é aceito por alguns programas e pelo ShellExecute.
    let s = real.to_str()?;
    let p = PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(s));
    local_absoluto(&p).then_some(p)
}

fn dentro(p: &Path, pasta: &Path) -> bool {
    let mut partes = p.components();
    pasta.components().all(|esperada| {
        partes
            .next()
            .is_some_and(|atual| atual.as_os_str().eq_ignore_ascii_case(esperada.as_os_str()))
    })
}

fn mesmo_caminho(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

struct Limites {
    windows: Option<PathBuf>,
    compartilhadas: Vec<PathBuf>,
}

impl Limites {
    fn carregar() -> Self {
        let windows = known_folder(&FOLDERID_Windows).and_then(|p| caminho_real(&p));
        let compartilhadas = [
            FOLDERID_ProgramFiles,
            FOLDERID_ProgramFilesX86,
            FOLDERID_ProgramFilesCommon,
            FOLDERID_ProgramFilesCommonX86,
            FOLDERID_ProgramData,
            FOLDERID_UserProfiles,
            FOLDERID_Profile,
            FOLDERID_LocalAppData,
            FOLDERID_RoamingAppData,
            FOLDERID_Desktop,
            FOLDERID_Documents,
            FOLDERID_Downloads,
            FOLDERID_UserProgramFiles,
            FOLDERID_Programs,
            FOLDERID_CommonPrograms,
            FOLDERID_StartMenu,
            FOLDERID_SavedGames,
            FOLDERID_Games,
        ]
        .iter()
        .filter_map(known_folder)
        .filter_map(|p| caminho_real(&p))
        .collect();
        Self {
            windows,
            compartilhadas,
        }
    }

    fn pasta_de_app(&self, p: &Path) -> bool {
        if !p.is_dir()
            || p.parent().is_none_or(|pai| pai.parent().is_none())
            || self
                .windows
                .as_deref()
                .is_none_or(|win| dentro(p, win) || dentro(win, p))
            || self.compartilhadas.iter().any(|c| dentro(c, p))
        {
            return false;
        }
        let pastas_comuns = [
            "apps",
            "applications",
            "programs",
            "programmes",
            "jeux",
            "games",
            "emulators",
            "portableapps",
            "portable",
            "tools",
            "outils",
            "software",
            "logiciels",
            "downloads",
            "steamlibrary",
            "epic games",
            "gog games",
            "ea games",
            "xboxgames",
            "ubisoft games",
        ];
        !p.file_name().is_none_or(|n| {
            pastas_comuns
                .iter()
                .any(|&comum| n.eq_ignore_ascii_case(comum))
        }) && !p.components().any(|c| {
            ["steamapps", "windowsapps"]
                .iter()
                .any(|&loja| c.as_os_str().eq_ignore_ascii_case(loja))
        })
    }
}

fn dividir_comando(texto: &str) -> Option<(&str, &str)> {
    let texto = texto.trim();
    if let Some(aspas) = texto.strip_prefix('"') {
        let (arquivo, args) = aspas.split_once('"')?;
        if !args.is_empty() && !args.starts_with(char::is_whitespace) {
            return None;
        }
        return Some((arquivo, args.trim_start()));
    }
    let fim = texto
        .to_ascii_lowercase()
        .match_indices(".exe")
        .map(|(i, _)| i + 4)
        .find(|&i| i == texto.len() || texto[i..].starts_with(char::is_whitespace))?;
    Some((&texto[..fim], texto[fim..].trim_start()))
}

fn produto_msi(sub: &str) -> Option<String> {
    let core = sub.strip_prefix('{')?.strip_suffix('}')?;
    let b = core.as_bytes();
    if b.len() != 36
        || !b.iter().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
    {
        return None;
    }
    Some(sub.to_ascii_uppercase())
}

pub fn interpretador(p: &Path) -> bool {
    let Some(nome) = p.file_stem().and_then(|n| n.to_str()) else {
        return true;
    };
    let nome = nome.to_ascii_lowercase();
    [
        "cmd",
        "command",
        "powershell",
        "powershell_ise",
        "pwsh",
        "wscript",
        "cscript",
        "rundll32",
        "regsvr32",
        "mshta",
        "msiexec",
        "bash",
        "sh",
        "zsh",
        "wsl",
        "node",
        "perl",
        "ruby",
        "java",
        "javaw",
        "explorer",
        "start",
        "forfiles",
        "taskeng",
    ]
    .contains(&nome.as_str())
        || nome.starts_with("python")
}

fn desinstalador_registrado(chave: HKEY, produto: &str, pasta: &Path) -> Option<Acao> {
    if reg_numero(chave, "WindowsInstaller") == Some(1) {
        return produto_msi(produto).map(Acao::Msi);
    }
    let texto = reg_texto(chave, "", "UninstallString")?;
    let (programa, args) = dividir_comando(&texto)?;
    let caminho = caminho_real(Path::new(programa))?;
    if !caminho.is_file()
        || !ext(&caminho, "exe")
        || interpretador(&caminho)
        || !dentro(&caminho, pasta)
    {
        return None;
    }
    Some(Acao::Registrada(caminho, args.to_string()))
}

fn caminho_icone(s: &str) -> &str {
    s.rsplit_once(',')
        .filter(|(_, recurso)| recurso.trim().parse::<i32>().is_ok())
        .map_or(s, |(p, _)| p)
        .trim()
        .trim_matches('"')
}

fn plano_registrado(exe: &Path) -> Option<Acao> {
    let exe = caminho_real(exe)?;
    if !exe.is_file() || !ext(&exe, "exe") {
        return None;
    }
    let limites = Limites::carregar();
    let pasta_exe = exe.parent().filter(|p| limites.pasta_de_app(p))?;
    let mut melhor = (false, 0usize);
    let mut planos = Vec::new();
    for (raiz, view) in BASES {
        let Some(base) = abrir_chave(raiz, REG_UNINSTALL, view) else {
            continue;
        };
        let mut i = 0;
        loop {
            let mut buf = [0u16; 256];
            let mut n = buf.len() as u32;
            let r = unsafe {
                RegEnumKeyExW(
                    base.0,
                    i,
                    PWSTR(buf.as_mut_ptr()),
                    &mut n,
                    None,
                    PWSTR::null(),
                    None,
                    None,
                )
            };
            if r != ERROR_SUCCESS && r != ERROR_MORE_DATA {
                break;
            }
            i += 1;
            if r != ERROR_SUCCESS {
                continue;
            }
            let sub = String::from_utf16_lossy(&buf[..n as usize]);
            let Some(chave) = abrir_chave(base.0, &sub, REG_SAM_FLAGS(0)) else {
                continue;
            };
            let k = chave.0;
            if reg_numero(k, "SystemComponent") == Some(1)
                || reg_numero(k, "NoRemove") == Some(1)
                || reg_texto(k, "", "ParentKeyName").is_some()
                || reg_texto(k, "", "DisplayName").is_none()
            {
                continue;
            }
            let diretorio = reg_texto(k, "", "InstallLocation")
                .and_then(|s| caminho_real(Path::new(s.trim().trim_matches('"'))))
                .filter(|p| limites.pasta_de_app(p) && dentro(&exe, p));
            let icone = reg_texto(k, "", "DisplayIcon")
                .and_then(|s| caminho_real(Path::new(caminho_icone(&s))));
            let icone_exato = icone.as_deref().is_some_and(|p| mesmo_caminho(p, &exe));
            if !icone_exato && diretorio.is_none() {
                continue;
            }
            let pasta = diretorio.as_deref().unwrap_or(pasta_exe);
            let forca = (icone_exato, pasta.components().count());
            if forca < melhor {
                continue;
            }
            if forca > melhor {
                melhor = forca;
                planos.clear();
            }
            let plano = desinstalador_registrado(k, &sub, pasta);
            if !planos.contains(&plano) {
                planos.push(plano);
            }
        }
    }
    if planos.len() == 1 {
        planos.pop().flatten()
    } else {
        None
    }
}

fn caminho_shell(i: &IShellItem, tipo: SIGDN) -> Option<String> {
    unsafe {
        let p = i.GetDisplayName(tipo).ok()?;
        if p.is_null() {
            return None;
        }
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0.cast()));
        s.filter(|s| !s.is_empty())
    }
}

fn item_apps_folder(s: &str) -> Option<(String, IShellItem)> {
    let s = s.trim();
    let prefixo = "shell:AppsFolder\\";
    let nome = if s
        .get(..prefixo.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(prefixo))
    {
        &s[prefixo.len()..]
    } else {
        s
    };
    let simples = !nome.is_empty()
        && nome
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-' | b'!'));
    let relativo = nome.split_once('\\').is_some_and(|(id, caminho)| {
        produto_msi(id).is_some()
            && caminho
                .split('\\')
                .all(|parte| !parte.is_empty() && parte != "." && parte != "..")
            && !caminho.contains(['/', ':', '\0'])
    });
    if !simples && !relativo && steam_id(nome).is_none() {
        return None;
    }
    let parsing = format!("{prefixo}{nome}");
    let corresponde = |i: &IShellItem| {
        caminho_shell(i, SIGDN_PARENTRELATIVEPARSING).is_some_and(|p| p.eq_ignore_ascii_case(nome))
    };
    unsafe {
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(pc(&wz(&parsing)), None) {
            if corresponde(&item) {
                return Some((parsing, item));
            }
        }
        // Alguns identificadores (GUID conhecido + caminho relativo) são nomes do filho no
        // AppsFolder, mas não são aceitos pelo analisador de caminhos do Shell.
        let pasta: IShellItem = SHCreateItemFromParsingName(w!("shell:AppsFolder"), None).ok()?;
        let itens: IEnumShellItems = pasta.BindToHandler(None, &BHID_EnumItems).ok()?;
        let mut buf = [None];
        while itens.Next(&mut buf, None).is_ok() {
            let item = buf[0].take()?;
            if corresponde(&item) {
                return Some((
                    caminho_shell(&item, SIGDN_DESKTOPABSOLUTEPARSING).unwrap_or(parsing),
                    item,
                ));
            }
        }
        None
    }
}

pub fn parsing_apps_folder(target: &str) -> Option<String> {
    item_apps_folder(target).map(|(parsing, _)| parsing)
}

fn pidl_valido(dados: &[u8]) -> bool {
    let mut pos = 0;
    while let Some(bytes) = dados.get(pos..pos + 2) {
        let tamanho = u16::from_le_bytes([bytes[0], bytes[1]]) as usize;
        if tamanho == 0 {
            return pos != 0 && pos + 2 == dados.len();
        }
        if tamanho < 2 {
            return false;
        }
        pos += tamanho;
    }
    false
}

fn melhor_atalho(item: &IShellItem) -> Option<PathBuf> {
    static CHAVE: std::sync::OnceLock<Option<PROPERTYKEY>> = std::sync::OnceLock::new();
    let chave = CHAVE
        .get_or_init(|| unsafe {
            let mut chave = PROPERTYKEY::default();
            PSGetPropertyKeyFromName(w!("System.AppUserModel.BestShortcut"), &mut chave).ok()?;
            Some(chave)
        })
        .as_ref()?;
    let item: IShellItem2 = item.cast().ok()?;
    unsafe {
        let prop = item.GetProperty(chave).ok()?;
        if prop.as_raw().Anonymous.Anonymous.vt != (VT_VECTOR | VT_UI1).0 {
            return None;
        }
        let bytes = PropVariantGetElementCount(&prop);
        if !(4..=65_536).contains(&bytes) {
            return None;
        }
        let mut pidl = vec![0u16; (bytes as usize).div_ceil(2)];
        PropVariantToBuffer(&prop, pidl.as_mut_ptr().cast(), bytes).ok()?;
        if !pidl_valido(std::slice::from_raw_parts(
            pidl.as_ptr().cast(),
            bytes as usize,
        )) {
            return None;
        }
        let mut caminho = [0u16; 32_768];
        if !SHGetPathFromIDListEx(pidl.as_ptr().cast(), &mut caminho, GPFIDL_DEFAULT).as_bool() {
            return None;
        }
        let p = PathBuf::from(from_w(&caminho));
        if ext(&p, "lnk") || ext(&p, "url") {
            arquivo_existente(&p)
        } else {
            None
        }
    }
}

fn arquivo_existente(p: &Path) -> Option<PathBuf> {
    (p.is_absolute() && (p.is_file() || p.is_dir())).then(|| p.to_path_buf())
}

pub fn pasta_do_pacote(familia: &str) -> Option<PathBuf> {
    let familia = wz(familia);
    unsafe {
        let (mut n, mut buf) = (0, 0);
        let _ = GetPackagesByPackageFamily(pc(&familia), &mut n, None, &mut buf, PWSTR::null());
        if n == 0 || buf == 0 {
            return None;
        }
        let mut nomes = vec![PWSTR::null(); n as usize];
        let mut b = vec![0u16; buf as usize];
        if GetPackagesByPackageFamily(
            pc(&familia),
            &mut n,
            Some(nomes.as_mut_ptr()),
            &mut buf,
            PWSTR(b.as_mut_ptr()),
        )
        .is_err()
            || n == 0
        {
            return None;
        }
        let mut len = 0;
        let nome = PCWSTR(nomes[0].0);
        let _ = GetPackagePathByFullName(nome, &mut len, PWSTR::null());
        if len == 0 {
            return None;
        }
        let mut p = vec![0u16; len as usize];
        if GetPackagePathByFullName(nome, &mut len, PWSTR(p.as_mut_ptr())).is_err() {
            return None;
        }
        Some(PathBuf::from(from_w(&p)))
    }
}

/// Aceita o caminho físico ou o nome de análise que vem do AppsFolder.
pub fn resolver(path: &Path, aumid: Option<&str>) -> AppResolvido {
    resolver_app(path, aumid, None)
}

/// Resolve apenas a localização para o Dock, cujo executável observado pode ser um hospedeiro.
pub fn local_no_finder(path: &Path, aumid: Option<&str>, exe: &Path) -> Option<PathBuf> {
    let app = resolver_app(path, aumid, Some(exe));
    app.cible.or(app.raccourci)
}

pub fn hospedeiro_do_app(path: &Path) -> bool {
    path.file_name().is_some_and(|nome| {
        [
            "ApplicationFrameHost.exe",
            "WWAHost.exe",
            "RuntimeBroker.exe",
            "dllhost.exe",
            "LaunchWinApp.exe",
        ]
        .iter()
        .any(|host| nome.eq_ignore_ascii_case(host))
    })
}

fn resolver_app(path: &Path, aumid: Option<&str>, exe_dock: Option<&Path>) -> AppResolvido {
    let raw = path.to_string_lossy();
    let mut atalho = arquivo_existente(path).filter(|p| ext(p, "lnk") || ext(p, "url"));
    let mut lnk = atalho
        .as_deref()
        .filter(|p| ext(p, "lnk"))
        .map(ler_lnk)
        .unwrap_or_default();
    let item = aumid
        .and_then(item_apps_folder)
        .or_else(|| {
            if lnk.aumid.is_empty() {
                None
            } else {
                item_apps_folder(&lnk.aumid)
            }
        })
        .or_else(|| item_apps_folder(&raw));
    let shell_path = item
        .as_ref()
        .and_then(|(_, i)| caminho_shell(i, SIGDN_FILESYSPATH))
        .map(PathBuf::from);
    if atalho.is_none() {
        atalho = item
            .as_ref()
            .and_then(|(_, i)| melhor_atalho(i))
            .or_else(|| {
                shell_path
                    .as_deref()
                    .filter(|p| ext(p, "lnk") || ext(p, "url"))
                    .and_then(arquivo_existente)
            });
        if let Some(p) = atalho.as_deref().filter(|p| ext(p, "lnk")) {
            lnk = ler_lnk(p);
        }
    }
    let url = atalho
        .as_deref()
        .filter(|p| ext(p, "url"))
        .and_then(ler_url);
    let shell_target = item.as_ref().and_then(|(_, i)| {
        let i: IShellItem2 = i.cast().ok()?;
        let s = unsafe { i.GetString(&PKEY_Link_TargetParsingPath).ok()? };
        if s.is_null() {
            return None;
        }
        let texto = unsafe { s.to_string().ok() };
        unsafe {
            CoTaskMemFree(Some(s.0.cast()));
        }
        texto
    });
    let steam = [
        Some(raw.as_ref()),
        aumid,
        url.as_deref(),
        shell_target.as_deref(),
        Some(&lnk.alvo),
    ]
    .into_iter()
    .flatten()
    .find_map(steam_id)
    .or_else(|| {
        let alvo = caminho_real(Path::new(&lnk.alvo))?;
        let steam = caminho_real(&raiz_steam()?.join("steam.exe"))?;
        if !mesmo_caminho(&alvo, &steam) {
            return None;
        }
        let mut args = lnk.argumentos.split_whitespace();
        if !args.next()?.eq_ignore_ascii_case("-applaunch") {
            return None;
        }
        args.next()?.parse().ok().filter(|id| *id != 0)
    });
    if let Some(id) = steam {
        let pasta = jogo_steam(id);
        let desinstalacao = if exe_dock.is_none() {
            pasta.as_ref().map(|_| PlanoDesinstalacao(Acao::Steam(id)))
        } else {
            None
        };
        let raccourci = if exe_dock.is_some() && pasta.is_some() {
            atalho
        } else {
            atalho.or_else(|| procurar_url_steam(id))
        };
        return AppResolvido {
            raccourci,
            cible: pasta,
            desinstalacao,
        };
    }
    let destino = [
        Some(Path::new(&lnk.alvo)),
        shell_target.as_deref().map(Path::new),
        Some(path),
        shell_path.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|p| !ext(p, "lnk") && !ext(p, "url"))
    .filter(|p| {
        exe_dock.is_none()
            || (!hospedeiro_do_app(p)
                && (*p == path
                    || (*p == Path::new(&lnk.alvo) && lnk.argumentos.is_empty())
                    || !ext(p, "exe")
                    || !interpretador(p)))
    })
    .find_map(arquivo_existente);
    if let Some(exe) = exe_dock {
        let destino = destino
            .or_else(|| {
                // Um atalho inválido ou indireto não dá uma identidade confiável ao processo.
                if ext(path, "lnk")
                    || ext(path, "url")
                    || hospedeiro_do_app(exe)
                    || !ext(exe, "exe")
                    || interpretador(exe)
                {
                    return None;
                }
                arquivo_existente(exe)
            })
            .or_else(|| {
                let (familia, _) = aumid.unwrap_or(&lnk.aumid).split_once('!')?;
                pasta_do_pacote(familia).filter(|p| p.is_absolute() && p.is_dir())
            });
        return AppResolvido {
            raccourci: atalho,
            cible: destino,
            desinstalacao: None,
        };
    }
    let desinstalacao = destino
        .as_deref()
        .filter(|p| ext(p, "exe"))
        .and_then(plano_registrado)
        .or_else(|| {
            item.and_then(|(parsing, _)| {
                crate::ctxmenu::tem_verbo(&parsing, "uninstall")
                    .then_some(Acao::VerboWindows(parsing))
            })
        })
        .map(PlanoDesinstalacao);
    AppResolvido {
        raccourci: atalho,
        cible: destino,
        desinstalacao,
    }
}

pub fn resolver_jogo(launch: Option<&str>, exe: Option<&Path>, install_dir: &Path) -> AppResolvido {
    let mut app = resolver(launch.map(Path::new).or(exe).unwrap_or(install_dir), None);
    if launch.and_then(steam_id).is_none()
        && !matches!(&app.desinstalacao, Some(PlanoDesinstalacao(Acao::Steam(_))))
    {
        if app.desinstalacao.is_none() {
            app.desinstalacao = exe.and_then(plano_registrado).map(PlanoDesinstalacao);
        }
        if install_dir.is_absolute() && install_dir.is_dir() {
            app.cible = Some(install_dir.to_path_buf());
        } else if app.cible.is_none() {
            app.cible = exe.and_then(arquivo_existente);
        }
    }
    app
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jogo_local_so_aceita_executavel_na_raiz_propria() {
        let root = std::env::temp_dir().join(format!("wacos-game-plan-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let app = root.join("Game.exe");
        fs::write(&app, []).unwrap();
        let plan = plano_jogo_local(&root, &app).unwrap();
        assert_eq!(plan.pasta_para_reciclar(), caminho_real(&root).as_deref());
        assert!(plano_jogo_local(&root, &std::env::current_exe().unwrap()).is_none());
        assert!(plano_jogo_local(root.parent().unwrap().ancestors().last().unwrap(), &app).is_none());
        fs::remove_file(app).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn jogo_local_prefere_desinstalador_na_raiz() {
        let root = std::env::temp_dir().join(format!("wacos-uninstaller-test-{}", std::process::id()));
        let redist = root.join("_CommonRedist");
        fs::create_dir_all(&redist).unwrap();
        let app = root.join("Game.exe");
        let bundled = redist.join("uninstall.exe");
        fs::write(&app, [0; 8]).unwrap();
        fs::write(&bundled, [0; 16]).unwrap();
        assert!(plano_jogo_local(&root, &app).unwrap().pasta_para_reciclar().is_some());
        assert_eq!(validar_pasta_para_remocao(&root, &app).unwrap(), 24);

        for nome in ["uninstall.exe", "unins000.exe"] {
            let uninstaller = root.join(nome);
            fs::write(&uninstaller, []).unwrap();
            let plano = plano_jogo_local(&root, &app).unwrap();
            assert_eq!(plano.0, Acao::Local(caminho_real(&uninstaller).unwrap()));
            assert_eq!(plano_desinstalador_local(&root, &app).unwrap().0, plano.0);
            fs::remove_file(uninstaller).unwrap();
        }

        fs::remove_file(bundled).unwrap();
        fs::remove_file(app).unwrap();
        fs::remove_dir(redist).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    #[ignore = "verificação da Lixeira com um diretório de teste descartável"]
    fn recicla_apenas_amostra_descartavel() {
        let root = std::env::temp_dir().join(format!("wacos-recycle-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let exe = root.join("Test.exe");
        fs::write(&exe, []).unwrap();
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let result = plano_jogo_local(&root, &exe).unwrap().executar(HWND::default());
        unsafe { CoUninitialize() };
        if result.is_err() && exe.exists() {
            fs::remove_file(exe).unwrap();
            fs::remove_dir(&root).unwrap();
        }
        result.unwrap();
        assert!(!root.exists());
    }

    #[test]
    fn dock_revela_executavel_sem_confundir_o_processo_de_um_atalho() {
        let exe = std::env::current_exe().unwrap();
        assert_eq!(local_no_finder(&exe, None, &exe), Some(exe.clone()));
        assert_eq!(local_no_finder(Path::new("atalho.lnk"), None, &exe), None);
        assert_eq!(local_no_finder(Path::new("atalho.url"), None, &exe), None);
        assert!(hospedeiro_do_app(Path::new(
            r"C:\Windows\System32\ApplicationFrameHost.EXE"
        )));
        assert!(!hospedeiro_do_app(Path::new(
            r"C:\Windows\System32\notepad.exe"
        )));
    }

    #[test]
    fn identidade_steam_sem_argumentos_extras() {
        assert_eq!(steam_id("steam://rungameid/4162040"), Some(4162040));
        assert_eq!(steam_id("STEAM://run/20"), Some(20));
        for uri in [
            "steam://uninstall/20",
            "http://run/20",
            "steam://run/0",
            "steam://run/12?x",
            "steam://run/+7",
        ] {
            assert_eq!(steam_id(uri), None, "{uri}");
        }
    }

    #[test]
    fn separa_executavel_e_argumentos_sem_shell() {
        assert_eq!(
            dividir_comando(r#""C:\Apps\Outil Français\uninstall.exe" /remove"#),
            Some((r"C:\Apps\Outil Français\uninstall.exe", "/remove"))
        );
        assert_eq!(
            dividir_comando(r"C:\Apps\Démo\unins.exe /u"),
            Some((r"C:\Apps\Démo\unins.exe", "/u"))
        );
        assert_eq!(dividir_comando(r#""C:\delete.exe"/x"#), None);
        assert_eq!(dividir_comando(r#""C:\delete.exe"#), None);
        assert!(interpretador(Path::new(r"C:\Windows\System32\CMD.EXE")));
        assert!(interpretador(Path::new(r"C:\Apps\python3.exe")));
        assert!(produto_msi("{6D809377-6AF0-444B-8957-A3773F02200E}").is_some());
        assert!(produto_msi("{6D809377-6AF0-444B-8957-A3773F02200E} /quiet").is_none());
    }

    #[test]
    fn caminhos_por_componentes_e_pidl_limitado() {
        assert!(dentro(
            Path::new(r"C:\APPS\Une app\app.exe"),
            Path::new(r"c:\apps\une app")
        ));
        assert!(!dentro(
            Path::new(r"C:\apps\App Different\app.exe"),
            Path::new(r"C:\apps\App")
        ));
        assert!(pidl_valido(&[4, 0, 0xfe, 0x13, 0, 0]));
        for pidl in [
            &[][..],
            &[0, 0],
            &[1, 0, 0],
            &[4, 0, 0],
            &[3, 0, 0xff, 0, 0, 0x10],
        ] {
            assert!(!pidl_valido(pidl));
        }
    }

    #[test]
    #[ignore = "verificação de leitura no AppsFolder desta sessão Windows"]
    fn app_real() {
        let id = std::env::var("WACOS_TEST_APP_ID").expect("ID do AppsFolder");
        let esperado = std::env::var_os("WACOS_TEST_APP_SHORTCUT").map(PathBuf::from);
        let alvo = std::env::var_os("WACOS_TEST_APP_TARGET").map(PathBuf::from);
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
        }
        let app = resolver(Path::new(&id), Some(&id));
        println!(
            "atalho: {:?}\nalvo: {:?}\nplano: {:?}",
            app.raccourci, app.cible, app.desinstalacao
        );
        if let Some(esperado) = esperado {
            assert_eq!(
                app.raccourci.as_deref().and_then(Path::file_name),
                esperado.file_name()
            );
        }
        if let Some(alvo) = alvo {
            assert_eq!(app.cible.as_deref(), Some(alvo.as_path()));
        }
        if let Some(id) = steam_id(&id) {
            assert_eq!(app.desinstalacao.map(|p| p.0), Some(Acao::Steam(id)));
        }
        unsafe {
            CoUninitialize();
        }
    }
}
