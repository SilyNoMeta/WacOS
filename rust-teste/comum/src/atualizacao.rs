use std::io;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const UPSTREAM_RELEASES_URL: &str = "https://github.com/renzyxx/WacOS/releases/latest";

const SCRIPT_MARKER: &str = "# WACOS_FORK_UPDATER_V1";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Estado {
    Disponivel,
    Atual,
    SemVersao,
    Desconhecido,
    #[default]
    Erro,
}

impl Estado {
    fn parse(value: &str) -> Self {
        match value {
            "available" => Self::Disponivel,
            "current" => Self::Atual,
            "none" => Self::SemVersao,
            "unknown" => Self::Desconhecido,
            _ => Self::Erro,
        }
    }
}

#[derive(Clone, Default)]
pub struct Conferencia {
    pub fork: Estado,
    pub atual: String,
    pub mais_recente: String,
    pub novo: String,
    pub data: String,
    pub erro: String,
    pub mudancas: Vec<String>,
    pub upstream: Estado,
    pub upstream_atual: String,
    pub upstream_mais_recente: String,
    pub upstream_url: String,
    pub upstream_erro: String,
}

impl Conferencia {
    pub fn parse(&mut self, saida: &str) {
        for linha in saida.lines() {
            let Some((chave, valor)) = linha.trim_start_matches('\u{feff}').split_once('=') else {
                continue;
            };
            match chave {
                "fork_status" => self.fork = Estado::parse(valor),
                "atual" if !valor.is_empty() => self.atual = valor.into(),
                "fork_latest" => self.mais_recente = valor.into(),
                "novo" => self.novo = valor.into(),
                "data" => self.data = valor.into(),
                "erro" => self.erro = valor.into(),
                "commit" => self.mudancas.push(valor.into()),
                "upstream_status" => self.upstream = Estado::parse(valor),
                "upstream_current" => self.upstream_atual = valor.into(),
                "upstream_latest" => self.upstream_mais_recente = valor.into(),
                "upstream_url" => self.upstream_url = valor.into(),
                "upstream_error" => self.upstream_erro = valor.into(),
                _ => {}
            }
        }
        if self.mais_recente.is_empty() {
            self.mais_recente.clone_from(&self.novo);
        }
    }

    pub fn upstream_url(&self) -> &str {
        let prefixo = "https://github.com/renzyxx/WacOS/releases/tag/";
        if self.upstream_url.strip_prefix(prefixo).is_some_and(|tag| {
            !tag.is_empty()
                && tag
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"%-._~".contains(&c))
        }) {
            &self.upstream_url
        } else {
            UPSTREAM_RELEASES_URL
        }
    }

    pub fn instalavel(&self) -> bool {
        self.fork == Estado::Disponivel
            && self.erro.is_empty()
            && !self.novo.is_empty()
            && self.novo != self.atual
    }
}

fn script() -> io::Result<PathBuf> {
    let bin = crate::exe_dir();
    let raiz = bin
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "WacOS"))?;
    let script = raiz.join("tools").join("atualizar-github.ps1");
    let texto = std::fs::read_to_string(&script)?;
    if texto
        .lines()
        .any(|linha| linha.trim_start_matches('\u{feff}') == SCRIPT_MARKER)
    {
        Ok(script)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "WACOS_FORK_UPDATER_V1",
        ))
    }
}

fn comando() -> io::Result<Command> {
    let mut comando = Command::new("powershell.exe");
    comando.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]);
    comando.arg(script()?);
    Ok(comando)
}

pub fn conferir() -> Conferencia {
    let bin = crate::exe_dir();
    let versao = std::fs::read_to_string(bin.join("versao.txt")).unwrap_or_default();
    let mut resultado = Conferencia {
        atual: versao
            .trim_start_matches('\u{feff}')
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .into(),
        ..Default::default()
    };
    let Ok(mut comando) = comando() else {
        return resultado;
    };
    let instante = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let arquivo = std::env::temp_dir().join(format!(
        "wacos-update-{}-{instante}.txt",
        std::process::id()
    ));
    let Ok(mut filho) = comando
        .arg("-Verificar")
        .arg("-Saida")
        .arg(&arquivo)
        .arg("-Bin")
        .arg(bin)
        .creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS)
        .spawn()
    else {
        return resultado;
    };
    let limite = Instant::now() + Duration::from_secs(60);
    loop {
        match filho.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < limite => std::thread::sleep(Duration::from_millis(250)),
            _ => {
                let _ = filho.kill();
                let _ = filho.wait();
                break;
            }
        }
    }
    if let Ok(bytes) = std::fs::read(&arquivo) {
        resultado.parse(&String::from_utf8_lossy(&bytes));
    }
    let _ = std::fs::remove_file(arquivo);
    resultado
}

pub fn instalar(versao: &str, mostrar: bool) -> io::Result<Child> {
    let mut comando = comando()?;
    comando
        .arg("-Bin")
        .arg(crate::exe_dir())
        .arg("-VersaoEsperada")
        .arg(versao);
    comando.creation_flags(if mostrar {
        CREATE_NEW_CONSOLE
    } else {
        CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS
    });
    comando.spawn()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstream_advisory_survives_fork_failure() {
        let mut resultado = Conferencia::default();
        resultado.parse("\u{feff}fork_status=error\r\nupstream_status=available\r\nupstream_latest=build-40\r\n");
        assert!(!resultado.instalavel());
        assert!(resultado.upstream == Estado::Disponivel);
        assert_eq!(resultado.upstream_mais_recente, "build-40");
    }

    #[test]
    fn legacy_script_output_and_upstream_tag_cannot_enable_installation() {
        let mut resultado = Conferencia::default();
        resultado.parse(
            "atual=build-38\nnovo=build-40\nupstream_status=available\nupstream_latest=build-40\n",
        );
        assert!(!resultado.instalavel());
    }

    #[test]
    fn fork_release_survives_upstream_failure() {
        let mut resultado = Conferencia::default();
        resultado.parse("atual=build-38\nfork_status=available\nnovo=build-39\ncommit=Fix issue #42\nupstream_status=error\n");
        assert!(resultado.instalavel());
        assert_eq!(resultado.mudancas, ["Fix issue #42"]);
        assert!(resultado.upstream == Estado::Erro);
    }
}
