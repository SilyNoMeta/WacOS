//! Sessões temporárias de energia. O Windows libera a solicitação quando o processo termina.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::{Condvar, Mutex};
use std::time::{Duration as Interval, Instant};

use comum::windows::core::{Error, HRESULT, PWSTR};
use comum::windows::Win32::Foundation::{ERROR_NOT_FOUND, HANDLE, HWND, WAIT_TIMEOUT};
use comum::windows::Win32::System::Power::{
    GetSystemPowerStatus, PowerClearRequest, PowerCreateRequest, PowerRequestDisplayRequired,
    PowerRequestSystemRequired, PowerSetRequest, SYSTEM_POWER_STATUS,
};
use comum::windows::Win32::System::Threading::{
    OpenProcess, WaitForSingleObject, POWER_REQUEST_CONTEXT_SIMPLE_STRING, PROCESS_SYNCHRONIZE,
    REASON_CONTEXT, REASON_CONTEXT_0,
};
use comum::windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

pub const LOW_BATTERY_PERCENT: u8 = 15;
const CHECK_INTERVAL: Interval = Interval::from_secs(1);

pub enum Duration {
    Timed(Interval),
    Unlimited,
    Application(u32),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub keep_display_on: bool,
    pub stop_on_low_battery: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Status {
    pub remaining: Option<Interval>,
    pub application: Option<u32>,
    pub options: Options,
}

#[derive(Debug)]
pub enum StartError {
    InvalidDuration,
    ApplicationUnavailable(Error),
    LowBattery,
    PowerRequest(Error),
    Monitor(std::io::Error),
}

struct PowerRequest {
    handle: OwnedHandle,
    system: bool,
    display: bool,
}

impl PowerRequest {
    fn new(options: Options) -> Result<Self, StartError> {
        let mut reason = comum::wz(&format!("WacOS — {}", comum::tr("Manter Acordado")));
        let context = REASON_CONTEXT {
            Version: 0,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 { SimpleReasonString: PWSTR(reason.as_mut_ptr()) },
        };
        unsafe {
            let handle = PowerCreateRequest(&context).map_err(StartError::PowerRequest)?;
            let mut request = Self {
                handle: OwnedHandle::from_raw_handle(handle.0),
                system: false,
                display: false,
            };
            PowerSetRequest(handle, PowerRequestSystemRequired).map_err(StartError::PowerRequest)?;
            request.system = true;
            request.set_display(options.keep_display_on)?;
            Ok(request)
        }
    }

    fn set_display(&mut self, display: bool) -> Result<(), StartError> {
        if display != self.display {
            let handle = HANDLE(self.handle.as_raw_handle());
            unsafe {
                if display {
                    PowerSetRequest(handle, PowerRequestDisplayRequired)
                } else {
                    PowerClearRequest(handle, PowerRequestDisplayRequired)
                }
            }.map_err(StartError::PowerRequest)?;
            self.display = display;
        }
        Ok(())
    }
}

impl Drop for PowerRequest {
    fn drop(&mut self) {
        let handle = HANDLE(self.handle.as_raw_handle());
        unsafe {
            if self.display {
                let _ = PowerClearRequest(handle, PowerRequestDisplayRequired);
            }
            if self.system {
                let _ = PowerClearRequest(handle, PowerRequestSystemRequired);
            }
        }
    }
}

enum Limit {
    Until(Instant),
    Unlimited,
    Process { pid: u32, handle: OwnedHandle },
}

struct Session {
    limit: Limit,
    options: Options,
    power: PowerRequest,
}

impl Session {
    fn status(&self, now: Instant) -> Status {
        let (remaining, application) = match self.limit {
            Limit::Until(deadline) => (Some(deadline.saturating_duration_since(now)), None),
            Limit::Unlimited => (None, None),
            Limit::Process { pid, .. } => (None, Some(pid)),
        };
        Status { remaining, application, options: self.options }
    }

    fn ended(&self, now: Instant) -> bool {
        let expired = match &self.limit {
            Limit::Until(deadline) => now >= *deadline,
            Limit::Unlimited => false,
            Limit::Process { handle, .. } => !process_running(handle),
        };
        expired || (self.options.stop_on_low_battery && low_battery())
    }

    fn next_check(&self, now: Instant) -> Option<Interval> {
        match self.limit {
            Limit::Until(deadline) => {
                let left = deadline.saturating_duration_since(now);
                Some(if self.options.stop_on_low_battery { left.min(CHECK_INTERVAL) } else { left })
            }
            Limit::Process { .. } => Some(CHECK_INTERVAL),
            Limit::Unlimited if self.options.stop_on_low_battery => Some(CHECK_INTERVAL),
            Limit::Unlimited => None,
        }
    }
}

struct State {
    session: Option<Session>,
    monitoring: bool,
}

static STATE: Mutex<State> = Mutex::new(State { session: None, monitoring: false });
static WAKE: Condvar = Condvar::new();

fn is_low_battery(power: &SYSTEM_POWER_STATUS) -> bool {
    power.ACLineStatus == 0
        && power.BatteryFlag != 255
        && power.BatteryFlag & 128 == 0
        && (power.BatteryLifePercent <= LOW_BATTERY_PERCENT || power.BatteryFlag & 4 != 0)
}

fn low_battery() -> bool {
    let mut power = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut power) }.is_ok() && is_low_battery(&power)
}

fn process_running(handle: &OwnedHandle) -> bool {
    unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), 0) == WAIT_TIMEOUT }
}

fn unavailable() -> StartError {
    StartError::ApplicationUnavailable(Error::from_hresult(HRESULT::from_win32(ERROR_NOT_FOUND.0)))
}

fn process_limit(pid: u32) -> Result<Limit, StartError> {
    let handle = unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, false, pid).map_err(StartError::ApplicationUnavailable)?;
        OwnedHandle::from_raw_handle(handle.0)
    };
    if !process_running(&handle) {
        return Err(unavailable());
    }
    Ok(Limit::Process { pid, handle })
}

fn window_pid(window: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid
}

pub fn start_for_window(window: HWND, expected_pid: u32, options: Options) -> Result<(), StartError> {
    if expected_pid == 0 || window_pid(window) != expected_pid {
        return Err(unavailable());
    }
    let limit = process_limit(expected_pid)?;
    if window_pid(window) != expected_pid {
        return Err(unavailable());
    }
    start_limit(limit, options)
}

pub fn start(duration: Duration, options: Options) -> Result<(), StartError> {
    let limit = match duration {
        Duration::Timed(interval) if interval.is_zero() => return Err(StartError::InvalidDuration),
        Duration::Timed(interval) => Limit::Until(Instant::now().checked_add(interval).ok_or(StartError::InvalidDuration)?),
        Duration::Unlimited => Limit::Unlimited,
        Duration::Application(pid) => process_limit(pid)?,
    };
    start_limit(limit, options)
}

fn start_limit(limit: Limit, options: Options) -> Result<(), StartError> {
    let mut state = STATE.lock().unwrap();
    if options.stop_on_low_battery && low_battery() {
        return Err(StartError::LowBattery);
    }
    let power = PowerRequest::new(options)?;
    if !state.monitoring {
        std::thread::Builder::new().name("keepawake".into()).spawn(monitor).map_err(StartError::Monitor)?;
        state.monitoring = true;
    }
    state.session = Some(Session { limit, options, power });
    WAKE.notify_one();
    Ok(())
}

pub fn stop() {
    STATE.lock().unwrap().session = None;
    WAKE.notify_one();
}

pub fn status() -> Option<Status> {
    STATE.lock().unwrap().session.as_ref().map(|session| session.status(Instant::now()))
}

pub fn set_options(options: Options) -> Result<(), StartError> {
    let mut state = STATE.lock().unwrap();
    let Some(session) = state.session.as_mut() else { return Ok(()) };
    if options.stop_on_low_battery && low_battery() {
        state.session = None;
    } else {
        session.power.set_display(options.keep_display_on)?;
        session.options = options;
    }
    WAKE.notify_one();
    Ok(())
}

fn monitor() {
    let mut state = STATE.lock().unwrap();
    while let Some(session) = state.session.as_ref() {
        let now = Instant::now();
        if session.ended(now) {
            state.session = None;
            break;
        }
        state = match session.next_check(now) {
            Some(wait) => WAKE.wait_timeout(state, wait).unwrap().0,
            None => WAKE.wait(state).unwrap(),
        };
    }
    state.monitoring = false;
}
