//! Amostras do computador usadas pelos medidores da barra de menus.

use std::{ffi::c_void, ptr, slice, time::Instant};

use comum::energia::ImpactoEnergetico;
use comum::windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, MIB_IF_TABLE2,
};
use comum::windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;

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
                },
                Contadores {
                    luid: 2,
                    recebidos: 1000,
                    enviados: 2000,
                },
                Contadores {
                    luid: 3,
                    recebidos: 900_000,
                    enviados: 800_000,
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
                },
                Contadores {
                    luid: 2,
                    recebidos: 30,
                    enviados: 2020,
                },
                Contadores {
                    luid: 1,
                    recebidos: 160,
                    enviados: 470,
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
