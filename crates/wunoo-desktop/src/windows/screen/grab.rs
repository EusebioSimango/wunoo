//! Pictures of one monitor. Windows hands them out as it shows them, and says when there is a new
//! one. Where it does not, as on some computers with two graphics chips, they are copied again and
//! again, and compared.

use std::{
    ptr, slice, thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use windows::{
    Win32::{
        Foundation::{E_ACCESSDENIED, HMODULE, POINT, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::{
                D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice,
                ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
            },
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION, DXGI_MODE_ROTATION_ROTATE90, DXGI_MODE_ROTATION_ROTATE270, DXGI_SAMPLE_DESC},
                CreateDXGIFactory1, DXGI_ERROR_ACCESS_DENIED, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_MODE_CHANGE_IN_PROGRESS, DXGI_ERROR_SESSION_DISCONNECTED,
                DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
            },
            Gdi::{
                BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW,
                HBITMAP, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, ReleaseDC, SRCCOPY, SelectObject,
            },
        },
        UI::WindowsAndMessaging::GetCursorPos,
    },
    core::Interface,
};
use wunoo_core::say;

use super::Film;
use crate::film::{Area, News, Source};

/// Monitors may be turned or changed.
const LOOK_ANYWAY: Duration = Duration::from_millis(500);
/// Windows shows nothing of a question for an administrator, or of a locked computer.
const HIDDEN: Duration = Duration::from_millis(100);
/// So long the first picture may take.
const TO_BEGIN: Duration = Duration::from_millis(700);
/// How often it is copied to compare it.
const EVERY: Duration = Duration::from_millis(33);

/// The graphics chip that draws the monitor.
#[derive(Clone)]
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
}

/// A picture, for as long as no other one is taken.
pub enum Taken<'a> {
    /// As the monitor has it, which may stand on its side.
    Card(&'a Gpu, &'a ID3D11Texture2D, DXGI_MODE_ROTATION),
    /// Blue, green, red and one byte that does not count for each pixel.
    Memory(&'a [u8]),
}

pub struct Grabber {
    monitor: HMONITOR,
    area: Area,
    way: Way,
    looked: Instant,
}
// SAFETY: used by one thread at a time.
unsafe impl Send for Grabber {}

enum Way {
    Card(Card),
    Memory(Memory),
}

impl Grabber {
    /// Of the monitor with the pointer on it: that is where the user is.
    pub fn new() -> Result<Self> {
        let mut at = POINT::default();
        // SAFETY: writes there. It fails while the computer is locked, and then it is the first one.
        let _ = unsafe { GetCursorPos(&mut at) };
        // SAFETY: only asks.
        let monitor = unsafe { MonitorFromPoint(at, MONITOR_DEFAULTTOPRIMARY) };
        let area = area(monitor).with_context(|| say!("This computer has no monitor"))?;
        let way = match Card::open(monitor) {
            Ok(c) => Way::Card(c),
            Err(e) => {
                tracing::info!("pictures of the screen take the long way: {e:#}");
                Way::Memory(Memory::new(area)?)
            }
        };
        Ok(Self { monitor, area, way, looked: Instant::now() })
    }

    #[cfg(test)]
    pub fn is_long_way(&self) -> bool {
        matches!(self.way, Way::Memory(_))
    }
}

/// Where that monitor is, in dots. `None` if it is gone.
pub fn area(monitor: HMONITOR) -> Option<Area> {
    let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: writes there.
    let there = unsafe { GetMonitorInfoW(monitor, &mut i) }.as_bool();
    let RECT { left, top, right, bottom } = i.rcMonitor;
    (there && right > left && bottom > top).then(|| (left as i16, top as i16, (right - left) as u16, (bottom - top) as u16))
}

impl Source for Grabber {
    fn area(&self) -> Area {
        self.area
    }

    fn anew(self) -> Result<Self> {
        // While monitors change there may be none for a moment.
        drop(self);
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            match Self::new() {
                Err(_) if Instant::now() < until => thread::sleep(HIDDEN),
                r => return r,
            }
        }
    }

    fn work_for(&mut self, _: &Film, _: (u32, u32)) -> Result<()> {
        Ok(())
    }

    fn changed(&mut self, wait: Duration) -> Result<News> {
        let until = Instant::now() + wait;
        loop {
            if self.looked.elapsed() >= LOOK_ANYWAY {
                self.looked = Instant::now();
                match area(self.monitor) {
                    Some(a) if (a.2, a.3) == (self.area.2, self.area.3) => self.area = a,
                    _ => return Ok(News::Resized),
                }
            }
            let left = until.saturating_duration_since(Instant::now());
            let new = match &mut self.way {
                Way::Card(c) => match c.next(left) {
                    Ok(n) => n,
                    Err(e) => {
                        // A new driver, or another monitor in its place.
                        tracing::info!("pictures of the screen begin again: {e:#}");
                        thread::sleep(HIDDEN);
                        return Ok(News::Resized);
                    }
                },
                Way::Memory(m) => m.next(left)?,
            };
            if new {
                return Ok(News::Drawn);
            }
            if Instant::now() >= until {
                return Ok(News::Nothing);
            }
        }
    }

    /// The screen as it is now.
    fn take(&mut self) -> Result<Option<Taken<'_>>> {
        let size = (u32::from(self.area.2), u32::from(self.area.3));
        match &mut self.way {
            Way::Card(c) => {
                let until = Instant::now() + TO_BEGIN;
                while !c.begun && Instant::now() < until {
                    if c.next(HIDDEN).is_err() {
                        return Ok(None);
                    }
                }
                // If there still is none, it is hidden for now, and black.
                Ok((c.size() == size || !c.begun).then_some(Taken::Card(&c.gpu, &c.last, c.turned)))
            }
            Way::Memory(m) => {
                if !m.begun {
                    m.next(Duration::ZERO)?;
                }
                Ok(Some(Taken::Memory(&m.last)))
            }
        }
    }
}

struct Card {
    gpu: Gpu,
    output: IDXGIOutput1,
    /// `None` while Windows hides what is on it.
    all: Option<IDXGIOutputDuplication>,
    last: ID3D11Texture2D,
    begun: bool,
    turned: DXGI_MODE_ROTATION,
}

impl Card {
    fn open(monitor: HMONITOR) -> Result<Self> {
        // SAFETY: all of it as Windows wants it, with places that are there until it returns.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            for a in 0.. {
                let Ok(adapter) = factory.EnumAdapters1(a) else { break };
                for o in 0.. {
                    let Ok(output) = adapter.EnumOutputs(o) else { break };
                    let about = output.GetDesc()?;
                    if about.Monitor != monitor {
                        continue;
                    }
                    let (mut device, mut context) = (None, None);
                    let (how, out) = (D3D11_CREATE_DEVICE_BGRA_SUPPORT, (Some(&raw mut device), Some(&raw mut context)));
                    D3D11CreateDevice(&adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), how, None, D3D11_SDK_VERSION, out.0, None, out.1)
                        .context("the graphics chip does not help")?;
                    let gpu = Gpu { device: device.context("no chip")?, context: context.context("no chip")? };
                    let (r, turned) = (about.DesktopCoordinates, about.Rotation);
                    let last = texture(&gpu.device, turn(((r.right - r.left) as u32, (r.bottom - r.top) as u32), turned))?;
                    let mut me = Self { gpu, output: output.cast()?, all: None, last, begun: false, turned };
                    me.ask()?;
                    return Ok(me);
                }
            }
        }
        bail!("no graphics chip shows this monitor")
    }

    /// Windows is asked for the pictures. It is no failure if they are hidden for now.
    fn ask(&mut self) -> Result<()> {
        // SAFETY: with the chip that draws the monitor.
        match unsafe { self.output.DuplicateOutput(&self.gpu.device) } {
            Ok(a) => self.all = Some(a),
            Err(e) if is_hidden(&e) => self.all = None,
            Err(e) => return Err(e).with_context(|| say!("Windows does not hand out its pictures")),
        }
        Ok(())
    }

    /// As it stands before those who look at it.
    fn size(&self) -> (u32, u32) {
        let d = about(&self.last);
        turn((d.Width, d.Height), self.turned)
    }

    /// Waits for a new picture, but not longer than that. False if there is none.
    fn next(&mut self, wait: Duration) -> Result<bool> {
        if self.all.is_none() {
            self.ask()?;
        }
        let Some(all) = self.all.clone() else {
            thread::sleep(wait.min(HIDDEN));
            return Ok(false);
        };
        let (mut info, mut picture) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
        // SAFETY: writes there, and what it gives is given back before the next one.
        unsafe {
            match all.AcquireNextFrame(wait.as_micros().div_ceil(1000) as u32, &mut info, &mut picture) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
                Err(e) if is_hidden(&e) => {
                    self.all = None;
                    return Ok(false);
                }
                Err(e) => return Err(e.into()),
            }
            // Otherwise it was only the pointer, which is not in it.
            let new = info.LastPresentTime != 0 || !self.begun;
            let copied = if let Some(p) = picture.filter(|_| new) { self.keep(&p.cast()?) } else { Ok(()) };
            let _ = all.ReleaseFrame();
            copied?;
            Ok(new)
        }
    }

    fn keep(&mut self, picture: &ID3D11Texture2D) -> Result<()> {
        let (d, l) = (about(picture), about(&self.last));
        if d.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
            bail!("pictures of a kind that Wunoo does not know: {:?}", d.Format);
        }
        if (d.Width, d.Height) != (l.Width, l.Height) {
            self.last = texture(&self.gpu.device, (d.Width, d.Height))?;
        }
        // SAFETY: both are of this chip, and alike.
        unsafe { self.gpu.context.CopyResource(&self.last, picture) };
        self.begun = true;
        Ok(())
    }
}

/// Not for ever: somebody is asked for a password, or a game takes over the monitor.
fn is_hidden(e: &windows::core::Error) -> bool {
    [E_ACCESSDENIED, DXGI_ERROR_ACCESS_DENIED, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_SESSION_DISCONNECTED, DXGI_ERROR_MODE_CHANGE_IN_PROGRESS].contains(&e.code())
}

fn turn((w, h): (u32, u32), by: DXGI_MODE_ROTATION) -> (u32, u32) {
    if by == DXGI_MODE_ROTATION_ROTATE90 || by == DXGI_MODE_ROTATION_ROTATE270 { (h, w) } else { (w, h) }
}

fn about(t: &ID3D11Texture2D) -> D3D11_TEXTURE2D_DESC {
    let mut d = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: writes there.
    unsafe { t.GetDesc(&mut d) };
    d
}

/// One that the chip can read, black at first.
fn texture(device: &ID3D11Device, (w, h): (u32, u32)) -> Result<ID3D11Texture2D> {
    let d = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let mut t = None;
    // SAFETY: writes there.
    unsafe { device.CreateTexture2D(&d, None, Some(&mut t)) }.context("no room for a picture of the screen")?;
    t.context("no room for a picture of the screen")
}

/// Without a graphics chip that hands out its pictures.
struct Memory {
    screen: HDC,
    to: HDC,
    bitmap: HBITMAP,
    dots: *const u8,
    at: (i32, i32),
    size: (i32, i32),
    last: Vec<u8>,
    begun: bool,
    looked: Instant,
}

impl Memory {
    fn new((x, y, w, h): Area) -> Result<Self> {
        let (w, h) = (i32::from(w), i32::from(h));
        let how = BITMAPINFO {
            // From the top to the bottom.
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
            ..Default::default()
        };
        // SAFETY: all of it is given back when this is dropped.
        unsafe {
            let screen = GetDC(None);
            let to = CreateCompatibleDC(Some(screen));
            let mut dots = ptr::null_mut();
            let bitmap = CreateDIBSection(Some(screen), &how, DIB_RGB_COLORS, &mut dots, None, 0);
            let bitmap = bitmap.inspect_err(|_| {
                let _ = DeleteDC(to);
                ReleaseDC(None, screen);
            })?;
            SelectObject(to, bitmap.into());
            let last = vec![0; (w * h * 4) as usize];
            Ok(Self { screen, to, bitmap, dots: dots.cast(), at: (x.into(), y.into()), size: (w, h), last, begun: false, looked: Instant::now() - EVERY })
        }
    }

    fn next(&mut self, wait: Duration) -> Result<bool> {
        let rest = EVERY.saturating_sub(self.looked.elapsed());
        thread::sleep(rest.min(wait));
        if rest > wait && self.begun {
            return Ok(false);
        }
        self.looked = Instant::now();
        // SAFETY: both have at least that size, and nothing draws there once it is done.
        let now = unsafe {
            if BitBlt(self.to, 0, 0, self.size.0, self.size.1, Some(self.screen), self.at.0, self.at.1, SRCCOPY).is_err() {
                // Hidden for now.
                thread::sleep(wait.min(HIDDEN));
                return Ok(false);
            }
            let _ = windows::Win32::Graphics::Gdi::GdiFlush();
            slice::from_raw_parts(self.dots, self.last.len())
        };
        let new = !self.begun || now != &self.last[..];
        if new {
            self.last.copy_from_slice(now);
        }
        self.begun = true;
        Ok(new)
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: not used after this.
        unsafe {
            let _ = DeleteDC(self.to);
            let _ = DeleteObject(self.bitmap.into());
            ReleaseDC(None, self.screen);
        }
    }
}
