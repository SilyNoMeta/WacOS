//! Amostras do computador usadas pelos medidores da barra de menus.

use std::{ffi::c_void, ptr, slice, time::Instant};

use comum::energia::ImpactoEnergetico;
use comum::windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, MIB_IF_TABLE2,
};
use comum::windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;

use comum::windows::core::{w, PCWSTR};
use comum::windows::Win32::Foundation::LUID;
use comum::windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
};
use comum::windows::Win32::System::Performance::*;
use comum::windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use comum::windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use std::collections::{BTreeMap, HashMap};
use std::mem::{size_of, MaybeUninit};

#[derive(Default)]
pub struct MedidoresAmostras {
    rede: Option<AmostraRede>,
    energia: ImpactoEnergetico,
}

pub struct Amostras {
    pub rede: Option<TaxasRede>,
    pub energia: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TaxasRede {
    pub download: f64,
    pub upload: f64,
}

impl MedidoresAmostras {
    pub fn atualizar(&mut self, rede: bool, energia: bool) -> Amostras {
        let anterior = std::mem::take(&mut self.rede);
        self.rede = rede.then(AmostraRede::ler).flatten();
        let rede = self
            .rede
            .as_ref()
            .zip(anterior.as_ref())
            .and_then(|(atual, anterior)| atual.taxas(anterior));
        if !energia {
            self.energia = ImpactoEnergetico::default();
        }
        Amostras {
            rede,
            energia: energia.then(|| self.energia.atualizar()).flatten(),
        }
    }
}

struct AmostraRede {
    instante: Instant,
    contadores: Vec<Contadores>,
}

struct Contadores {
    luid: u64,
    recebidos: u64,
    enviados: u64,
    nome: String,
}

impl AmostraRede {
    fn ler() -> Option<Self> {
        unsafe {
            let mut tabela: *mut MIB_IF_TABLE2 = ptr::null_mut();
            if GetIfTable2(&mut tabela).is_err() || tabela.is_null() {
                return None;
            }
            let instante = Instant::now();
            let linhas = slice::from_raw_parts(
                ptr::addr_of!((*tabela).Table).cast(),
                (*tabela).NumEntries as usize,
            );
            let contadores = linhas
                .iter()
                .filter_map(
                    |linha: &comum::windows::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2| {
                        // Bits 0 e 1: HardwareInterface e FilterInterface.
                        let flags = linha.InterfaceAndOperStatusFlags._bitfield;
                        (flags & 0b11 == 0b01
                            && linha.OperStatus == IfOperStatusUp
                            && linha.Type != IF_TYPE_SOFTWARE_LOOPBACK)
                            .then(|| Contadores {
                                luid: linha.InterfaceLuid.Value,
                                recebidos: linha.InOctets,
                                enviados: linha.OutOctets,
                                nome: String::from_utf16_lossy(
                                    &linha.Alias[..linha
                                        .Alias
                                        .iter()
                                        .position(|&c| c == 0)
                                        .unwrap_or(linha.Alias.len())],
                                ),
                            })
                    },
                )
                .collect();
            FreeMibTable(tabela.cast::<c_void>());
            Some(Self {
                instante,
                contadores,
            })
        }
    }

    fn taxas(&self, anterior: &Self) -> Option<TaxasRede> {
        let segundos = self
            .instante
            .duration_since(anterior.instante)
            .as_secs_f64();
        if segundos == 0.0 {
            return None;
        }
        let mut taxas = TaxasRede::default();
        // Compare por interface para descartar saltos ao conectar, remover ou reiniciar adaptadores.
        for atual in &self.contadores {
            if let Some(antigo) = anterior.contadores.iter().find(|c| c.luid == atual.luid) {
                taxas.download +=
                    atual.recebidos.saturating_sub(antigo.recebidos) as f64 / segundos;
                taxas.upload += atual.enviados.saturating_sub(antigo.enviados) as f64 / segundos;
            }
        }
        Some(taxas)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Detalhes {
    pub cpu: Option<f64>,
    pub gpu: Option<f64>,
    pub memoria: Option<f64>,
    pub energia: Option<f64>,
    pub temperatura: Option<f64>,
    pub clock: Option<f64>,
    pub gpu_clock: Option<f64>,
    pub gpu_nome: Option<String>,
    pub vram_usada: Option<u64>,
    pub vram_total: Option<u64>,
    pub memoria_usada: Option<u64>,
    pub memoria_total: Option<u64>,
    pub memoria_disponivel: Option<u64>,
    pub memoria_cache: Option<u64>,
    pub memoria_comprometida: Option<u64>,
    pub disco_leitura: Option<f64>,
    pub disco_escrita: Option<f64>,
    pub disco_atividade: Option<f64>,
    pub disco_latencia: Option<f64>,
    pub rede: Option<TaxasRede>,
    pub rede_total_recebido: Option<u64>,
    pub rede_total_enviado: Option<u64>,
    pub rede_interfaces: Vec<String>,
    pub nucleos: Vec<(String, f64)>,
    pub discos: Vec<Disco>,
    pub processos_cpu: Vec<Processo>,
    pub processos_gpu: Vec<Processo>,
    pub processos_memoria: Vec<Processo>,
    pub processos_disco: Vec<Processo>,
    pub processos_energia: Vec<Processo>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Disco {
    pub nome: String,
    pub atividade: Option<f64>,
    pub leitura: Option<f64>,
    pub escrita: Option<f64>,
    pub latencia_leitura: Option<f64>,
    pub latencia_escrita: Option<f64>,
    pub latencia: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Processo {
    pub nome: String,
    pub valor: f64,
}

#[derive(Default)]
pub struct MedidoresDetalhes {
    consulta: Option<ConsultaDetalhes>,
    tentativa: Option<Instant>,
    rede: Option<AmostraRede>,
    gpu: Vec<Gpu>,
    processos: Option<ConsultaProcessos>,
}

struct ConsultaDetalhes {
    consulta: Consulta,
    cpu: isize,
    nucleos: isize,
    clock: isize,
    motores: isize,
    vram: isize,
    discos: [isize; 6],
    disco_total: [isize; 4],
}

#[derive(Default)]
struct ConsultaProcessos {
    buffer: Vec<u64>,
    anteriores: HashMap<u32, (i64, i64, i64)>,
    instante: Option<Instant>,
}

// Campos de SYSTEM_PROCESS_INFORMATION, a mesma fonte do Monitor de Atividade.
#[repr(C)]
struct ProcessoSistema {
    proximo: u32,
    threads: u32,
    memoria_privada: i64,
    falhas_duras: u32,
    pico_threads: u32,
    ciclos: u64,
    criado: i64,
    tempo_usuario: i64,
    tempo_kernel: i64,
    nome: comum::windows::Win32::Foundation::UNICODE_STRING,
    prioridade: i32,
    pid: usize,
    pai: usize,
    handles: u32,
    sessao: u32,
    chave: usize,
    pico_virtual: usize,
    virtual_: usize,
    falhas_pagina: u32,
    pico_residente: usize,
    residente: usize,
    quotas: [usize; 4],
    pagefile: usize,
    pico_pagefile: usize,
    paginas_privadas: usize,
    operacoes: [i64; 3],
    leitura: i64,
    escrita: i64,
}

struct Consulta(isize);

const FORMATO_PDH: PDH_FMT = PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000); // PDH_FMT_NOCAP100

impl Consulta {
    fn abrir() -> Option<Self> {
        let mut handle = 0;
        (unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) } == 0).then_some(Self(handle))
    }

    fn adicionar(&self, caminho: PCWSTR) -> isize {
        let mut contador = 0;
        unsafe { PdhAddEnglishCounterW(self.0, caminho, 0, &mut contador) };
        contador
    }

    fn coletar(&self) -> bool {
        unsafe { PdhCollectQueryData(self.0) == 0 }
    }
}

impl Drop for Consulta {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe { PdhCloseQuery(self.0) };
        }
    }
}

fn valor_pd(h: isize) -> Option<f64> {
    let mut valor = PDH_FMT_COUNTERVALUE::default();
    if h == 0 || unsafe { PdhGetFormattedCounterValue(h, FORMATO_PDH, None, &mut valor) } != 0 {
        return None;
    }
    converter_pd(valor)
}

fn converter_pd(valor: PDH_FMT_COUNTERVALUE) -> Option<f64> {
    if !matches!(valor.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA) {
        return None;
    }
    let v = unsafe { valor.Anonymous.doubleValue };
    (v.is_finite() && v >= 0.0).then_some(v)
}

fn valores_pd(h: isize) -> Vec<(String, f64)> {
    if h == 0 {
        return Vec::new();
    }
    let fmt = FORMATO_PDH;
    let (mut bytes, mut n) = (0, 0);
    if unsafe { PdhGetFormattedCounterArrayW(h, fmt, &mut bytes, &mut n, None) } != PDH_MORE_DATA
        || bytes == 0
    {
        return Vec::new();
    }
    // A matriz contém também o armazenamento das strings, com alinhamento para os registros PDH.
    let mut itens = vec![
        MaybeUninit::<PDH_FMT_COUNTERVALUE_ITEM_W>::uninit();
        (bytes as usize).div_ceil(size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>())
    ];
    if unsafe {
        PdhGetFormattedCounterArrayW(h, fmt, &mut bytes, &mut n, Some(itens.as_mut_ptr().cast()))
    } != 0
    {
        return Vec::new();
    }
    itens[..n as usize]
        .iter()
        .filter_map(|item| unsafe {
            let item = item.assume_init_ref();
            Some((item.szName.to_string().ok()?, converter_pd(item.FmtValue)?))
        })
        .collect()
}

impl ConsultaDetalhes {
    fn abrir() -> Option<Self> {
        let consulta = Consulta::abrir()?;
        Some(Self {
            cpu: consulta.adicionar(w!("\\Processor Information(_Total)\\% Processor Time")),
            nucleos: consulta.adicionar(w!("\\Processor Information(*)\\% Processor Time")),
            clock: consulta.adicionar(w!("\\Processor Information(_Total)\\Processor Frequency")),
            motores: consulta.adicionar(w!("\\GPU Engine(*)\\Utilization Percentage")),
            vram: consulta.adicionar(w!("\\GPU Adapter Memory(*)\\Dedicated Usage")),
            discos: [
                consulta.adicionar(w!("\\PhysicalDisk(*)\\% Idle Time")),
                consulta.adicionar(w!("\\PhysicalDisk(*)\\Disk Read Bytes/sec")),
                consulta.adicionar(w!("\\PhysicalDisk(*)\\Disk Write Bytes/sec")),
                consulta.adicionar(w!("\\PhysicalDisk(*)\\Avg. Disk sec/Read")),
                consulta.adicionar(w!("\\PhysicalDisk(*)\\Avg. Disk sec/Write")),
                consulta.adicionar(w!("\\PhysicalDisk(*)\\Avg. Disk sec/Transfer")),
            ],
            disco_total: [
                consulta.adicionar(w!("\\PhysicalDisk(_Total)\\% Idle Time")),
                consulta.adicionar(w!("\\PhysicalDisk(_Total)\\Disk Read Bytes/sec")),
                consulta.adicionar(w!("\\PhysicalDisk(_Total)\\Disk Write Bytes/sec")),
                consulta.adicionar(w!("\\PhysicalDisk(_Total)\\Avg. Disk sec/Transfer")),
            ],
            consulta,
        })
    }

    fn discos(&self, d: &mut Detalhes, detalhar: bool) {
        d.disco_atividade = valor_pd(self.disco_total[0]).map(atividade);
        d.disco_leitura = valor_pd(self.disco_total[1]);
        d.disco_escrita = valor_pd(self.disco_total[2]);
        if d.disco_leitura.is_some_and(|v| v > 0.0) || d.disco_escrita.is_some_and(|v| v > 0.0) {
            d.disco_latencia = valor_pd(self.disco_total[3]).map(|s| s * 1000.0);
        }
        if !detalhar {
            return;
        }
        let mut discos = BTreeMap::<String, Disco>::new();
        for (i, counter) in self.discos.into_iter().enumerate() {
            for (nome, valor) in valores_pd(counter) {
                if nome == "_Total" {
                    continue;
                }
                let disco = discos.entry(nome.clone()).or_insert_with(|| Disco {
                    nome,
                    ..Disco::default()
                });
                match i {
                    0 => disco.atividade = Some(atividade(valor)),
                    1 => disco.leitura = Some(valor),
                    2 => disco.escrita = Some(valor),
                    3 => disco.latencia_leitura = Some(valor * 1000.0),
                    4 => disco.latencia_escrita = Some(valor * 1000.0),
                    _ => disco.latencia = Some(valor * 1000.0),
                }
            }
        }
        d.discos = discos
            .into_values()
            .map(|mut disco| {
                if disco.leitura == Some(0.0) {
                    disco.latencia_leitura = None;
                }
                if disco.escrita == Some(0.0) {
                    disco.latencia_escrita = None;
                }
                if disco.leitura == Some(0.0) && disco.escrita == Some(0.0) {
                    disco.latencia = None;
                }
                disco
            })
            .collect();
    }
}

fn atividade(ocioso: f64) -> f64 {
    100.0 - ocioso.clamp(0.0, 100.0)
}

impl ConsultaProcessos {
    fn preencher(&mut self, d: &mut Detalhes, gpu: HashMap<u32, f64>) {
        use comum::windows::core::s;
        use comum::windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        type ConsultaSistema = unsafe extern "system" fn(u32, *mut c_void, u32, *mut u32) -> i32;
        let Ok(ntdll) = (unsafe { GetModuleHandleW(w!("ntdll.dll")) }) else {
            return;
        };
        let Some(endereco) = (unsafe { GetProcAddress(ntdll, s!("NtQuerySystemInformation")) })
        else {
            return;
        };
        let consultar: ConsultaSistema = unsafe { std::mem::transmute(endereco) };
        if self.buffer.is_empty() {
            self.buffer.resize(128 * 1024, 0);
        }
        let mut bytes_necessarios = 0;
        loop {
            let status = unsafe {
                consultar(
                    5,
                    self.buffer.as_mut_ptr().cast(),
                    (self.buffer.len() * 8) as u32,
                    &mut bytes_necessarios,
                )
            };
            if status as u32 == 0xc0000004 {
                let novo = (bytes_necessarios as usize)
                    .div_ceil(8)
                    .max(self.buffer.len() * 2);
                if novo <= 8 * 1024 * 1024 {
                    self.buffer.resize(novo, 0);
                    continue;
                }
            }
            if status < 0 {
                return;
            }
            break;
        }

        let agora = Instant::now();
        let segundos = self
            .instante
            .replace(agora)
            .map(|p| agora.duration_since(p).as_secs_f64())
            .filter(|s| *s > 0.0);
        let mut atuais = HashMap::new();
        let mut offset = 0;
        let bytes = (bytes_necessarios as usize).min(self.buffer.len() * 8);
        let base = self.buffer.as_ptr().cast::<u8>();
        while offset + size_of::<ProcessoSistema>() <= bytes {
            let p = unsafe { &*base.add(offset).cast::<ProcessoSistema>() };
            let pid = p.pid as u32;
            let comprimento = p.nome.Length as usize;
            let endereco = p.nome.Buffer.as_ptr() as usize;
            let nome_valido = comprimento > 0
                && comprimento % 2 == 0
                && endereco % 2 == 0
                && endereco
                    .checked_sub(base as usize)
                    .is_some_and(|at| at <= bytes && comprimento <= bytes - at);
            if pid != 0 && nome_valido {
                let nome = String::from_utf16_lossy(unsafe {
                    slice::from_raw_parts(p.nome.Buffer.as_ptr(), comprimento / 2)
                });
                let tempo = p.tempo_usuario + p.tempo_kernel;
                let io = p.leitura + p.escrita;
                atuais.insert(pid, (p.criado, tempo, io));
                let anterior = self
                    .anteriores
                    .get(&pid)
                    .filter(|(criado, _, _)| *criado == p.criado)
                    .zip(segundos);
                let cpu =
                    anterior.map(|((_, t, _), s)| (tempo - t).max(0) as f64 / (s * 100_000.0));
                let taxa_io = anterior.map(|((_, _, b), s)| (io - b).max(0) as f64 / s);
                let memoria = if p.memoria_privada > 0 {
                    p.memoria_privada as f64
                } else {
                    p.residente as f64
                };
                for (lista, valor) in [
                    (&mut d.processos_cpu, cpu),
                    (&mut d.processos_gpu, gpu.get(&pid).copied()),
                    (&mut d.processos_memoria, Some(memoria)),
                    (&mut d.processos_disco, taxa_io),
                    (
                        &mut d.processos_energia,
                        cpu.zip(taxa_io).map(|(c, b)| c + b / 2_000_000.0),
                    ),
                ] {
                    if let Some(valor) = valor.filter(|v| *v > 0.0) {
                        lista.push(Processo {
                            nome: nome.clone(),
                            valor,
                        });
                    }
                }
            }
            if p.proximo == 0 || p.proximo as usize % 8 != 0 {
                break;
            }
            offset += p.proximo as usize;
        }
        self.anteriores = atuais;
        for lista in [
            &mut d.processos_cpu,
            &mut d.processos_gpu,
            &mut d.processos_memoria,
            &mut d.processos_disco,
            &mut d.processos_energia,
        ] {
            lista.sort_unstable_by(|a, b| b.valor.total_cmp(&a.valor).then(a.nome.cmp(&b.nome)));
            lista.truncate(5);
        }
    }
}

impl MedidoresDetalhes {
    pub fn atualizar(&mut self, processos: bool, mascara: u32) -> Detalhes {
        let anterior = std::mem::take(&mut self.rede);
        self.rede = processos.then(AmostraRede::ler).flatten();
        let mut d = Detalhes::default();
        if let Some(rede) = &self.rede {
            d.rede = anterior.as_ref().and_then(|anterior| rede.taxas(anterior));
            d.rede_total_recebido = Some(rede.contadores.iter().map(|r| r.recebidos).sum());
            d.rede_total_enviado = Some(rede.contadores.iter().map(|r| r.enviados).sum());
            d.rede_interfaces = rede
                .contadores
                .iter()
                .map(|r| r.nome.clone())
                .filter(|n| !n.is_empty())
                .collect();
        }
        let mut mem = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if (processos || mascara & 4 != 0)
            && unsafe { GlobalMemoryStatusEx(&mut mem) }.is_ok()
            && mem.ullTotalPhys > 0
        {
            d.memoria_total = Some(mem.ullTotalPhys);
            d.memoria_disponivel = Some(mem.ullAvailPhys);
            d.memoria_usada = mem.ullTotalPhys.checked_sub(mem.ullAvailPhys);
            d.memoria = d
                .memoria_usada
                .map(|u| u as f64 * 100.0 / mem.ullTotalPhys as f64);
        }
        if processos || mascara & 4 != 0 {
            let mut info = PERFORMANCE_INFORMATION::default();
            if unsafe { GetPerformanceInfo(&mut info, size_of::<PERFORMANCE_INFORMATION>() as u32) }
                .is_ok()
            {
                d.memoria_cache = Some(info.SystemCache as u64 * info.PageSize as u64);
                d.memoria_comprometida = Some(info.CommitTotal as u64 * info.PageSize as u64);
            }
        }
        if !processos && mascara & (1 | 2 | 8) == 0 {
            self.processos = None;
            return d;
        }
        if self.consulta.is_none() && self.tentativa.is_none_or(|t| t.elapsed().as_secs() >= 30) {
            self.tentativa = Some(Instant::now());
            self.consulta = ConsultaDetalhes::abrir();
            self.gpu = Gpu::enumerar();
        }
        if !processos {
            self.processos = None;
        }
        let Some(c) = self.consulta.as_ref() else {
            return d;
        };
        if !c.consulta.coletar() {
            self.consulta = None;
            self.processos = None;
            return d;
        }
        d.cpu = valor_pd(c.cpu).map(|p| p.min(100.0));
        if processos {
            d.nucleos = valores_pd(c.nucleos)
                .into_iter()
                .filter(|(nome, _)| {
                    nome.split_once(',')
                        .is_some_and(|(_, cpu)| cpu.parse::<u32>().is_ok())
                })
                .map(|(nome, p)| (nome, p.min(100.0)))
                .collect();
            d.nucleos.sort_by_key(|(nome, _)| {
                nome.split_once(',').map(|(grupo, cpu)| {
                    (
                        grupo.parse::<u32>().unwrap_or(0),
                        cpu.parse::<u32>().unwrap_or(0),
                    )
                })
            });
        }
        d.clock = valor_pd(c.clock).filter(|mhz| *mhz > 0.0);
        if processos || mascara & 8 != 0 {
            c.discos(&mut d, processos);
        }
        let numero_cpus = unsafe {
            use comum::windows::Win32::System::Threading::{
                GetActiveProcessorCount, ALL_PROCESSOR_GROUPS,
            };
            GetActiveProcessorCount(ALL_PROCESSOR_GROUPS)
        };
        d.energia = d
            .cpu
            .zip(d.disco_leitura)
            .zip(d.disco_escrita)
            .map(|((cpu, r), w)| cpu * f64::from(numero_cpus) + (r + w) / 2_000_000.0);

        if !processos && mascara & 2 == 0 {
            return d;
        }
        let mut motores = HashMap::<&str, f64>::new();
        let mut por_processo = HashMap::<u32, f64>::new();
        let instancias = valores_pd(c.motores);
        for (nome, valor) in &instancias {
            let Some((pid, motor)) = nome.strip_prefix("pid_").and_then(|s| s.split_once('_'))
            else {
                continue;
            };
            *motores.entry(motor).or_default() += valor;
            if processos {
                if let Ok(pid) = pid.parse() {
                    let p = por_processo.entry(pid).or_default();
                    *p = p.max(*valor).min(100.0);
                }
            }
        }
        let uso = |gpu: &Gpu| {
            motores
                .iter()
                .filter(|(nome, _)| gpu.corresponde(nome))
                .map(|(_, valor)| *valor)
                .reduce(f64::max)
        };
        d.gpu = motores
            .values()
            .copied()
            .reduce(f64::max)
            .map(|v| v.min(100.0));
        if let Some(gpu) = self.gpu.iter().max_by(|a, b| {
            uso(a)
                .unwrap_or(0.0)
                .total_cmp(&uso(b).unwrap_or(0.0))
                .then(a.vram.cmp(&b.vram))
        }) {
            d.gpu = uso(gpu).map(|p| p.min(100.0)).or(d.gpu);
            d.gpu_nome = Some(gpu.nome.clone());
            if gpu.vram > 0 {
                d.vram_total = Some(gpu.vram);
                d.vram_usada = valores_pd(c.vram)
                    .into_iter()
                    .filter(|(nome, _)| gpu.corresponde(nome))
                    .map(|(_, valor)| valor as u64)
                    .reduce(u64::saturating_add);
            }
            gpu.sensores(&mut d);
        }
        if processos {
            self.processos
                .get_or_insert_with(Default::default)
                .preencher(&mut d, por_processo);
        }
        d
    }
}

// Interfaces WDDM declaradas em d3dkmthk.h. Os sensores podem faltar em alguns drivers.
#[repr(C)]
struct AbrirAdaptador {
    luid: LUID,
    handle: u32,
}

#[repr(C)]
struct ConsultaAdaptador {
    handle: u32,
    classe: u32,
    dados: *mut c_void,
    tamanho: u32,
}

#[repr(C, align(8))]
#[derive(Default)]
struct DadosAdaptador {
    indice: u32,
    memoria_hz: u64,
    memoria_max_hz: u64,
    memoria_max_oc_hz: u64,
    largura_banda_memoria: u64,
    largura_banda_pcie: u64,
    ventoinha_rpm: u32,
    potencia: u32,
    temperatura: u32,
    ligado: u8,
}

#[repr(C, align(8))]
#[derive(Default)]
struct DadosMotor {
    ordinal: u32,
    indice: u32,
    frequencia_hz: u64,
    frequencia_max_hz: u64,
    frequencia_max_oc_hz: u64,
    voltagem: u32,
    voltagem_max: u32,
    voltagem_max_oc: u32,
    latencia_max: u64,
}

#[link(name = "gdi32")]
extern "system" {
    fn D3DKMTOpenAdapterFromLuid(abertura: *mut AbrirAdaptador) -> i32;
    fn D3DKMTQueryAdapterInfo(consulta: *const ConsultaAdaptador) -> i32;
    fn D3DKMTCloseAdapter(handle: *const u32) -> i32;
}

struct Gpu {
    instancia: String,
    nome: String,
    vram: u64,
    handle: u32,
}

impl Gpu {
    fn corresponde(&self, instancia: &str) -> bool {
        instancia
            .get(..self.instancia.len())
            .is_some_and(|prefixo| prefixo.eq_ignore_ascii_case(&self.instancia))
    }

    fn enumerar() -> Vec<Self> {
        unsafe {
            let Ok(fabrica) = CreateDXGIFactory1::<IDXGIFactory1>() else {
                return Vec::new();
            };
            (0..)
                .map_while(|i| fabrica.EnumAdapters1(i).ok())
                .filter_map(|adapter| {
                    let d = adapter.GetDesc1().ok()?;
                    if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                        return None;
                    }
                    let luid = d.AdapterLuid;
                    let mut abertura = AbrirAdaptador { luid, handle: 0 };
                    let handle = if D3DKMTOpenAdapterFromLuid(&mut abertura) >= 0 {
                        abertura.handle
                    } else {
                        0
                    };
                    Some(Self {
                        instancia: format!(
                            "luid_0x{:08x}_0x{:08x}_",
                            luid.HighPart as u32, luid.LowPart
                        ),
                        nome: String::from_utf16_lossy(
                            &d.Description[..d
                                .Description
                                .iter()
                                .position(|&c| c == 0)
                                .unwrap_or(d.Description.len())],
                        ),
                        vram: d.DedicatedVideoMemory as u64,
                        handle,
                    })
                })
                .collect()
        }
    }

    fn consultar<T>(&self, classe: u32, dados: &mut T) -> bool {
        self.handle != 0
            && unsafe {
                D3DKMTQueryAdapterInfo(&ConsultaAdaptador {
                    handle: self.handle,
                    classe,
                    dados: ptr::from_mut(dados).cast(),
                    tamanho: size_of::<T>() as u32,
                }) >= 0
            }
    }

    fn sensores(&self, d: &mut Detalhes) {
        const NODEPERFDATA: u32 = 61;
        const ADAPTERPERFDATA: u32 = 62;
        let mut adaptador = DadosAdaptador::default();
        if self.consultar(ADAPTERPERFDATA, &mut adaptador)
            && (1..=1500).contains(&adaptador.temperatura)
        {
            d.temperatura = Some(f64::from(adaptador.temperatura) / 10.0);
        }
        let mut motor = DadosMotor::default();
        if self.consultar(NODEPERFDATA, &mut motor) && motor.frequencia_hz > 0 {
            d.gpu_clock = Some(motor.frequencia_hz as f64 / 1_000_000.0);
        }
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe { D3DKMTCloseAdapter(&self.handle) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    #[ignore = "consulta os contadores do computador de teste"]
    fn leituras_reais_do_windows() {
        let mut medidores = MedidoresAmostras::default();
        let primeira = medidores.atualizar(true, true);
        assert!(primeira.rede.is_none() && primeira.energia.is_none());
        std::thread::sleep(Duration::from_secs(1));
        let TaxasRede { download, upload } = medidores.atualizar(true, false).rede.unwrap();
        assert!(download.is_finite() && upload.is_finite());
        medidores.atualizar(false, true);
        std::thread::sleep(Duration::from_secs(1));
        let energia = medidores.atualizar(false, true).energia.unwrap();
        println!("download={download:.0} B/s, upload={upload:.0} B/s, energia={energia:.1} pontos");
        assert!(energia.is_finite() && energia >= 0.0);
    }

    #[test]
    fn rede_compara_interfaces_e_descarta_contadores_reiniciados() {
        let instante = Instant::now();
        let anterior = AmostraRede {
            instante,
            contadores: vec![
                Contadores {
                    luid: 1,
                    recebidos: 100,
                    enviados: 400,
                    nome: String::new(),
                },
                Contadores {
                    luid: 2,
                    recebidos: 1000,
                    enviados: 2000,
                    nome: String::new(),
                },
                Contadores {
                    luid: 3,
                    recebidos: 900_000,
                    enviados: 800_000,
                    nome: String::new(),
                },
            ],
        };
        let atual = AmostraRede {
            instante: instante + Duration::from_millis(500),
            contadores: vec![
                Contadores {
                    luid: 4,
                    recebidos: 700_000,
                    enviados: 600_000,
                    nome: String::new(),
                },
                Contadores {
                    luid: 2,
                    recebidos: 30,
                    enviados: 2020,
                    nome: String::new(),
                },
                Contadores {
                    luid: 1,
                    recebidos: 160,
                    enviados: 470,
                    nome: String::new(),
                },
            ],
        };
        assert_eq!(
            atual.taxas(&anterior),
            Some(TaxasRede {
                download: 120.0,
                upload: 180.0
            })
        );
    }
}
