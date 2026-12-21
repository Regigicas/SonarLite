//! Images for the tray: the app icon at the tray's size, and Segoe Fluent Icons glyphs for
//! the menu items (as in the former WPF menu), drawn with GDI.

use tauri::image::Image;
use windows_sys::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, CreateCompatibleDC,
    CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FW_NORMAL, GdiFlush, GetTextFaceW,
    OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};

const APP_ICON: &[u8] = include_bytes!("../icons/icon.ico");

/// Muda draws menu item bitmaps at 16x16 whatever the DPI.
const MENU_ICON_SIZE: i32 = 16;
/// Glyph size, as in the former WPF menu.
const GLYPH_SIZE: i32 = 14;

pub const OPEN: char = '\u{E8A7}';
pub const RESTART: char = '\u{E72C}';
pub const SWITCH: char = '\u{E8AB}';
pub const EXIT: char = '\u{E7E8}';
pub const CHECKED: char = '\u{E73A}';
pub const UNCHECKED: char = '\u{E739}';

/// The icon.ico frame for the tray's size. Tauri would otherwise take the largest frame and
/// let Windows downscale it, which comes out blurry. The frames are PNG (make-icon.ps1).
pub fn tray_icon() -> tauri::Result<Image<'static>> {
    let target = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
    match ico_frame(APP_ICON, target) {
        Some(png) => Image::from_bytes(png),
        None => Image::from_bytes(APP_ICON),
    }
}

/// The smallest frame at least `target` pixels wide, else the largest one.
fn ico_frame(ico: &[u8], target: u32) -> Option<&[u8]> {
    let u16_at = |i: usize| Some(u16::from_le_bytes(ico.get(i..i + 2)?.try_into().ok()?));
    let u32_at = |i: usize| Some(u32::from_le_bytes(ico.get(i..i + 4)?.try_into().ok()?));
    let count = u16_at(4)? as usize;
    let mut frames = Vec::with_capacity(count);
    for n in 0..count {
        let entry = 6 + 16 * n;
        let size = match *ico.get(entry)? {
            0 => 256,
            s => s as u32,
        };
        let (length, offset) = (u32_at(entry + 8)? as usize, u32_at(entry + 12)? as usize);
        frames.push((size, ico.get(offset..offset + length)?));
    }
    frames.sort_by_key(|f| f.0);
    frames.iter().find(|f| f.0 >= target).or(frames.last()).map(|f| f.1)
}

/// Whether menus are dark: they follow the apps theme ("AppsUseLightTheme").
pub fn menus_are_dark() -> bool {
    winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_value::<u32, _>("AppsUseLightTheme"))
        .is_ok_and(|light| light == 0)
}

/// A glyph in the menu text colour, as a 16x16 image.
pub fn glyph(ch: char, dark: bool) -> Option<Image<'static>> {
    let color: [u8; 3] = if dark { [255, 255, 255] } else { [0, 0, 0] };
    let alpha = render_mask(ch)?;
    let rgba = alpha.iter().flat_map(|&a| [color[0], color[1], color[2], a]).collect();
    Some(Image::new_owned(rgba, MENU_ICON_SIZE as u32, MENU_ICON_SIZE as u32))
}

/// Draws the glyph white on black (grayscale antialiasing, not ClearType) and returns the
/// coverage of each pixel, row by row from the top.
fn render_mask(ch: char) -> Option<Vec<u8>> {
    let size = MENU_ICON_SIZE;
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            return None;
        }
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = size;
        info.bmiHeader.biHeight = -size; // top-down
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if bitmap.is_null() || bits.is_null() {
            DeleteDC(dc);
            return None;
        }
        let old_bitmap = SelectObject(dc, bitmap);

        // Segoe Fluent Icons ships with Windows 11; Windows 10 has the older MDL2 set.
        let (mut font, mut old_font) = (std::ptr::null_mut(), std::ptr::null_mut());
        for face in ["Segoe Fluent Icons", "Segoe MDL2 Assets"] {
            let name: Vec<u16> = face.encode_utf16().chain(Some(0)).collect();
            let candidate = CreateFontW(
                -GLYPH_SIZE, 0, 0, 0, FW_NORMAL as i32, 0, 0, 0,
                DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32,
                ANTIALIASED_QUALITY as u32, DEFAULT_PITCH as u32, name.as_ptr(),
            );
            if candidate.is_null() {
                continue;
            }
            let previous = SelectObject(dc, candidate);
            let mut actual = [0u16; 64];
            let len = GetTextFaceW(dc, actual.len() as i32, actual.as_mut_ptr()).max(1) as usize - 1;
            if String::from_utf16_lossy(&actual[..len.min(actual.len())]).eq_ignore_ascii_case(face) {
                (font, old_font) = (candidate, previous);
                break;
            }
            // The font mapper substituted another face: try the next one.
            SelectObject(dc, previous);
            DeleteObject(candidate);
        }
        let result = if font.is_null() {
            None
        } else {
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0x00FF_FFFF);
            let mut text: Vec<u16> = ch.encode_utf16(&mut [0; 2]).to_vec();
            let mut rect = RECT { left: 0, top: 0, right: size, bottom: size };
            DrawTextW(dc, text.as_mut_ptr(), text.len() as i32, &mut rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
            GdiFlush();
            let pixels = std::slice::from_raw_parts(bits as *const u8, (size * size * 4) as usize);
            // BGRA: white text, so any channel is the coverage.
            Some(pixels.chunks_exact(4).map(|p| p[0].max(p[1]).max(p[2])).collect())
        };

        SelectObject(dc, old_bitmap);
        if !font.is_null() {
            SelectObject(dc, old_font);
            DeleteObject(font);
        }
        DeleteObject(bitmap);
        DeleteDC(dc);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_tray_sized_frame() {
        let png = ico_frame(APP_ICON, 16).unwrap();
        assert_eq!(&png[1..4], b"PNG");
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 16);
        let png = ico_frame(APP_ICON, 30).unwrap();
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 32);
        let png = ico_frame(APP_ICON, 1000).unwrap();
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 256);
    }

    #[test]
    fn renders_glyphs() {
        let mask = render_mask(OPEN).unwrap();
        assert_eq!(mask.len(), 256);
        assert!(mask.iter().any(|&a| a > 200));
    }
}
