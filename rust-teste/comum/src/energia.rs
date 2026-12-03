//! Estimativa de impacto energético do computador, compartilhada pelo Shell e pelo Monitor.

use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::System::Performance::*;
use windows::Win32::System::Threading::{GetActiveProcessorCount, ALL_PROCESSOR_GROUPS};

/// Pontos de impacto: porcentagem de tempo ocupado somada entre os processadores
/// lógicos, mais 0,5 ponto por MB/s de leitura e gravação no disco físico.
/// A escala é relativa e funciona sem bateria ou telemetria de potência.
#[derive(Default)]
pub struct ImpactoEnergetico {
    consulta: Option<Consulta>,
    tentativa: Option<Instant>,
}

impl ImpactoEnergetico {
    /// Retorna None durante o aquecimento dos contadores ou se estiverem indisponíveis.
    pub fn atualizar(&mut self) -> Option<f64> {
        if self.consulta.is_none() {
            if self
                .tentativa
                .is_some_and(|t| t.elapsed() < Duration::from_secs(30))
            {
                return None;
            }
            self.tentativa = Some(Instant::now());
            self.consulta = Consulta::abrir();
        }
        let consulta = self.consulta.as_ref()?;
        if unsafe { PdhCollectQueryData(consulta.handle) } != 0 {
            self.consulta = None;
            return None;
        }
        let cpu = consulta.valor(consulta.cpu)?;
        let disco = consulta.valor(consulta.disco)?;
        Some(cpu.clamp(0.0, 100.0) * f64::from(consulta.processadores) + disco / 2_000_000.0)
    }
}

struct Consulta {
    handle: isize,
    cpu: isize,
    disco: isize,
    processadores: u32,
}

impl Consulta {
    fn abrir() -> Option<Self> {
        unsafe {
            let processadores = GetActiveProcessorCount(ALL_PROCESSOR_GROUPS);
            let mut handle = 0;
            if processadores == 0 || PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) != 0 {
                return None;
            }
            let mut consulta = Self {
                handle,
                cpu: 0,
                disco: 0,
                processadores,
            };
            if PdhAddEnglishCounterW(
                handle,
                w!("\\Processor Information(_Total)\\% Processor Time"),
                0,
                &mut consulta.cpu,
            ) != 0
                || PdhAddEnglishCounterW(
                    handle,
                    w!("\\PhysicalDisk(_Total)\\Disk Bytes/sec"),
                    0,
                    &mut consulta.disco,
                ) != 0
            {
                return None;
            }
            Some(consulta)
        }
    }

    fn valor(&self, contador: isize) -> Option<f64> {
        unsafe {
            let mut valor = PDH_FMT_COUNTERVALUE::default();
            if PdhGetFormattedCounterValue(contador, PDH_FMT_DOUBLE, None, &mut valor) != 0
                || !matches!(valor.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA)
            {
                return None;
            }
            let valor = valor.Anonymous.doubleValue;
            (valor.is_finite() && valor >= 0.0).then_some(valor)
        }
    }
}

impl Drop for Consulta {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.handle);
        }
    }
}
