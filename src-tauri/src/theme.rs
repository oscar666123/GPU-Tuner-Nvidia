//! Light theme and owner-drawn controls: page tabs, primary buttons, stat tiles and the chart.

use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::*,
    UI::{
        Controls::{
            DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_NOACCEL, ODS_NOFOCUSRECT, ODS_SELECTED,
        },
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::*,
    },
};

/// COLORREF values (0x00BBGGRR).
pub const BACKGROUND: u32 = 0x00FF_FFFF;
const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | g << 8 | b << 16
}

pub const TEXT: u32 = rgb(22, 38, 56);
pub const MUTED: u32 = rgb(79, 96, 116);
const CARD: u32 = rgb(242, 246, 250);
const TAB_PRESSED: u32 = rgb(217, 228, 236);
const ACCENT: u32 = rgb(0, 105, 98);
const ACCENT_PRESSED: u32 = rgb(0, 74, 70);
const TINT: u32 = rgb(224, 245, 240);
const DISABLED_TEXT: u32 = rgb(104, 119, 134);
const PLOT: u32 = rgb(19, 34, 52);
const GRID: u32 = rgb(48, 67, 86);
const AXIS: u32 = rgb(171, 193, 213);
const TEMPERATURE: u32 = rgb(255, 169, 102);
const USAGE: u32 = rgb(85, 225, 203);

#[derive(Clone, Copy)]
pub enum Button {
    Tab,
    ActiveTab,
    Primary,
    Secondary,
    Destructive,
    Threshold,
}

/// One chart sample: local time, temperature (C) and GPU usage (%).
pub type Sample = (String, u32, u32);

fn scale(hwnd: HWND, px: i32) -> i32 {
    px * unsafe { GetDpiForWindow(hwnd) } as i32 / 96
}

pub fn window_text(hwnd: HWND) -> String {
    unsafe {
        let mut buffer = vec![0; GetWindowTextLengthW(hwnd) as usize + 1];
        let n = GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32);
        String::from_utf16_lossy(&buffer[..n as usize])
    }
}

/// A font derived from the control's dialog font. The caller owns it.
pub unsafe fn derive_font(control: HWND, percent: i32, weight: u32, face: Option<&str>) -> HFONT {
    let mut font: LOGFONTW = std::mem::zeroed();
    GetObjectW(
        SendMessageW(control, WM_GETFONT, 0, 0) as HGDIOBJ,
        size_of::<LOGFONTW>() as i32,
        (&raw mut font).cast(),
    );
    font.lfHeight = font.lfHeight * percent / 100;
    font.lfWeight = weight as i32;
    if let Some(face) = face {
        font.lfFaceName = [0; 32];
        for (slot, unit) in font.lfFaceName.iter_mut().zip(face.encode_utf16().take(31)) {
            *slot = unit;
        }
    }
    CreateFontIndirectW(&font)
}

unsafe fn with_font(dc: HDC, control: HWND, percent: i32, weight: u32, draw: impl FnOnce()) {
    let font = derive_font(control, percent, weight, None);
    let old = SelectObject(dc, font);
    draw();
    SelectObject(dc, old);
    DeleteObject(font);
}

/// Draw `s` with `DrawTextW`. Labels need `DT_NOPREFIX` unless `&` marks a mnemonic.
unsafe fn text(dc: HDC, s: &str, mut rect: RECT, color: u32, format: u32) {
    // DrawTextW reads the buffer even for a zero length, so never pass a dangling pointer.
    if s.is_empty() {
        return;
    }
    let mut s: Vec<u16> = s.encode_utf16().collect();
    SetTextColor(dc, color);
    DrawTextW(dc, s.as_mut_ptr(), s.len() as i32, &mut rect, format);
}

unsafe fn text_width(dc: HDC, s: &str) -> i32 {
    let s: Vec<u16> = s.encode_utf16().collect();
    let mut size = std::mem::zeroed();
    GetTextExtentPoint32W(dc, s.as_ptr(), s.len() as i32, &mut size);
    size.cx
}

unsafe fn round_rect(dc: HDC, r: RECT, color: u32, radius: i32) {
    SelectObject(dc, GetStockObject(DC_BRUSH));
    SelectObject(dc, GetStockObject(NULL_PEN));
    SetDCBrushColor(dc, color);
    RoundRect(dc, r.left, r.top, r.right + 1, r.bottom + 1, radius, radius);
}

unsafe fn line(dc: HDC, from: (i32, i32), to: (i32, i32)) {
    MoveToEx(dc, from.0, from.1, null_mut());
    LineTo(dc, to.0, to.1);
}

/// Paint an owner-drawn item off screen, then copy it in one step to avoid flicker.
unsafe fn buffered(item: &DRAWITEMSTRUCT, paint: impl FnOnce(HDC, RECT)) {
    let r = item.rcItem;
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let dc = CreateCompatibleDC(item.hDC);
    let bitmap = CreateCompatibleBitmap(item.hDC, w, h);
    let old_bitmap = SelectObject(dc, bitmap);
    let old_font = SelectObject(dc, SendMessageW(item.hwndItem, WM_GETFONT, 0, 0) as HGDIOBJ);
    SetBkMode(dc, TRANSPARENT as i32);
    let area = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    FillRect(dc, &area, GetStockObject(WHITE_BRUSH));
    paint(dc, area);
    BitBlt(item.hDC, r.left, r.top, w, h, dc, 0, 0, SRCCOPY);
    SelectObject(dc, old_font);
    SelectObject(dc, old_bitmap);
    DeleteObject(bitmap);
    DeleteDC(dc);
}

pub unsafe fn draw_button(item: &DRAWITEMSTRUCT, style: Button) {
    let state = item.itemState;
    let pressed = state & ODS_SELECTED != 0;
    let (fill, ink, weight) = match style {
        Button::Threshold => (CARD, TEXT, FW_SEMIBOLD),
        _ if state & ODS_DISABLED != 0 => (CARD, DISABLED_TEXT, FW_NORMAL),
        Button::Tab => (if pressed { CARD } else { BACKGROUND }, MUTED, FW_SEMIBOLD),
        Button::ActiveTab => (TINT, ACCENT, FW_SEMIBOLD),
        Button::Primary => (
            if pressed { ACCENT_PRESSED } else { ACCENT },
            BACKGROUND,
            FW_SEMIBOLD,
        ),
        Button::Secondary => (if pressed { TAB_PRESSED } else { CARD }, TEXT, FW_SEMIBOLD),
        Button::Destructive => (
            if pressed {
                rgb(255, 220, 215)
            } else {
                rgb(255, 241, 238)
            },
            rgb(161, 45, 35),
            FW_SEMIBOLD,
        ),
    };
    let hwnd = item.hwndItem;
    let label = window_text(hwnd);
    buffered(item, |dc, r| {
        round_rect(dc, r, fill, scale(hwnd, 10));
        if matches!(style, Button::ActiveTab) {
            let inset = scale(hwnd, 14);
            let bar = RECT {
                left: inset,
                right: r.right - inset,
                top: r.bottom - scale(hwnd, 2),
                ..r
            };
            round_rect(dc, bar, ACCENT, scale(hwnd, 2));
        }
        // Keep `&` mnemonics: underline them only while keyboard cues are shown.
        let mut format = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
        if state & ODS_NOACCEL != 0 {
            format |= DT_HIDEPREFIX;
        }
        with_font(dc, hwnd, 100, weight, || text(dc, &label, r, ink, format));
        if state & ODS_FOCUS != 0 && state & ODS_NOFOCUSRECT == 0 {
            let inset = scale(hwnd, 3);
            let focus = RECT {
                left: r.left + inset,
                top: r.top + inset,
                right: r.right - inset,
                bottom: r.bottom - inset,
            };
            SetTextColor(dc, ink);
            DrawFocusRect(dc, &focus);
        }
    });
}

/// The four primary tiles have a meter. The smaller row shows absolute values.
pub unsafe fn draw_tile(item: &DRAWITEMSTRUCT, meter: Option<u32>) {
    let hwnd = item.hwndItem;
    let content = window_text(hwnd);
    let (label, value) = content.split_once('\n').unwrap_or((&content, ""));
    let primary = item.CtlID < 1014;
    let (fill, ink) = match item.CtlID {
        1010 => (rgb(255, 244, 234), rgb(164, 68, 12)),
        1011 => (TINT, ACCENT),
        1012 => (rgb(234, 242, 255), rgb(33, 86, 157)),
        1013 => (rgb(242, 239, 255), rgb(92, 66, 166)),
        _ => (CARD, TEXT),
    };
    buffered(item, |dc, r| {
        let px = |n| scale(hwnd, n);
        round_rect(dc, r, fill, px(14));
        let inner = RECT {
            left: px(12),
            top: px(6),
            right: r.right - px(12),
            bottom: r.bottom - px(if primary { 16 } else { 5 }),
        };
        let format = DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX;
        text(dc, label, inner, MUTED, format | DT_TOP);
        let width = inner.right - inner.left;
        let size = if primary { 170 } else { 138 };
        with_font(dc, hwnd, size, FW_SEMIBOLD, || {
            let actual = text_width(dc, value);
            let draw = || text(dc, value, inner, ink, format | DT_BOTTOM);
            if actual > width {
                with_font(dc, hwnd, size * width / actual, FW_SEMIBOLD, draw);
            } else {
                draw();
            }
        });
        if let Some(percent) = meter {
            let track = RECT {
                top: r.bottom - px(10),
                bottom: r.bottom - px(7),
                ..inner
            };
            round_rect(dc, track, rgb(206, 218, 228), px(3));
            let length = width * percent.min(100) as i32 / 100;
            if length > 0 {
                round_rect(
                    dc,
                    RECT {
                        right: track.left + length,
                        ..track
                    },
                    ink,
                    px(3),
                );
            }
        }
    });
}

pub fn plot_area(hwnd: HWND, width: i32, height: i32) -> RECT {
    RECT {
        left: scale(hwnd, 38),
        top: scale(hwnd, 36),
        right: width - scale(hwnd, 36),
        bottom: height - scale(hwnd, 25),
    }
}

fn sample_x(plot: &RECT, slot: usize, capacity: usize) -> i32 {
    plot.left + (plot.right - plot.left) * slot as i32 / (capacity as i32 - 1)
}

/// Newest sample stays on the right, including while the history is filling.
pub fn hit_test(plot: &RECT, x: i32, capacity: usize, count: usize) -> Option<usize> {
    if !(plot.left..=plot.right).contains(&x) || plot.right <= plot.left {
        return None;
    }
    let fraction = (x - plot.left) as f64 / (plot.right - plot.left) as f64;
    let slot = (fraction * (capacity - 1) as f64).round() as usize;
    slot.checked_sub(capacity - count)
}

fn value_y(plot: &RECT, value: u32) -> i32 {
    plot.bottom - (plot.bottom - plot.top) * value.min(100) as i32 / 100
}

pub unsafe fn draw_chart(
    item: &DRAWITEMSTRUCT,
    history: &[Sample],
    capacity: usize,
    hover: Option<usize>,
) {
    let hwnd = item.hwndItem;
    buffered(item, |dc, r| {
        let px = |n| scale(hwnd, n);
        round_rect(dc, r, PLOT, px(14));
        let plot = plot_area(hwnd, r.right, r.bottom);
        let fmt = DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX;
        SelectObject(dc, GetStockObject(DC_PEN));
        SetDCPenColor(dc, GRID);
        for value in [0, 25, 50, 75, 100] {
            let y = value_y(&plot, value);
            line(dc, (plot.left, y), (plot.right, y));
            let label = RECT {
                left: 0,
                top: y - px(9),
                right: plot.left - px(8),
                bottom: y + px(9),
            };
            text(dc, &value.to_string(), label, AXIS, DT_RIGHT | fmt);
        }
        let first = capacity - history.len();
        let x_at = |i: usize| sample_x(&plot, first + i, capacity);
        let mut x = plot.left;
        for (label, color) in [("Temperature (°C)", TEMPERATURE), ("GPU usage (%)", USAGE)] {
            let swatch = RECT {
                left: x,
                top: px(16),
                right: x + px(15),
                bottom: px(19),
            };
            round_rect(dc, swatch, color, px(3));
            x = swatch.right + px(6);
            let area = RECT {
                left: x,
                top: 0,
                right: x + text_width(dc, label),
                bottom: px(35),
            };
            text(dc, label, area, BACKGROUND, DT_LEFT | fmt);
            x = area.right + px(22);
        }

        let Some(last) = history.len().checked_sub(1) else {
            text(dc, "No samples yet", plot, AXIS, DT_CENTER | fmt);
            return;
        };
        let peak_t = history.iter().map(|s| s.1).max().unwrap_or_default();
        let peak_u = history.iter().map(|s| s.2).max().unwrap_or_default();
        let peaks = format!("Peak   {peak_t} °C   /   {peak_u}%");
        let header = RECT {
            left: x,
            top: 0,
            right: plot.right,
            bottom: px(35),
        };
        text(dc, &peaks, header, AXIS, DT_RIGHT | fmt);

        // Use actual local timestamps, including when sampling is delayed.
        for i in (0..=last).rev().step_by(15) {
            let x = x_at(i);
            let area = RECT {
                left: x - px(35),
                right: x + px(35),
                top: plot.bottom + px(3),
                bottom: r.bottom,
            };
            text(dc, &history[i].0, area, AXIS, DT_CENTER | fmt);
        }
        if let Some(i) = hover.filter(|&i| i <= last) {
            SetDCPenColor(dc, AXIS);
            line(dc, (x_at(i), plot.top), (x_at(i), plot.bottom));
        }
        for (temperature, color) in [(true, TEMPERATURE), (false, USAGE)] {
            let point = |i: usize| {
                let sample = &history[i];
                (
                    x_at(i),
                    value_y(&plot, if temperature { sample.1 } else { sample.2 }),
                )
            };
            let pen = CreatePen(PS_SOLID, px(2).max(1), color);
            let old = SelectObject(dc, pen);
            for i in 0..=last {
                let (x, y) = point(i);
                if i == 0 {
                    MoveToEx(dc, x, y, null_mut());
                } else {
                    LineTo(dc, x, y);
                }
            }
            SelectObject(dc, old);
            DeleteObject(pen);
            let (x, y) = point(hover.filter(|&i| i <= last).unwrap_or(last));
            SelectObject(dc, GetStockObject(DC_BRUSH));
            SelectObject(dc, GetStockObject(NULL_PEN));
            for (radius, fill) in [(5, PLOT), (3, color)] {
                let d = px(radius);
                SetDCBrushColor(dc, fill);
                Ellipse(dc, x - d, y - d, x + d + 1, y + d + 1);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plot_and_pointer_agree_for_partial_and_full_history() {
        let plot = RECT {
            left: 38,
            right: 724,
            ..Default::default()
        };
        for count in 0..=60 {
            for slot in 0..60 {
                let x = sample_x(&plot, slot, 60);
                assert_eq!(hit_test(&plot, x, 60, count), slot.checked_sub(60 - count));
            }
        }
        assert_eq!(hit_test(&plot, 725, 60, 60), None);
        assert_eq!(hit_test(&plot, 37, 60, 60), None);
    }
}
