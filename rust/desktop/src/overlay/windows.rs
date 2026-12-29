//! Per-pixel alpha overlay. The session worker creates and destroys every
//! window and GDI object on the same thread. Pixel coordinates are physical.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows::Win32::Foundation::{
    COLORREF, GlobalFree, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use super::{Canvas, Color, Mark, Scene, color, draw, global_rect, num, points, text};
use freefall_client_core::drawing::DrawFeedback;
use serde_json::json;

pub(super) struct Surface {
    hwnd: HWND,
    interaction: Box<Mutex<Interaction>>,
}

#[derive(Clone, Debug)]
pub(super) struct WindowAnchor {
    hwnd: HWND,
    pid: u32,
    start_time: u64,
    origin: [i32; 2],
}
impl WindowAnchor {
    pub(super) fn same_window(&self, other: &Self) -> bool {
        self.hwnd == other.hwnd && self.pid == other.pid && self.start_time == other.start_time
    }
}

#[derive(Debug)]
pub(super) enum Action {
    Dismiss(Instant),
    EraseWindow(Instant),
    Clear,
    Copy(Instant),
    Insert(Instant),
    Scroll(Instant, i32),
}
#[derive(Clone)]
struct Hit {
    born: Instant,
    rect: [f64; 4],
    card: bool,
    answer: bool,
    scale: f64,
    window: bool,
}
#[derive(Default)]
struct Interaction {
    hits: Vec<Hit>,
    actions: Vec<Action>,
}
impl Interaction {
    fn hit(&self, point: POINT) -> Option<Hit> {
        self.hits
            .iter()
            .rev()
            .find(|hit| {
                let [x, y, w, h] = hit.rect;
                f64::from(point.x) >= x
                    && f64::from(point.x) < x + w
                    && f64::from(point.y) >= y
                    && f64::from(point.y) < y + h
            })
            .cloned()
    }
}

impl Surface {
    pub(super) fn new() -> Result<Self, String> {
        static CLASS: OnceLock<Result<(), String>> = OnceLock::new();
        CLASS
            .get_or_init(|| unsafe {
                let instance = GetModuleHandleW(None).map_err(|error| error.to_string())?;
                let class = WNDCLASSW {
                    lpfnWndProc: Some(window_proc),
                    hInstance: HINSTANCE(instance.0),
                    lpszClassName: w!("FreefallRustDrawingSurface"),
                    ..Default::default()
                };
                if RegisterClassW(&class) == 0 {
                    return Err(format!(
                        "cannot register drawing window: {}",
                        windows::core::Error::from_thread()
                    ));
                }
                Ok(())
            })
            .clone()?;
        unsafe {
            let interaction = Box::new(Mutex::new(Interaction::default()));
            let instance = GetModuleHandleW(None).map_err(|error| error.to_string())?;
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                w!("FreefallRustDrawingSurface"),
                w!("Freefall drawing"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(HINSTANCE(instance.0)),
                Some((&*interaction as *const Mutex<Interaction>).cast()),
            )
            .map_err(|error| format!("cannot create drawing surface: {error}"))?;
            let surface = Self { hwnd, interaction };
            // Refuse an overlay that could be fed back into a screen capture.
            SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)
                .map_err(|error| format!("cannot exclude drawing surface from capture: {error}"))?;
            Ok(surface)
        }
    }

    pub(super) fn present(&mut self, scene: &Scene) -> Result<(), String> {
        let Some(last) = scene.marks.last() else {
            if let Ok(mut interaction) = self.interaction.lock() {
                interaction.hits.clear();
            }
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            return Ok(());
        };
        let region = last.mapping.region;
        let width = region[2].ceil() as usize;
        let height = region[3].ceil() as usize;
        if region[0] < f64::from(i32::MIN)
            || region[0] > f64::from(i32::MAX)
            || region[1] < f64::from(i32::MIN)
            || region[1] > f64::from(i32::MAX)
            || width > i32::MAX as usize
            || height > i32::MAX as usize
        {
            return Err("drawing surface coordinates exceed Windows limits".into());
        }
        let mut canvas = Canvas::new(width, height)?;
        for mark in scene.marks.iter().filter(|mark| scene.visible(mark)) {
            paint(&mut canvas, mark, region)?;
        }
        if let Ok(mut interaction) = self.interaction.lock() {
            interaction.hits = scene
                .marks
                .iter()
                .filter(|mark| scene.visible(mark))
                .map(|mark| Hit {
                    born: mark.born,
                    rect: global_rect(mark.mapping, mark.bounds),
                    card: ["card", "answer"].contains(&draw::base_verb(&mark.command.verb)),
                    answer: draw::base_verb(&mark.command.verb) == "answer",
                    scale: mark.mapping.region[2] / f64::from(mark.mapping.frame[0]),
                    window: mark.anchor.is_some(),
                })
                .collect();
        }
        let bitmap = Dib::new(width, height)?;
        unsafe {
            std::ptr::copy_nonoverlapping(canvas.pixels.as_ptr(), bitmap.bits, canvas.pixels.len());
            let destination = POINT {
                x: region[0].floor() as i32,
                y: region[1].floor() as i32,
            };
            let size = SIZE {
                cx: width as i32,
                cy: height as i32,
            };
            let source = POINT::default();
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&destination),
                Some(&size),
                Some(bitmap.dc),
                Some(&source),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .map_err(|error| format!("drawing upload failed: {error}"))?;
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                destination.x,
                destination.y,
                size.cx,
                size.cy,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .map_err(|error| format!("drawing presentation failed: {error}"))?;
        }
        Ok(())
    }

    pub(super) fn pump(&self) {
        unsafe {
            let mut message = MSG::default();
            for _ in 0..64 {
                if !PeekMessageW(&mut message, Some(self.hwnd), 0, 0, PM_REMOVE).as_bool() {
                    break;
                }
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    pub(super) fn actions(&self) -> Vec<Action> {
        self.pump();
        self.interaction
            .lock()
            .map(|mut state| std::mem::take(&mut state.actions))
            .unwrap_or_default()
    }

    pub(super) fn track(&self, scene: &mut Scene) -> (bool, Vec<DrawFeedback>) {
        let mut changed = false;
        let mut moved = Vec::new();
        let mut dismissed = Vec::new();
        let before = scene.marks.clone();
        scene.marks.retain_mut(|mark| {
            if !mark.anchor_checked {
                mark.anchor_checked = true;
                let rect = global_rect(mark.mapping, mark.bounds);
                mark.anchor = window_at([rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5]);
                return true;
            }
            if mark.element.is_some() {
                return true;
            }
            let Some(anchor) = &mut mark.anchor else {
                return true;
            };
            let mut pid = 0;
            let mut rect = RECT::default();
            let alive = unsafe {
                GetWindowThreadProcessId(anchor.hwnd, Some(&mut pid));
                IsWindowVisible(anchor.hwnd).as_bool()
                    && !IsIconic(anchor.hwnd).as_bool()
                    && GetWindowRect(anchor.hwnd, &mut rect).is_ok()
            };
            if !alive
                || pid != anchor.pid
                || freefall_windows::win::probe::start_time(pid) != Some(anchor.start_time)
            {
                if let Some(id) = mark.id() {
                    dismissed.push(id.to_owned());
                }
                changed = true;
                return false;
            }
            let next = [rect.left, rect.top];
            if next != anchor.origin {
                let dx = (i64::from(next[0]) - i64::from(anchor.origin[0])) as f64
                    * f64::from(mark.mapping.frame[0])
                    / mark.mapping.region[2];
                let dy = (i64::from(next[1]) - i64::from(anchor.origin[1])) as f64
                    * f64::from(mark.mapping.frame[1])
                    / mark.mapping.region[3];
                anchor.origin = next;
                translate(mark, dx, dy);
                if let Some(id) = mark.id() {
                    moved.push(id.to_owned());
                }
                changed = true;
            }
            true
        });
        for mark in before
            .iter()
            .filter(|mark| mark.kept() && !scene.marks.iter().any(|next| next.born == mark.born))
        {
            scene
                .budget
                .dismissed(&mark.id().map(|id| vec![id.to_owned()]).unwrap_or_default());
        }
        let mut events = Vec::new();
        if !moved.is_empty() {
            events.push(DrawFeedback::Event(
                json!({"kind":"moved","ids":moved,"by":"client"}),
            ));
        }
        if !dismissed.is_empty() {
            events.push(DrawFeedback::Event(
                json!({"kind":"dismissed","ids":dismissed,"by":"client"}),
            ));
        }
        (changed, events)
    }

    pub(super) fn copy_text(&self, text: &str) -> Result<(), String> {
        unsafe {
            OpenClipboard(Some(self.hwnd))
                .map_err(|error| format!("cannot open clipboard: {error}"))?;
            struct Clipboard;
            impl Drop for Clipboard {
                fn drop(&mut self) {
                    unsafe {
                        let _ = CloseClipboard();
                    }
                }
            }
            let _clipboard = Clipboard;
            let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
            let memory = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2)
                .map_err(|error| format!("cannot allocate clipboard: {error}"))?;
            let pointer = GlobalLock(memory);
            if pointer.is_null() {
                let _ = GlobalFree(Some(memory));
                return Err("cannot lock clipboard text".into());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), pointer.cast::<u16>(), wide.len());
            let _ = GlobalUnlock(memory);
            if let Err(error) = EmptyClipboard() {
                let _ = GlobalFree(Some(memory));
                return Err(format!("cannot clear clipboard: {error}"));
            }
            if let Err(error) = SetClipboardData(13, Some(HANDLE(memory.0))) {
                let _ = GlobalFree(Some(memory));
                return Err(format!("cannot set clipboard text: {error}"));
            }
            Ok(())
        }
    }
}

fn translate(mark: &mut Mark, dx: f64, dy: f64) {
    if draw::base_verb(&mark.command.verb) == "answer" && !mark.command.args.contains_key("x") {
        mark.command.args.insert("x".into(), json!(20.0));
        mark.command.args.insert("y".into(), json!(20.0));
    }
    for (key, delta) in [
        ("x", dx),
        ("y", dy),
        ("x1", dx),
        ("y1", dy),
        ("x2", dx),
        ("y2", dy),
    ] {
        if let Some(value) = mark.command.args.get_mut(key)
            && let Some(number) = value.as_f64()
        {
            *value = json!(number + delta);
        }
    }
    if let Some(points) = mark
        .command
        .args
        .get_mut("pts")
        .and_then(serde_json::Value::as_array_mut)
    {
        for point in points {
            if let Some(pair) = point.as_array_mut()
                && pair.len() == 2
            {
                pair[0] = json!(pair[0].as_f64().unwrap_or(0.0) + dx);
                pair[1] = json!(pair[1].as_f64().unwrap_or(0.0) + dy);
            }
        }
    }
    mark.bounds[0] += dx;
    mark.bounds[1] += dy;
}

fn window_at(point: [f64; 2]) -> Option<WindowAnchor> {
    struct Search {
        point: [f64; 2],
        found: Option<WindowAnchor>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> windows::core::BOOL {
        unsafe {
            let search = &mut *(param.0 as *mut Search);
            let mut rect = RECT::default();
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == std::process::id()
                || !IsWindowVisible(hwnd).as_bool()
                || IsIconic(hwnd).as_bool()
                || GetWindowRect(hwnd, &mut rect).is_err()
            {
                return true.into();
            }
            if search.point[0] >= f64::from(rect.left)
                && search.point[0] < f64::from(rect.right)
                && search.point[1] >= f64::from(rect.top)
                && search.point[1] < f64::from(rect.bottom)
                && let Some(start_time) = freefall_windows::win::probe::start_time(pid)
            {
                search.found = Some(WindowAnchor {
                    hwnd,
                    pid,
                    start_time,
                    origin: [rect.left, rect.top],
                });
                return false.into();
            }
            true.into()
        }
    }
    let mut search = Search { point, found: None };
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM((&mut search as *mut Search) as isize));
    }
    search.found
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        unsafe {
            let create = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        }
    }
    let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Mutex<Interaction>;
    if message == WM_NCDESTROY {
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        }
    }
    if !pointer.is_null()
        && [WM_NCHITTEST, WM_LBUTTONUP, WM_CONTEXTMENU, WM_MOUSEWHEEL].contains(&message)
    {
        let mut point = POINT {
            x: i32::from(lparam.0 as u16 as i16),
            y: i32::from((lparam.0 as u32 >> 16) as u16 as i16),
        };
        if message == WM_LBUTTONUP {
            unsafe {
                let _ = ClientToScreen(hwnd, &mut point);
            }
        }
        if point.x == -1 && point.y == -1 {
            unsafe {
                let _ = GetCursorPos(&mut point);
            }
        }
        let hit = unsafe { &*pointer }
            .lock()
            .ok()
            .and_then(|state| state.hit(point));
        if message == WM_NCHITTEST {
            return LRESULT(if hit.is_some() {
                HTCLIENT as isize
            } else {
                HTTRANSPARENT as isize
            });
        }
        if let Some(hit) = hit {
            let action = match message {
                WM_CONTEXTMENU => unsafe { context_menu(hwnd, &hit, point) },
                WM_MOUSEWHEEL if hit.card => Some(Action::Scroll(
                    hit.born,
                    -i32::from((wparam.0 >> 16) as u16 as i16) / 120 * 65,
                )),
                WM_LBUTTONUP if !hit.card => Some(Action::Dismiss(hit.born)),
                WM_LBUTTONUP
                    if f64::from(point.y) < hit.rect[1] + 25.0 * hit.scale
                        && f64::from(point.x) > hit.rect[0] + hit.rect[2] - 25.0 * hit.scale =>
                {
                    Some(Action::Dismiss(hit.born))
                }
                WM_LBUTTONUP
                    if hit.answer
                        && f64::from(point.y) > hit.rect[1] + hit.rect[3] - 30.0 * hit.scale =>
                {
                    Some(if f64::from(point.x) > hit.rect[0] + hit.rect[2] * 0.5 {
                        Action::Insert(hit.born)
                    } else {
                        Action::Copy(hit.born)
                    })
                }
                _ => None,
            };
            if let Some(action) = action
                && let Ok(mut state) = unsafe { &*pointer }.lock()
                && state.actions.len() < 64
            {
                state.actions.push(action);
            }
            return LRESULT(0);
        }
    }
    match message {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

unsafe fn context_menu(hwnd: HWND, hit: &Hit, point: POINT) -> Option<Action> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        struct Menu(HMENU);
        impl Drop for Menu {
            fn drop(&mut self) {
                unsafe {
                    let _ = DestroyMenu(self.0);
                }
            }
        }
        let _menu = Menu(menu);
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Erase this drawing"));
        if hit.window {
            let _ = AppendMenuW(menu, MF_STRING, 5, w!("Erase drawings in this window"));
        }
        let _ = AppendMenuW(menu, MF_STRING, 2, w!("Erase all drawings"));
        if hit.card {
            let _ = AppendMenuW(menu, MF_STRING, 3, w!("Copy text"));
        }
        if hit.answer {
            let _ = AppendMenuW(menu, MF_STRING, 4, w!("Insert answer"));
        }
        match TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            None,
            hwnd,
            None,
        )
        .0
        {
            1 => Some(Action::Dismiss(hit.born)),
            2 => Some(Action::Clear),
            3 => Some(Action::Copy(hit.born)),
            4 => Some(Action::Insert(hit.born)),
            5 => Some(Action::EraseWindow(hit.born)),
            _ => None,
        }
    }
}

struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
}

impl Dib {
    fn new(width: usize, height: usize) -> Result<Self, String> {
        let count = width
            .checked_mul(height)
            .filter(|count| *count <= 33_554_432)
            .ok_or("text bitmap exceeds 32 megapixels")?;
        if width == 0 || height == 0 || width > i32::MAX as usize || height > i32::MAX as usize {
            return Err("invalid drawing bitmap dimensions".into());
        }
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err("cannot allocate drawing context".into());
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = null_mut();
            let bitmap = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                Ok(bitmap) if !bits.is_null() => bitmap,
                Ok(bitmap) => {
                    let _ = DeleteObject(HGDIOBJ(bitmap.0));
                    let _ = DeleteDC(dc);
                    return Err("drawing bitmap has no pixel storage".into());
                }
                Err(error) => {
                    let _ = DeleteDC(dc);
                    return Err(format!("cannot allocate drawing bitmap: {error}"));
                }
            };
            let previous = SelectObject(dc, HGDIOBJ(bitmap.0));
            if previous.is_invalid() || previous.0 as isize == -1 {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(dc);
                return Err("cannot select drawing bitmap".into());
            }
            std::ptr::write_bytes(bits, 0, count * 4);
            Ok(Self {
                dc,
                bitmap,
                previous,
                bits: bits.cast(),
            })
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

struct Font {
    dc: HDC,
    font: HFONT,
    previous: HGDIOBJ,
}
impl Font {
    fn new(dc: HDC, height: f64, bold: bool) -> Result<Self, String> {
        unsafe {
            let font = CreateFontW(
                -(height.round().clamp(8.0, 144.0) as i32),
                0,
                0,
                0,
                if bold { 700 } else { 400 },
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                0,
                w!("Segoe UI"),
            );
            if font.is_invalid() {
                return Err("cannot allocate drawing font".into());
            }
            let previous = SelectObject(dc, HGDIOBJ(font.0));
            if previous.is_invalid() || previous.0 as isize == -1 {
                let _ = DeleteObject(HGDIOBJ(font.0));
                return Err("cannot select drawing font".into());
            }
            Ok(Self { dc, font, previous })
        }
    }
}
impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(HGDIOBJ(self.font.0));
        }
    }
}

fn paint(canvas: &mut Canvas, mark: &Mark, region: [f64; 4]) -> Result<(), String> {
    let mapping = mark.mapping;
    let sx = mapping.region[2] / f64::from(mapping.frame[0]);
    let sy = mapping.region[3] / f64::from(mapping.frame[1]);
    let scale = (sx + sy) * 0.5;
    let point = |p: [f64; 2]| {
        [
            mapping.region[0] + p[0] * sx - region[0],
            mapping.region[1] + p[1] * sy - region[1],
        ]
    };
    let rectangle = |r: [f64; 4]| {
        let p = point([r[0], r[1]]);
        [p[0], p[1], r[2] * sx, r[3] * sy]
    };
    let clip = global_rect(mapping, mark.bounds);
    canvas.clip = Some([
        (clip[0] - region[0]).ceil() as i32,
        (clip[1] - region[1]).ceil() as i32,
        (clip[0] + clip[2] - region[0]).floor() as i32,
        (clip[1] + clip[3] - region[1]).floor() as i32,
    ]);
    let command = &mark.command;
    let verb = draw::base_verb(&command.verb);
    let age = mark.born.elapsed().as_secs_f64();
    let opacity = if mark.kept() {
        1.0
    } else {
        ((6.0 - age) / 0.5).clamp(0.0, 1.0)
    };
    let ink = color(command, opacity);
    let halo = Color {
        r: 15,
        g: 18,
        b: 25,
        a: (opacity * 160.0) as u8,
    };
    let width = command
        .args
        .get("width")
        .and_then(serde_json::Value::as_f64)
        .unwrap_or(if verb == "marker" { 16.0 } else { 3.0 })
        * scale;
    let element = command.args.get("element").map(|element| {
        [
            element["x"].as_f64().unwrap_or(0.0),
            element["y"].as_f64().unwrap_or(0.0),
            element["w"].as_f64().unwrap_or(0.0),
            element["h"].as_f64().unwrap_or(0.0),
        ]
    });
    let bounds = element.unwrap_or([
        num(command, "x"),
        num(command, "y"),
        num(command, "w"),
        num(command, "h"),
    ]);
    let center = element.map_or([num(command, "x"), num(command, "y")], |r| {
        [r[0] + r[2] * 0.5, r[1] + r[3] * 0.5]
    });
    let mut caption = None;
    match verb {
        "box" | "highlight" => {
            let rect = rectangle(bounds);
            canvas.fill(
                rect,
                Color {
                    a: (opacity * if verb == "highlight" { 65.0 } else { 20.0 }) as u8,
                    ..ink
                },
            );
            canvas.outline(rect, width + 2.0, halo);
            canvas.outline(rect, width, ink);
            caption = Some(point([bounds[0], bounds[1] + bounds[3] + 3.0]));
        }
        "circle" | "ellipse" => {
            let rect = if verb == "circle" && element.is_none() {
                let r = num(command, "r");
                [center[0] - r, center[1] - r, r * 2.0, r * 2.0]
            } else {
                bounds
            };
            let path: Vec<[f64; 2]> = (0..=128)
                .map(|index| {
                    let angle = f64::from(index) * std::f64::consts::TAU / 128.0;
                    point([
                        rect[0] + rect[2] * 0.5 + angle.cos() * rect[2] * 0.5,
                        rect[1] + rect[3] * 0.5 + angle.sin() * rect[3] * 0.5,
                    ])
                })
                .collect();
            path_lines(canvas, &path, f64::INFINITY, width + 2.0, halo);
            path_lines(canvas, &path, f64::INFINITY, width, ink);
            caption = Some(point([rect[0], rect[1] + rect[3] + 3.0]));
        }
        "line" | "arrow" => {
            let (a, b) = element.map_or(
                (
                    [num(command, "x1"), num(command, "y1")],
                    [num(command, "x2"), num(command, "y2")],
                ),
                |r| ([r[0], r[1]], [r[0] + r[2], r[1] + r[3]]),
            );
            let (a, b) = (point(a), point(b));
            let curved = verb == "arrow"
                && command
                    .args
                    .get("straight")
                    .and_then(serde_json::Value::as_bool)
                    != Some(true);
            let control = [
                (a[0] + b[0]) * 0.5 - (b[1] - a[1]) * 0.12,
                (a[1] + b[1]) * 0.5 + (b[0] - a[0]) * 0.12,
            ];
            let path: Vec<[f64; 2]> = if curved {
                (0..=32)
                    .map(|i| {
                        let t = f64::from(i) / 32.0;
                        let u = 1.0 - t;
                        [
                            u * u * a[0] + 2.0 * u * t * control[0] + t * t * b[0],
                            u * u * a[1] + 2.0 * u * t * control[1] + t * t * b[1],
                        ]
                    })
                    .collect()
            } else {
                vec![a, b]
            };
            path_lines(canvas, &path, f64::INFINITY, width + 2.0, halo);
            path_lines(canvas, &path, f64::INFINITY, width, ink);
            if verb == "arrow" {
                let from = path[path.len() - 2];
                let angle = (b[1] - from[1]).atan2(b[0] - from[0]);
                let size = 11.0 * scale + width * 1.6;
                for offset in [-0.48f64, 0.48] {
                    let q = [
                        b[0] - size * (angle + offset).cos(),
                        b[1] - size * (angle + offset).sin(),
                    ];
                    canvas.line(b, q, width + 1.5, ink);
                }
            }
            caption = Some(a);
        }
        "stroke" | "pen" | "marker" => {
            let path: Vec<[f64; 2]> = points(command).into_iter().map(point).collect();
            let speed = command
                .args
                .get("speed")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(700.0)
                * scale;
            let distance = age * speed;
            if verb == "marker" {
                path_lines(
                    canvas,
                    &path,
                    distance,
                    width,
                    Color {
                        a: (f64::from(ink.a) * 0.38) as u8,
                        ..ink
                    },
                );
            } else {
                path_lines(canvas, &path, distance, width + 2.0, halo);
                path_lines(canvas, &path, distance, width, ink);
            }
        }
        "step" => {
            let p = point(center);
            let radius = 16.0 * scale;
            for y in (p[1] - radius).floor() as i32..(p[1] + radius).ceil() as i32 {
                for x in (p[0] - radius).floor() as i32..(p[0] + radius).ceil() as i32 {
                    let d = ((f64::from(x) + 0.5 - p[0]).powi(2)
                        + (f64::from(y) + 0.5 - p[1]).powi(2))
                    .sqrt();
                    canvas.blend(x, y, ink, (radius + 0.5 - d).clamp(0.0, 1.0));
                }
            }
            paint_text(
                canvas,
                &num(command, "n").to_string(),
                [
                    p[0] - radius + 4.0 * scale,
                    p[1] - 11.0 * scale,
                    radius * 2.0 - 8.0 * scale,
                    radius * 2.0,
                ],
                18.0 * scale,
                Color {
                    r: 255,
                    g: 255,
                    b: 255,
                    a: ink.a,
                },
                true,
            )?;
            caption = Some([p[0] + radius + 5.0 * scale, p[1] - 12.0 * scale]);
        }
        "label" | "text" | "card" | "answer" => {
            let rect = rectangle(mark.bounds);
            if verb == "text" {
                paint_text(
                    canvas,
                    &format!("F  {}", text(command)),
                    rect,
                    18.0 * scale,
                    ink,
                    false,
                )?;
            } else {
                canvas.fill(
                    rect,
                    Color {
                        r: 24,
                        g: 29,
                        b: 39,
                        a: (opacity * 242.0) as u8,
                    },
                );
                canvas.outline(rect, 1.5 * scale, ink);
                let pad = 10.0 * scale;
                let heading = if verb == "label" { "F" } else { "Freefall" };
                paint_text(
                    canvas,
                    heading,
                    [
                        rect[0] + pad,
                        rect[1] + 5.0 * scale,
                        rect[2] - pad * 2.0,
                        20.0 * scale,
                    ],
                    12.0 * scale,
                    ink,
                    true,
                )?;
                paint_text(
                    canvas,
                    "×",
                    [
                        rect[0] + rect[2] - 22.0 * scale,
                        rect[1] + 3.0 * scale,
                        20.0 * scale,
                        22.0 * scale,
                    ],
                    18.0 * scale,
                    ink,
                    true,
                )?;
                paint_text_scrolled(
                    canvas,
                    text(command),
                    [
                        rect[0] + pad,
                        rect[1] + 26.0 * scale,
                        (rect[2] - pad * 2.0).max(1.0),
                        (rect[3] - if verb == "answer" { 60.0 } else { 34.0 } * scale).max(1.0),
                    ],
                    18.0 * scale,
                    Color {
                        r: 245,
                        g: 248,
                        b: 255,
                        a: ink.a,
                    },
                    false,
                    mark.scroll * scale,
                )?;
                if verb == "answer" {
                    let footer = [
                        rect[0],
                        rect[1] + rect[3] - 29.0 * scale,
                        rect[2],
                        29.0 * scale,
                    ];
                    canvas.fill(
                        footer,
                        Color {
                            r: 40,
                            g: 48,
                            b: 63,
                            a: (opacity * 250.0) as u8,
                        },
                    );
                    paint_text(
                        canvas,
                        "Copy",
                        [
                            footer[0] + pad,
                            footer[1] + 5.0 * scale,
                            footer[2] * 0.5 - pad,
                            22.0 * scale,
                        ],
                        13.0 * scale,
                        ink,
                        true,
                    )?;
                    paint_text(
                        canvas,
                        "Insert answer",
                        [
                            footer[0] + footer[2] * 0.5,
                            footer[1] + 5.0 * scale,
                            footer[2] * 0.5 - pad,
                            22.0 * scale,
                        ],
                        13.0 * scale,
                        ink,
                        true,
                    )?;
                }
            }
        }
        _ => return Err("unsupported drawing verb".into()),
    }
    if let Some(anchor) = caption.filter(|_| !text(command).is_empty()) {
        paint_text(
            canvas,
            text(command),
            [anchor[0], anchor[1], 520.0 * scale, 30.0 * scale],
            17.0 * scale,
            ink,
            true,
        )?;
    }
    canvas.clip = None;
    Ok(())
}

fn path_lines(
    canvas: &mut Canvas,
    path: &[[f64; 2]],
    mut remaining: f64,
    width: f64,
    color: Color,
) {
    for segment in path.windows(2) {
        if remaining <= 0.0 {
            break;
        }
        let (a, b) = (segment[0], segment[1]);
        let length = (b[0] - a[0]).hypot(b[1] - a[1]);
        let fraction = if length > 0.0 {
            (remaining / length).min(1.0)
        } else {
            1.0
        };
        canvas.line(
            a,
            [
                a[0] + (b[0] - a[0]) * fraction,
                a[1] + (b[1] - a[1]) * fraction,
            ],
            width,
            color,
        );
        remaining -= length;
    }
}

fn paint_text(
    canvas: &mut Canvas,
    text: &str,
    rect: [f64; 4],
    height: f64,
    color: Color,
    bold: bool,
) -> Result<(), String> {
    paint_text_scrolled(canvas, text, rect, height, color, bold, 0.0)
}

fn paint_text_scrolled(
    canvas: &mut Canvas,
    text: &str,
    rect: [f64; 4],
    height: f64,
    color: Color,
    bold: bool,
    scroll: f64,
) -> Result<(), String> {
    if text.is_empty() || rect[2] <= 0.0 || rect[3] <= 0.0 {
        return Ok(());
    }
    let width = rect[2].ceil().min(canvas.width as f64).max(1.0) as usize;
    let visible = rect[3].ceil().min(canvas.height as f64).max(1.0) as usize;
    let mut utf16: Vec<u16> = text.encode_utf16().collect();
    let measure = Dib::new(1, 1)?;
    let measure_font = Font::new(measure.dc, height, bold)?;
    let mut bounds = RECT {
        left: 0,
        top: 0,
        right: width as i32,
        bottom: 0,
    };
    unsafe {
        DrawTextW(
            measure.dc,
            &mut utf16,
            &mut bounds,
            DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX | DT_EXPANDTABS,
        );
    }
    drop(measure_font);
    drop(measure);
    let rows = (bounds.bottom.max(1) as usize).min(32_768);
    let dib = Dib::new(width, rows)?;
    let _font = Font::new(dib.dc, height, bold)?;
    bounds = RECT {
        left: 0,
        top: 0,
        right: width as i32,
        bottom: rows as i32,
    };
    let offset = (scroll.max(0.0) as usize).min(rows.saturating_sub(visible));
    unsafe {
        SetBkMode(dib.dc, TRANSPARENT);
        SetTextColor(dib.dc, COLORREF(0x00ff_ffff));
        if DrawTextW(
            dib.dc,
            &mut utf16,
            &mut bounds,
            DT_WORDBREAK | DT_NOPREFIX | DT_EXPANDTABS,
        ) == 0
        {
            return Err("drawing text failed".into());
        }
        let _ = GdiFlush();
        let pixels = std::slice::from_raw_parts(dib.bits, width * rows * 4);
        for y in 0..visible.min(rows - offset) {
            for x in 0..width {
                let index = ((y + offset) * width + x) * 4;
                let coverage =
                    f64::from(pixels[index].max(pixels[index + 1]).max(pixels[index + 2])) / 255.0;
                if coverage > 0.0 {
                    canvas.blend(
                        rect[0].floor() as i32 + x as i32,
                        rect[1].floor() as i32 + y as i32,
                        color,
                        coverage,
                    );
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use freefall_client_core::drawing::DrawRequest;
    use freefall_client_core::plan::Mapping;
    use std::time::Duration;
    fn make_scene(line: &str) -> Scene {
        Scene::new()
            .stage(
                &DrawRequest {
                    command: serde_json::from_value(
                        json!({"cmd_id":"fixture","line":line,"frame_seq":1}),
                    )
                    .unwrap(),
                    mapping: Mapping {
                        region: [-500.0, 0.0, 1000.0, 800.0],
                        frame: [1000, 800],
                    },
                    elements: Vec::new(),
                    secure_rects: Vec::new(),
                    allowed: None,
                },
                Instant::now(),
            )
            .unwrap()
    }
    #[test]
    fn all_shapes_render_into_memory_without_creating_a_window_or_sending_input() {
        for line in [
            "box 50 50 100 100",
            "highlight 50 50 100 100",
            "circle 100 100 30",
            "ellipse 50 50 100 60",
            "line 50 50 150 100",
            "arrow 50 50 150 100",
            "stroke 50 50 100 100 150 50",
            "pen 50 50 50 50 50 -50",
            "marker 50 50 50 50",
            "step 2 100 100",
            "label 50 50 \"Label\"",
            "text 50 50 \"Text\"",
            "card 50 50 \"Card\"",
            "answer \"An answer\"",
        ] {
            let mut scene = make_scene(&line.replace("\\\"", "\""));
            scene.marks[0].born = Instant::now() - Duration::from_secs(1);
            let mut canvas = Canvas::new(1000, 800).unwrap();
            paint(&mut canvas, &scene.marks[0], [-500.0, 0.0, 1000.0, 800.0]).unwrap();
            assert!(
                canvas
                    .pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|pixel| pixel[3] > 0),
                "{line}"
            );
        }
    }
    #[test]
    fn window_translation_updates_paths_in_frame_coordinates() {
        let mut scene = make_scene("stroke 50 50 100 100 150 50");
        translate(&mut scene.marks[0], -20.0, 15.0);
        assert_eq!(points(&scene.marks[0].command)[0], [30.0, 65.0]);
        let mut scene = make_scene("pen 50 50 50 50");
        translate(&mut scene.marks[0], -20.0, 15.0);
        assert_eq!(
            points(&scene.marks[0].command),
            [[30.0, 65.0], [80.0, 115.0]]
        );
    }
    #[test]
    fn hit_regions_handle_negative_monitor_coordinates() {
        let state = Interaction {
            hits: vec![Hit {
                born: Instant::now(),
                rect: [-600.0, 100.0, 200.0, 100.0],
                card: true,
                answer: true,
                scale: 2.0,
                window: true,
            }],
            actions: Vec::new(),
        };
        assert!(state.hit(POINT { x: -550, y: 120 }).is_some());
        assert!(state.hit(POINT { x: 0, y: 120 }).is_none());
    }
}
