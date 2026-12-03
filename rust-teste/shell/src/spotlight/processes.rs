//! Comandos locais do Spotlight para processos, portas TCP em escuta e portas UDP vinculadas.

use std::collections::BTreeMap;
use std::mem::{offset_of, size_of};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6};

use comum::windows::core::{Owned, Result};
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::NetworkManagement::IpHelper::*;
use comum::windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use comum::windows::Win32::System::Diagnostics::ToolHelp::*;
use comum::windows::Win32::System::Threading::*;

#[derive(Clone, Copy)]
pub(super) enum Query<'a> {
    Process(&'a str),
    Port(&'a str),
}
impl Query<'_> {
    pub fn execute(self) -> Option<Result<Vec<Target>>> {
        match self {
            Self::Process(value) if !value.is_empty() => Some(by_name_or_pid(value)),
            Self::Port(value) => Some(by_port(value.parse::<u16>().ok().filter(|&p| p > 0)?)),
            _ => None,
        }
    }
}

pub(super) fn query<'a>(input: &'a str) -> Option<Query<'a>> {
    let input = input.trim();
    let split = |text: &'a str| text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let (command, argument) = split(input);
    match super::fold(command).as_str() {
        "process" | "processus" | "processo" | "pid" => Some(Query::Process(argument.trim())),
        "port" | "porta" => Some(Query::Port(argument.trim())),
        "kill" | "tuer" | "encerrar" => {
            let (selector, value) = split(argument.trim());
            if matches!(super::fold(selector).as_str(), "port" | "porta") {
                Some(Query::Port(value.trim()))
            } else {
                Some(Query::Process(argument.trim()))
            }
        }
        _ => None,
    }
}

#[derive(Clone)]
pub(super) struct Target {
    pub pid: u32,
    pub name: String,
    pub path: String,
    pub endpoints: Vec<Endpoint>,
    created: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Protocol {
    Tcp,
    Udp,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Endpoint {
    protocol: Protocol,
    addr: SocketAddr,
}

impl std::fmt::Display for Endpoint {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let protocol = match self.protocol {
            Protocol::Tcp => "TCP",
            Protocol::Udp => "UDP",
        };
        write!(out, "{} {}", protocol, self.addr)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum StopError {
    Unavailable,
    Protected,
    Stale,
    PortChanged,
}

fn creation(handle: HANDLE) -> Result<u64> {
    let (mut created, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe { GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user)? };
    Ok((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

fn target(pid: u32, name: String, endpoints: Vec<Endpoint>) -> Target {
    let mut target = Target {
        pid,
        name,
        path: String::new(),
        endpoints,
        created: None,
    };
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let handle = Owned::new(handle);
            let mut path = vec![0; 32768];
            let mut len = path.len() as u32;
            if QueryFullProcessImageNameW(
                *handle,
                PROCESS_NAME_WIN32,
                comum::windows::core::PWSTR(path.as_mut_ptr()),
                &mut len,
            )
            .is_ok()
            {
                target.path = String::from_utf16_lossy(&path[..len as usize]);
                if let Some(name) = target.path.rsplit('\\').next() {
                    if target.name.eq_ignore_ascii_case(name) || target.name == format!("PID {pid}")
                    {
                        target.created = creation(*handle).ok();
                    }
                    target.name = name.to_string();
                }
            }
        }
    }
    target
}

fn snapshot() -> Result<BTreeMap<u32, String>> {
    let mut processes = BTreeMap::new();
    unsafe {
        let snapshot = Owned::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        Process32FirstW(*snapshot, &mut entry)?;
        loop {
            processes.insert(entry.th32ProcessID, comum::from_w(&entry.szExeFile));
            if Process32NextW(*snapshot, &mut entry).is_err() {
                break;
            }
        }
    }
    Ok(processes)
}

pub(super) fn by_name_or_pid(argument: &str) -> Result<Vec<Target>> {
    let names = snapshot()?;
    let argument = super::fold(argument);
    if argument.is_empty() {
        return Ok(Vec::new());
    }
    if argument.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(argument
            .parse::<u32>()
            .ok()
            .and_then(|pid| {
                names
                    .get(&pid)
                    .map(|name| target(pid, name.clone(), Vec::new()))
            })
            .into_iter()
            .collect());
    }
    let mut matches: Vec<_> = names
        .into_iter()
        .filter_map(|(pid, name)| {
            let lower = super::fold(&name);
            let start = lower.find(&argument)?;
            let exact = lower == argument || lower.strip_suffix(".exe") == Some(argument.as_str());
            Some(((!exact, start, lower, pid), name))
        })
        .collect();
    matches.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(matches
        .into_iter()
        .take(40)
        .map(|((_, _, _, pid), name)| target(pid, name, Vec::new()))
        .collect())
}

fn read_endpoints<T: Copy>(protocol: Protocol, family: u32, offset: usize) -> Result<Vec<T>> {
    let mut size = 0;
    for _ in 0..4 {
        // A tabela tem alinhamento de DWORD, inclusive ao receber a escrita de Win32.
        let mut table = vec![0u32; (size as usize).div_ceil(size_of::<u32>())];
        let destination = (!table.is_empty()).then_some(table.as_mut_ptr().cast());
        let result = unsafe {
            match protocol {
                Protocol::Tcp => GetExtendedTcpTable(
                    destination,
                    &mut size,
                    FALSE,
                    family,
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                ),
                Protocol::Udp => GetExtendedUdpTable(
                    destination,
                    &mut size,
                    FALSE,
                    family,
                    UDP_TABLE_OWNER_PID,
                    0,
                ),
            }
        };
        if result == ERROR_INSUFFICIENT_BUFFER.0 {
            continue;
        }
        if result != NO_ERROR.0 {
            return Err(comum::windows::core::Error::from_hresult(
                WIN32_ERROR(result).to_hresult(),
            ));
        }
        let count = table.first().copied().unwrap_or_default() as usize;
        let capacity = (size as usize)
            .min(table.len() * size_of::<u32>())
            .saturating_sub(offset)
            / size_of::<T>();
        let data = table.as_ptr().cast::<u8>();
        return Ok((0..count.min(capacity))
            .map(|i| unsafe {
                data.add(offset + i * size_of::<T>())
                    .cast::<T>()
                    .read_unaligned()
            })
            .collect());
    }
    Err(comum::windows::core::Error::from_hresult(
        ERROR_INSUFFICIENT_BUFFER.to_hresult(),
    ))
}

fn port_owners(port: u16) -> Result<BTreeMap<u32, Vec<Endpoint>>> {
    let mut owners: BTreeMap<u32, Vec<Endpoint>> = BTreeMap::new();
    let mut add = |protocol, pid, raw_port: u32, addr| {
        if u16::from_be(raw_port as u16) == port {
            owners
                .entry(pid)
                .or_default()
                .push(Endpoint { protocol, addr });
        }
    };
    let v4 = |raw: u32| SocketAddr::new(Ipv4Addr::from(raw.to_ne_bytes()).into(), port);
    let v6 = |raw: [u8; 16], scope| SocketAddrV6::new(Ipv6Addr::from(raw), port, 0, scope).into();
    for row in read_endpoints::<MIB_TCPROW_OWNER_PID>(
        Protocol::Tcp,
        AF_INET.0 as u32,
        offset_of!(MIB_TCPTABLE_OWNER_PID, table),
    )? {
        add(
            Protocol::Tcp,
            row.dwOwningPid,
            row.dwLocalPort,
            v4(row.dwLocalAddr),
        );
    }
    for row in read_endpoints::<MIB_TCP6ROW_OWNER_PID>(
        Protocol::Tcp,
        AF_INET6.0 as u32,
        offset_of!(MIB_TCP6TABLE_OWNER_PID, table),
    )? {
        add(
            Protocol::Tcp,
            row.dwOwningPid,
            row.dwLocalPort,
            v6(row.ucLocalAddr, row.dwLocalScopeId),
        );
    }
    for row in read_endpoints::<MIB_UDPROW_OWNER_PID>(
        Protocol::Udp,
        AF_INET.0 as u32,
        offset_of!(MIB_UDPTABLE_OWNER_PID, table),
    )? {
        add(
            Protocol::Udp,
            row.dwOwningPid,
            row.dwLocalPort,
            v4(row.dwLocalAddr),
        );
    }
    for row in read_endpoints::<MIB_UDP6ROW_OWNER_PID>(
        Protocol::Udp,
        AF_INET6.0 as u32,
        offset_of!(MIB_UDP6TABLE_OWNER_PID, table),
    )? {
        add(
            Protocol::Udp,
            row.dwOwningPid,
            row.dwLocalPort,
            v6(row.ucLocalAddr, row.dwLocalScopeId),
        );
    }
    Ok(owners)
}

pub(super) fn by_port(port: u16) -> Result<Vec<Target>> {
    let names = snapshot()?;
    Ok(port_owners(port)?
        .into_iter()
        .map(|(pid, mut endpoints)| {
            endpoints.sort_unstable();
            endpoints.dedup();
            target(
                pid,
                names
                    .get(&pid)
                    .cloned()
                    .unwrap_or_else(|| format!("PID {pid}")),
                endpoints,
            )
        })
        .collect())
}

impl Target {
    pub fn eligible(&self) -> bool {
        self.created.is_some() && self.pid > 4 && self.pid != unsafe { GetCurrentProcessId() }
    }

    fn check_identity(&self, pid: u32, created: u64) -> std::result::Result<(), StopError> {
        if self.pid != pid || self.created != Some(created) {
            return Err(StopError::Stale);
        }
        Ok(())
    }

    fn check_port_owner(
        &self,
        owners: &BTreeMap<u32, Vec<Endpoint>>,
    ) -> std::result::Result<(), StopError> {
        if !owners.get(&self.pid).is_some_and(|present| {
            self.endpoints
                .iter()
                .any(|endpoint| present.contains(endpoint))
        }) {
            return Err(StopError::PortChanged);
        }
        Ok(())
    }

    pub fn stop(&self) -> std::result::Result<(), StopError> {
        if !self.eligible() {
            return Err(StopError::Protected);
        }
        unsafe {
            let handle = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
                false,
                self.pid,
            )
            .map_err(|error| {
                if error.code() == ERROR_INVALID_PARAMETER.to_hresult() {
                    StopError::Stale
                } else {
                    StopError::Protected
                }
            })?;
            let handle = Owned::new(handle);
            // Verifique e encerre pelo mesmo handle, para um PID reutilizado nunca virar alvo.
            self.check_identity(
                GetProcessId(*handle),
                creation(*handle).map_err(|_| StopError::Unavailable)?,
            )?;
            let mut critical = FALSE;
            if IsProcessCritical(*handle, &mut critical).is_err() || critical.as_bool() {
                return Err(StopError::Protected);
            }
            if let Some(endpoint) = self.endpoints.first() {
                let owners =
                    port_owners(endpoint.addr.port()).map_err(|_| StopError::Unavailable)?;
                self.check_port_owner(&owners)?;
            }
            TerminateProcess(*handle, 1).map_err(|_| StopError::Unavailable)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, UdpSocket};

    #[test]
    fn refuses_changed_pid_creation_date_or_protocol_on_the_same_port() {
        let addr = "127.0.0.1:53210".parse().unwrap();
        let tcp = Endpoint {
            protocol: Protocol::Tcp,
            addr,
        };
        let udp = Endpoint {
            protocol: Protocol::Udp,
            addr,
        };
        let target = Target {
            pid: 12345,
            name: "test.exe".into(),
            path: String::new(),
            created: Some(111),
            endpoints: vec![tcp],
        };
        assert_eq!(target.check_identity(12345, 111), Ok(()));
        assert_eq!(target.check_identity(12345, 112), Err(StopError::Stale));
        assert_eq!(target.check_identity(12346, 111), Err(StopError::Stale));
        assert_eq!(
            target.check_port_owner(&BTreeMap::from([(12345, vec![tcp]), (12346, vec![udp])])),
            Ok(())
        );
        assert_eq!(
            target.check_port_owner(&BTreeMap::from([(12346, vec![tcp]), (12345, vec![udp])])),
            Err(StopError::PortChanged)
        );
    }

    #[test]
    fn windows_reports_tcp_listener_and_udp_binding_on_the_same_local_port() {
        // Keep the sockets open throughout the query, even if another program briefly takes a UDP port.
        let (tcp, udp) = (0..8)
            .find_map(|_| {
                let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
                let udp = UdpSocket::bind(tcp.local_addr().ok()?).ok()?;
                Some((tcp, udp))
            })
            .expect("available TCP and UDP port");
        let addr = tcp.local_addr().unwrap();
        assert_eq!(udp.local_addr().unwrap(), addr);
        let pid = unsafe { GetCurrentProcessId() };
        let owners = port_owners(addr.port()).unwrap();
        let endpoints = &owners[&pid];
        assert!(endpoints.contains(&Endpoint {
            protocol: Protocol::Tcp,
            addr
        }));
        assert!(endpoints.contains(&Endpoint {
            protocol: Protocol::Udp,
            addr
        }));
    }
}
