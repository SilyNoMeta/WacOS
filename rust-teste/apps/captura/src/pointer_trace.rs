use crate::{efb_of, recording::Source};
use comum::windows::Win32::Foundation::{HWND, POINT, RECT};
use comum::windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON,
};
use comum::windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

const HEADER: &str = "WacOS pointer track v1";
const TICKS: i64 = 10_000_000;

pub(super) fn path(video: &Path) -> PathBuf {
    video.with_extension("wacos-cursor")
}

pub(super) struct PointerTrace {
    file: BufWriter<File>,
    path: PathBuf,
    previous_buttons: u8,
    saved: bool,
}

impl PointerTrace {
    pub(super) fn new(video: &Path) -> std::io::Result<Self> {
        let path = path(video);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        let mut this = Self {
            file: BufWriter::new(file),
            path,
            previous_buttons: 0,
            saved: false,
        };
        writeln!(this.file, "{HEADER}")?;
        Ok(this)
    }

    pub(super) fn record(
        &mut self,
        source: Source,
        at: i64,
        dimensions: (i32, i32),
    ) -> std::io::Result<()> {
        let bounds = match source {
            Source::Screen(bounds) => bounds,
            Source::Window { handle, .. } => efb_of(HWND(handle as *mut _)),
            #[cfg(test)]
            Source::Fixture(bounds) => bounds,
        };
        let mut point = POINT::default();
        let (valid, button) = unsafe {
            (
                GetCursorPos(&mut point).is_ok(),
                (GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0) as u8
                    | (((GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0) as u8) << 1),
            )
        };
        let click = button & !self.previous_buttons != 0;
        self.previous_buttons = button;
        let Some((x, y)) = valid
            .then(|| normalize(bounds, point, dimensions))
            .flatten()
        else {
            return writeln!(self.file, "{at},-,-,0");
        };
        writeln!(self.file, "{at},{x:.5},{y:.5},{}", u8::from(click))
    }

    pub(super) fn finish(mut self) -> std::io::Result<()> {
        self.file.flush()?;
        self.saved = true;
        Ok(())
    }
}

impl Drop for PointerTrace {
    fn drop(&mut self) {
        if !self.saved {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn normalize(bounds: RECT, point: POINT, output: (i32, i32)) -> Option<(f64, f64)> {
    if point.x < bounds.left
        || point.x >= bounds.right
        || point.y < bounds.top
        || point.y >= bounds.bottom
    {
        return None;
    }
    let (width, height) = (
        f64::from(bounds.right - bounds.left),
        f64::from(bounds.bottom - bounds.top),
    );
    let (out_w, out_h) = (f64::from(output.0), f64::from(output.1));
    let scale = (out_w / width).min(out_h / height);
    let x = ((out_w - width * scale) / 2.0 + f64::from(point.x - bounds.left) * scale) / out_w;
    let y = ((out_h - height * scale) / 2.0 + f64::from(point.y - bounds.top) * scale) / out_h;
    Some((x, y))
}

#[derive(Clone, Copy)]
struct Event {
    time: i64,
    point: Option<(f64, f64)>,
    click: bool,
}

#[derive(Default)]
pub(super) struct Track(Vec<Event>);

pub(super) struct Pointer {
    pub point: Option<(f64, f64)>,
    pub recent_click: Option<(f64, f64, f64)>,
}

impl Track {
    pub(super) fn load(video: &Path) -> Self {
        let file = match File::open(path(video)) {
            Ok(file) => file,
            Err(_) => return Self::default(),
        };
        Self::read(BufReader::new(file))
    }

    fn read(file: impl BufRead) -> Self {
        let mut lines = file.lines().map_while(std::result::Result::ok);
        if lines.next().as_deref() != Some(HEADER) {
            return Self::default();
        }
        let mut events: Vec<Event> = Vec::new();
        for line in lines.take(1_000_000) {
            let mut fields = line.split(',');
            let Some(time) = fields.next().and_then(|v| v.parse::<i64>().ok()) else {
                continue;
            };
            if time < 0 || events.last().is_some_and(|last| last.time >= time) {
                continue;
            }
            let component = |value: &str| {
                value
                    .parse::<f64>()
                    .ok()
                    .filter(|n| (0.0..=1.0).contains(n))
            };
            let point = fields
                .next()
                .and_then(component)
                .zip(fields.next().and_then(component));
            let click = fields.next() == Some("1") && point.is_some();
            events.push(Event { time, point, click });
        }
        Self(events)
    }

    pub(super) fn at(&self, time: i64) -> Pointer {
        let idx = self.0.partition_point(|event| event.time <= time);
        let last = idx.checked_sub(1).map(|i| self.0[i]);
        let next = self.0.get(idx);
        let mut point = last
            .filter(|event| time - event.time < TICKS / 2)
            .and_then(|event| event.point);
        if let (Some((x, y)), Some(last), Some(next)) = (point, last, next) {
            if let Some((x2, y2)) = next.point.filter(|_| next.time - last.time < TICKS / 2) {
                let t = (time - last.time) as f64 / (next.time - last.time) as f64;
                point = Some((x + (x2 - x) * t, y + (y2 - y) * t));
            }
        }
        let click = self.0[..idx]
            .iter()
            .rev()
            .take_while(|event| time - event.time < 2 * TICKS)
            .find(|event| event.click);
        let recent_click = click.and_then(|event| {
            event
                .point
                .map(|(x, y)| (x, y, (time - event.time) as f64 / TICKS as f64))
        });
        Pointer {
            point,
            recent_click,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_metadata_respects_aspect_ratio_and_interpolates_between_samples() {
        let bounds = RECT {
            left: -500,
            top: 100,
            right: -100,
            bottom: 300,
        };
        let normalized = normalize(bounds, POINT { x: -300, y: 100 }, (400, 400));
        assert_eq!(normalized, Some((0.5, 0.25)));
        let track = Track::read(
            "WacOS pointer track v1\n0,0.2,0.5,1\n400000,0.6,0.7,0\n900000,-,-,0\n".as_bytes(),
        );
        let pointer = track.at(200000);
        let (x, y) = pointer.point.unwrap();
        assert!((x - 0.4).abs() < 1e-8 && (y - 0.6).abs() < 1e-8);
        assert_eq!(pointer.recent_click, Some((0.2, 0.5, 0.02)));
        assert!(track.at(900000).point.is_none());
    }
}
