/// Abas do Monitor de Atividade, na ordem em que aparecem na janela.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum MonitorTab {
    Cpu,
    Memory,
    Energy,
    Disk,
    Network,
    Gpu,
}

impl MonitorTab {
    pub const ALL: [Self; 6] = [Self::Cpu, Self::Memory, Self::Energy, Self::Disk, Self::Network, Self::Gpu];

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tab| tab.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Memory => "memory",
            Self::Energy => "energy",
            Self::Disk => "disk",
            Self::Network => "network",
            Self::Gpu => "gpu",
        }
    }
}
