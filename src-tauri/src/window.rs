use crate::platform::wide;
use crate::theme::{self, Button, Sample};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::*,
        Input::KeyboardAndMouse::{EnableWindow, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT},
        WindowsAndMessaging::*,
    },
};

pub struct Window {
    main: HWND,
    pages: [HWND; 5],
    fonts: [HFONT; 3],
}
pub enum Event {
    Click(i32),
    Select(i32),
    Slide(i32),
    Commit(i32),
    Tick,
}
// commctrl.h defines TBM_GETPOS as WM_USER with no offset.
pub const TBM_GETPOS: u32 = WM_USER;
const CHART: i32 = 1001;
const CHART_INFO: i32 = 1002;
const TILES: std::ops::RangeInclusive<i32> = 1010..=1017;
const SAMPLES: usize = 60;
const CHART_HINT: &str = "Last 60 samples     •     Hover over the chart to inspect a reading.";

thread_local! {
    static EVENTS: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
    static HISTORY: RefCell<Vec<Sample>> = const { RefCell::new(Vec::new()) };
    static HOVER: Cell<Option<usize>> = const { Cell::new(None) };
    static METERS: Cell<[Option<u32>; 4]> = const { Cell::new([None;4]) };
    static PAGE: Cell<i32> = const { Cell::new(0) };
}

// The dialog procedure can run inside a Windows modal loop. Queue input and let the outer
// message loop own application state, so nested messages cannot borrow it reentrantly.
unsafe extern "system" fn dialog(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    let event = match msg {
        WM_COMMAND => {
            let id = (wp & 0xffff) as i32;
            match (wp >> 16) as u32 {
                BN_CLICKED if matches!(id,20..=24|200..=204|240|241|301|302|304|305|401|402|501..=504) => {
                    Event::Click(id)
                }
                CBN_SELCHANGE if id == 10 => Event::Select(id),
                LBN_SELCHANGE if id == 300 => Event::Select(id),
                EN_KILLFOCUS if (220..225).contains(&id) => Event::Commit(id),
                _ => return 0,
            }
        }
        WM_HSCROLL if lp != 0 => Event::Slide(GetDlgCtrlID(lp as HWND)),
        WM_TIMER => Event::Tick,
        WM_INITDIALOG => return 1,
        WM_CLOSE => {
            DestroyWindow(hwnd);
            return 1;
        }
        WM_DESTROY if GetParent(hwnd).is_null() => {
            PostQuitMessage(0);
            return 1;
        }
        // One white surface for dialogs, labels, group boxes, check boxes and read-only edits.
        WM_CTLCOLORDLG | WM_CTLCOLORBTN => return GetStockObject(WHITE_BRUSH) as isize,
        WM_CTLCOLORSTATIC => {
            let dc = wp as HDC;
            let muted = matches!(
                GetDlgCtrlID(lp as HWND),
                11 | CHART_INFO | 1003 | 230..=234 | 244 | 308 | 309 | 405 | 406 | 506
            );
            SetTextColor(dc, if muted { theme::MUTED } else { theme::TEXT });
            SetBkColor(dc, theme::BACKGROUND);
            return GetStockObject(WHITE_BRUSH) as isize;
        }
        WM_DRAWITEM if lp != 0 => {
            let item = &*(lp as *const DRAWITEMSTRUCT);
            match item.CtlID as i32 {
                CHART => HISTORY.with_borrow(|h| theme::draw_chart(item, h, SAMPLES, HOVER.get())),
                13 => theme::draw_button(item, Button::Threshold),
                id if TILES.contains(&id) => {
                    let meter = METERS.get().get((id - 1010) as usize).copied().flatten();
                    theme::draw_tile(item, meter)
                }
                241 | 302 | 504 => theme::draw_button(item, Button::Destructive),
                301 | 305 | 402 | 501..=503 => theme::draw_button(item, Button::Secondary),
                id @ 20..=24 if PAGE.get() == id - 20 => {
                    theme::draw_button(item, Button::ActiveTab)
                }
                20..=24 => theme::draw_button(item, Button::Tab),
                _ => theme::draw_button(item, Button::Primary),
            }
            return 1;
        }
        _ => return 0,
    };
    EVENTS.with_borrow_mut(|q| {
        if !matches!(event, Event::Tick) || !matches!(q.back(), Some(Event::Tick)) {
            q.push_back(event);
        }
    });
    1
}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            if IsWindow(self.main) != 0 {
                DestroyWindow(self.main);
            }
            for font in self.fonts {
                DeleteObject(font);
            }
        }
    }
}

impl Window {
    pub fn new() -> Result<Self, String> {
        unsafe {
            InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_BAR_CLASSES,
            });
            let instance = GetModuleHandleW(std::ptr::null());
            let create = |id: usize, parent| {
                let h = CreateDialogParamW(instance, id as *const u16, parent, Some(dialog), 0);
                if h.is_null() {
                    Err(format!(
                        "Create dialog {id}: {}",
                        std::io::Error::last_os_error()
                    ))
                } else {
                    Ok(h)
                }
            };
            let main = create(100, null_mut())?;
            let icon = LoadIconW(instance, std::ptr::without_provenance(1));
            SendMessageW(main, WM_SETICON, ICON_BIG as usize, icon as isize);
            let mut area = RECT {
                left: 10,
                top: 53,
                right: 470,
                bottom: 275,
            };
            MapDialogRect(main, &mut area);
            let mut pages = [null_mut(); 5];
            for (i, slot) in pages.iter_mut().enumerate() {
                *slot = create(101 + i, main)?;
                SetWindowPos(
                    *slot,
                    null_mut(),
                    area.left,
                    area.top,
                    area.right - area.left,
                    area.bottom - area.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            // Share one heading font across pages.
            let heading = theme::derive_font(main, 123, FW_SEMIBOLD, None);
            let brand = theme::derive_font(main, 142, FW_BOLD, None);
            let mono = theme::derive_font(main, 95, FW_NORMAL, Some("Consolas"));
            let window = Self {
                main,
                pages,
                fonts: [heading, brand, mono],
            };
            for id in [1000, 243, 245, 306, 307, 404, 407, 408, 505] {
                window.send(id, WM_SETFONT, heading as usize, 0);
            }
            window.send(12, WM_SETFONT, brand as usize, 0);
            window.send(500, WM_SETFONT, mono as usize, 0);
            if SetTimer(main, 1, 1000, None) == 0 {
                return Err("Cannot start the desktop refresh timer.".into());
            }
            window.set(CHART_INFO, CHART_HINT);
            Ok(window)
        }
    }
    pub fn show(&self, page: usize) {
        PAGE.set(page as i32);
        for (i, p) in self.pages.iter().enumerate() {
            unsafe {
                ShowWindow(*p, if i == page { SW_SHOW } else { SW_HIDE });
                InvalidateRect(GetDlgItem(self.main, 20 + i as i32), std::ptr::null(), 0);
            }
        }
    }
    pub fn open(&self) {
        unsafe {
            ShowWindow(self.main, SW_SHOW);
        }
    }
    pub fn pump(&self) -> Result<bool, String> {
        unsafe {
            let mut msg = MSG::default();
            match GetMessageW(&mut msg, null_mut(), 0, 0) {
                -1 => Err(std::io::Error::last_os_error().to_string()),
                0 => Ok(false),
                _ => {
                    if matches!(msg.message, WM_MOUSEMOVE | WM_MOUSELEAVE)
                        && msg.hwnd == self.item(CHART)
                    {
                        let x = if msg.message == WM_MOUSEMOVE {
                            if HOVER.get().is_none() {
                                TrackMouseEvent(&mut TRACKMOUSEEVENT {
                                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                                    dwFlags: TME_LEAVE,
                                    hwndTrack: msg.hwnd,
                                    dwHoverTime: 0,
                                });
                            }
                            Some(msg.lParam as i16 as i32)
                        } else {
                            None
                        };
                        self.show_sample(x, false);
                    }
                    if IsDialogMessageW(self.main, &msg) == 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    Ok(true)
                }
            }
        }
    }
    pub fn event(&self) -> Option<Event> {
        EVENTS.with_borrow_mut(VecDeque::pop_front)
    }
    fn parent(&self, id: i32) -> HWND {
        match id {
            1000..=1019 => self.pages[0],
            200..=249 => self.pages[1],
            300..=319 => self.pages[2],
            400..=409 => self.pages[3],
            500..=509 => self.pages[4],
            _ => self.main,
        }
    }
    fn item(&self, id: i32) -> HWND {
        unsafe { GetDlgItem(self.parent(id), id) }
    }
    pub fn tile(&self, id: i32, text: &str, meter: Option<u32>) {
        let mut meters = METERS.get();
        let mut changed = false;
        if let Some(slot) = meters.get_mut((id - 1010) as usize) {
            changed = *slot != meter;
            *slot = meter;
            METERS.set(meters);
        }
        if changed || self.text(id) != text {
            self.set(id, text);
        }
    }
    pub fn set(&self, id: i32, text: &str) {
        unsafe {
            SetDlgItemTextW(self.parent(id), id, wide(text).as_ptr());
            if id == 13 || TILES.contains(&id) {
                InvalidateRect(self.item(id), std::ptr::null(), 0);
            }
        }
    }
    pub fn text(&self, id: i32) -> String {
        theme::window_text(self.item(id))
    }
    pub fn enable(&self, id: i32, enabled: bool) {
        unsafe {
            EnableWindow(self.item(id), enabled.into());
        }
    }
    pub fn send(&self, id: i32, msg: u32, w: usize, l: isize) -> isize {
        unsafe { SendDlgItemMessageW(self.parent(id), id, msg, w, l) }
    }
    pub fn add(&self, id: i32, text: &str) {
        self.send(
            id,
            if id == 10 { CB_ADDSTRING } else { LB_ADDSTRING },
            0,
            wide(text).as_ptr() as isize,
        );
    }
    pub fn checked(&self, id: i32) -> bool {
        self.send(id, BM_GETCHECK, 0, 0) == BST_CHECKED as isize
    }
    pub fn range(&self, id: i32, min: i32, max: i32) {
        self.send(id, TBM_SETRANGEMIN, 0, min as isize);
        self.send(id, TBM_SETRANGEMAX, 1, max as isize);
    }
    pub fn position(&self, id: i32, value: i32) {
        self.send(id, TBM_SETPOS, 1, value as isize);
    }
    pub fn confirm(&self, text: &str) -> bool {
        unsafe {
            MessageBoxW(
                self.main,
                wide(text).as_ptr(),
                wide("GPU Tuner").as_ptr(),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
            ) == IDYES
        }
    }
    /// Highlight the sample under the pointer at client `x`, or clear the highlight.
    fn show_sample(&self, x: Option<i32>, new_data: bool) {
        let chart = self.item(CHART);
        let mut rect = RECT::default();
        unsafe { GetClientRect(chart, &mut rect) };
        let plot = theme::plot_area(chart, rect.right, rect.bottom);
        let index =
            x.and_then(|x| HISTORY.with_borrow(|h| theme::hit_test(&plot, x, SAMPLES, h.len())));
        let previous = HOVER.replace(index);
        if previous == index && !new_data {
            return;
        }
        let label = HISTORY.with_borrow(|h| {
            let (at, t, u) = h.get(index?)?;
            Some(format!("{at}     Temperature {t} °C     GPU usage {u}%"))
        });
        if previous.is_some() || index.is_some() {
            self.set(CHART_INFO, label.as_deref().unwrap_or(CHART_HINT));
        }
        unsafe { InvalidateRect(chart, std::ptr::null(), 0) };
    }
    /// Append a (temperature, usage) sample to the chart, or clear it with `None`.
    pub fn chart(&self, sample: Option<(u32, u32)>) {
        HISTORY.with_borrow_mut(|h| match sample {
            None => h.clear(),
            Some((temperature, usage)) => {
                if h.len() == SAMPLES {
                    h.remove(0);
                }
                h.push((crate::platform::local_clock(), temperature, usage));
            }
        });
        unsafe {
            let chart = self.item(CHART);
            let mut cursor = POINT::default();
            let over = GetCursorPos(&mut cursor) != 0 && WindowFromPoint(cursor) == chart;
            ScreenToClient(chart, &mut cursor);
            self.show_sample(over.then_some(cursor.x), true);
        }
    }
    #[cfg(test)]
    pub fn slide_value(&self, id: i32) -> i32 {
        self.send(id, TBM_GETPOS, 0, 0) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loads_native_pages_and_controls_without_showing_a_window() {
        let w = Window::new().unwrap();
        for (page, id) in [(0, 1001), (0, 1017), (1, 204), (2, 314), (3, 400), (4, 500)] {
            w.show(page);
            assert!(!unsafe { GetDlgItem(w.pages[page], id) }.is_null());
        }
        w.set(303, "显卡 profile");
        assert_eq!(w.text(303), "显卡 profile");
        w.range(213, -200, 300);
        w.position(213, -140);
        assert_eq!(w.slide_value(213), -140);
        for i in 0..3 {
            w.chart(Some((40 + i, 10)));
        }
        HISTORY.with_borrow(|h| assert_eq!(h.len(), 3));
        let chart = w.item(CHART);
        let mut rect = RECT::default();
        unsafe { GetClientRect(chart, &mut rect) };
        w.show_sample(
            Some(theme::plot_area(chart, rect.right, rect.bottom).right),
            false,
        );
        assert_eq!(HOVER.get(), Some(2));
        assert!(w.text(CHART_INFO).contains("Temperature 42 °C"));
        w.show_sample(Some(i32::MAX / 2), false);
        assert_eq!(
            (HOVER.get(), w.text(CHART_INFO).as_str()),
            (None, CHART_HINT)
        );
        w.chart(None);
        assert_eq!(w.text(CHART_INFO), CHART_HINT);
        unsafe {
            DestroyWindow(w.main);
        }
    }
}
