use crate::logo_art::Mode;
use ratatui::{buffer::Buffer, layout::Rect, style::Color};
use std::{io, ptr};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::*,
    System::{
        Console::COORD,
        LibraryLoader::GetModuleHandleW,
        SystemServices::{SS_BITMAP, SS_REALSIZEIMAGE},
    },
    UI::WindowsAndMessaging::*,
};

pub struct Logo {
    hwnd: HWND,
    bitmap: HBITMAP,
    bits: *mut u32,
    size: [u32; 2],
    area: Rect,
}
impl Logo {
    pub fn new(parent: HWND) -> io::Result<Self> {
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY,
                windows_sys::w!("STATIC"),
                ptr::null(),
                WS_CHILD | SS_BITMAP | SS_REALSIZEIMAGE,
                0,
                0,
                0,
                0,
                parent,
                ptr::null_mut(),
                GetModuleHandleW(ptr::null()),
                ptr::null(),
            );
            if hwnd.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                hwnd,
                bitmap: ptr::null_mut(),
                bits: ptr::null_mut(),
                size: [0; 2],
                area: Rect::default(),
            })
        }
    }
    pub fn show(&mut self, buffer: &Buffer, area: Rect, cell: COORD) -> io::Result<()> {
        self.show_frame(buffer, area, cell, None)
    }

    pub fn show_frame(
        &mut self,
        buffer: &Buffer,
        area: Rect,
        cell: COORD,
        frame: Option<(&image::RgbaImage, Mode)>,
    ) -> io::Result<()> {
        if area.is_empty() || cell.X <= 0 || cell.Y <= 0 {
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            self.area = Rect::default();
            return Ok(());
        }
        let size = [
            u32::from(area.width) * cell.X as u32,
            u32::from(area.height) * cell.Y as u32,
        ];
        if size[0] > 4096 || size[1] > 4096 {
            return Err(io::Error::other("Logo exceeds bitmap bounds"));
        }
        let pixels = match frame {
            Some((image, mode)) => raster_pixels(buffer, area, cell, image, mode),
            None => pixels(buffer, area, cell),
        };
        if self.size == size
            && self.area == area
            && unsafe { std::slice::from_raw_parts(self.bits, pixels.len()) } == pixels
        {
            return Ok(());
        }
        let reposition = self.size != size || self.area != area;
        unsafe {
            GdiFlush();
            if self.size != size {
                let mut info = BITMAPINFO::default();
                info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                info.bmiHeader.biWidth = size[0] as i32;
                info.bmiHeader.biHeight = -(size[1] as i32);
                info.bmiHeader.biPlanes = 1;
                info.bmiHeader.biBitCount = 32;
                info.bmiHeader.biCompression = BI_RGB;
                let mut bits = ptr::null_mut();
                let bitmap = CreateDIBSection(
                    ptr::null_mut(),
                    &info,
                    DIB_RGB_COLORS,
                    &mut bits,
                    ptr::null_mut(),
                    0,
                );
                if bitmap.is_null() {
                    return Err(io::Error::last_os_error());
                }
                if bits.is_null() {
                    DeleteObject(bitmap.cast());
                    return Err(io::Error::other("Missing bitmap pixels"));
                }
                ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast(), pixels.len());
                SendMessageW(
                    self.hwnd,
                    STM_SETIMAGE,
                    IMAGE_BITMAP as usize,
                    bitmap as isize,
                );
                if !self.bitmap.is_null() && DeleteObject(self.bitmap.cast()) == 0 {
                    log::warn!("Логотип: не удалось освободить предыдущий bitmap");
                }
                self.bitmap = bitmap;
                self.bits = bits.cast();
                self.size = size;
            }
            // Bitmap pixels bypass ClearType; half-block glyphs leave coloured seams in conhost.
            ptr::copy_nonoverlapping(pixels.as_ptr(), self.bits, pixels.len());
            if reposition
                && SetWindowPos(
                    self.hwnd,
                    HWND_TOP,
                    i32::from(area.x) * i32::from(cell.X),
                    i32::from(area.y) * i32::from(cell.Y),
                    size[0] as i32,
                    size[1] as i32,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            InvalidateRect(self.hwnd, ptr::null(), 0);
            UpdateWindow(self.hwnd);
            GdiFlush();
            self.area = area;
        }
        Ok(())
    }
}
impl Drop for Logo {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap.cast());
            }
        }
    }
}
fn rgb(color: Color) -> u32 {
    match color {
        Color::Rgb(r, g, b) => (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b),
        Color::White => 0xffffff,
        _ => 0,
    }
}

fn raster_pixels(
    buffer: &Buffer,
    area: Rect,
    cell: COORD,
    image: &image::RgbaImage,
    mode: Mode,
) -> Vec<u32> {
    let (cell_w, cell_h) = (cell.X as u32, cell.Y as u32);
    let (width, height) = (
        u32::from(area.width) * cell_w,
        u32::from(area.height) * cell_h,
    );
    let (source_w, source_h) = image.dimensions();
    let (draw_w, draw_h) = if width * source_h <= height * source_w {
        (width, (width * source_h / source_w).max(1))
    } else {
        ((height * source_w / source_h).max(1), height)
    };
    let (left, top) = ((width - draw_w) / 2, (height - draw_h) / 2);
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            let bg = rgb(buffer[(area.x + (x / cell_w) as u16, area.y + (y / cell_h) as u16)].bg);
            if !(left..left + draw_w).contains(&x) || !(top..top + draw_h).contains(&y) {
                pixels.push(bg);
                continue;
            }
            let sx = (2 * (x - left) + 1) * source_w / (2 * draw_w);
            let sy = (2 * (y - top) + 1) * source_h / (2 * draw_h);
            let [mut r, mut g, mut b, alpha] = image.get_pixel(sx, sy).0.map(u32::from);
            if alpha == 0 {
                pixels.push(bg);
                continue;
            }
            if mode == Mode::Monochrome {
                [r, g, b] = [(r + g + b) / 3; 3];
            }
            if alpha == 255 {
                pixels.push(r << 16 | g << 8 | b);
                continue;
            }
            let blend = |foreground: u32, shift: u32| -> u32 {
                (foreground * alpha + ((bg >> shift) & 255u32) * (255 - alpha) + 127) / 255
            };
            pixels.push(blend(r, 16) << 16 | blend(g, 8) << 8 | blend(b, 0));
        }
    }
    pixels
}

fn pixels(buffer: &Buffer, area: Rect, cell: COORD) -> Vec<u32> {
    let mut pixels = Vec::with_capacity(
        usize::from(area.width) * usize::from(area.height) * cell.X as usize * cell.Y as usize,
    );
    for row in area.y..area.bottom() {
        for y in 0..cell.Y {
            for col in area.x..area.right() {
                let p = &buffer[(col, row)];
                let foreground = match p.symbol() {
                    "█" => true,
                    "▀" => y * 2 < cell.Y,
                    "▄" => y * 2 >= cell.Y,
                    _ => false,
                };
                pixels.extend(std::iter::repeat_n(
                    rgb(if foreground { p.fg } else { p.bg }),
                    cell.X as usize,
                ));
            }
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Buffer {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 2));
        for y in 0..2 {
            for (x, symbol) in ['▀', '▄', '█', ' '].into_iter().enumerate() {
                buffer[(x as u16, y)]
                    .set_char(symbol)
                    .set_fg(Color::Rgb(255, 0, 0))
                    .set_bg(Color::Rgb(0, 0, 255));
            }
        }
        buffer
    }
    #[test]
    fn pixels_have_exact_colours_even_at_glyph_edges_and_odd_cell_sizes() {
        let buffer = sample();
        let pixels = pixels(&buffer, buffer.area, COORD { X: 9, Y: 17 });
        assert_eq!(pixels.len(), 36 * 34);
        for y in 0..34 {
            for x in 0..36 {
                let red = match x / 9 {
                    0 => y % 17 < 9,
                    1 => y % 17 >= 9,
                    2 => true,
                    _ => false,
                };
                assert_eq!(pixels[y * 36 + x], if red { 0xff0000 } else { 0x0000ff });
            }
        }
    }

    #[test]
    fn gif_details_smaller_than_a_terminal_cell_reach_the_bitmap() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 1, 1));
        buffer[(0, 0)].set_bg(Color::Rgb(32, 24, 48));
        let mut frame = image::RgbaImage::new(8, 8);
        frame.put_pixel(3, 3, image::Rgba([0, 0, 255, 255]));
        frame.put_pixel(4, 3, image::Rgba([255, 0, 0, 128]));
        let cell = COORD { X: 8, Y: 16 };
        let pixels = raster_pixels(&buffer, buffer.area, cell, &frame, Mode::Color);
        assert_eq!(pixels[7 * 8 + 3], 0x0000ff);
        assert_eq!(pixels[7 * 8 + 4], 0x900c18);
        assert_eq!(pixels[7 * 8 + 2], 0x201830);
        assert_eq!(pixels[3 * 8 + 3], 0x201830);
        assert_eq!(pixels[8 * 8 + 3], 0x201830);
        let mono = raster_pixels(&buffer, buffer.area, cell, &frame, Mode::Monochrome);
        assert_eq!(mono[7 * 8 + 3], 0x555555);
    }
    #[test]
    fn windows_bitmap_control_paints_without_coloured_seams_and_releases_resources()
    -> io::Result<()> {
        unsafe {
            let parent = Logo {
                hwnd: CreateWindowExW(
                    0,
                    windows_sys::w!("STATIC"),
                    ptr::null(),
                    WS_OVERLAPPEDWINDOW,
                    0,
                    0,
                    200,
                    200,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    GetModuleHandleW(ptr::null()),
                    ptr::null(),
                ),
                bitmap: ptr::null_mut(),
                bits: ptr::null_mut(),
                size: [0; 2],
                area: Rect::default(),
            };
            if parent.hwnd.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut logo = Logo::new(parent.hwnd)?;
            let mut capture = Logo::new(parent.hwnd)?;
            let buffer = sample();
            for cell in [COORD { X: 9, Y: 17 }, COORD { X: 10, Y: 20 }] {
                let old_bitmap = logo.bitmap;
                logo.show(&buffer, buffer.area, cell)?;
                if !old_bitmap.is_null() {
                    let mut deleted = BITMAP::default();
                    assert_eq!(
                        GetObjectW(
                            old_bitmap.cast(),
                            std::mem::size_of::<BITMAP>() as i32,
                            (&mut deleted as *mut BITMAP).cast()
                        ),
                        0
                    );
                }
                assert_eq!(GetParent(logo.hwnd), parent.hwnd);
                capture.show(&buffer, buffer.area, cell)?;
                let expected = pixels(&buffer, buffer.area, cell);
                std::slice::from_raw_parts_mut(capture.bits, expected.len()).fill(0x123456);
                let dc = CreateCompatibleDC(ptr::null_mut());
                assert!(!dc.is_null());
                let old = SelectObject(dc, capture.bitmap.cast());
                SendMessageW(logo.hwnd, WM_PRINTCLIENT, dc as usize, PRF_CLIENT as isize);
                GdiFlush();
                SelectObject(dc, old);
                DeleteDC(dc);
                let actual = std::slice::from_raw_parts(capture.bits, expected.len());
                assert!(
                    actual
                        .iter()
                        .zip(&expected)
                        .all(|(a, b)| a & 0xffffff == *b)
                );
                let current = logo.bitmap;
                logo.show(&buffer, buffer.area, cell)?;
                assert_eq!(logo.bitmap, current);
                let side = u32::from(buffer.area.height) * cell.Y as u32;
                let mut frame = image::RgbaImage::new(side, side);
                let left = (u32::from(buffer.area.width) * cell.X as u32 - side) / 2;
                for (color, expected) in
                    [([17, 34, 51, 255], 0x112233), ([51, 34, 17, 255], 0x332211)]
                {
                    frame.put_pixel(1, 0, image::Rgba(color));
                    logo.show_frame(&buffer, buffer.area, cell, Some((&frame, Mode::Color)))?;
                    assert_eq!(logo.bitmap, current);
                    let dc = CreateCompatibleDC(ptr::null_mut());
                    assert!(!dc.is_null());
                    let old = SelectObject(dc, capture.bitmap.cast());
                    SendMessageW(logo.hwnd, WM_PRINTCLIENT, dc as usize, PRF_CLIENT as isize);
                    GdiFlush();
                    SelectObject(dc, old);
                    DeleteDC(dc);
                    assert_eq!(*capture.bits.add((left + 1) as usize) & 0xffffff, expected);
                }
                logo.show(&buffer, Rect::default(), cell)?;
                assert_eq!(GetWindowLongW(logo.hwnd, GWL_STYLE) as u32 & WS_VISIBLE, 0);
                logo.show(&buffer, buffer.area, cell)?;
                assert_ne!(GetWindowLongW(logo.hwnd, GWL_STYLE) as u32 & WS_VISIBLE, 0);
            }
            let (hwnd, bitmap) = (logo.hwnd, logo.bitmap);
            drop(logo);
            assert_eq!(IsWindow(hwnd), 0);
            let mut deleted = BITMAP::default();
            assert_eq!(
                GetObjectW(
                    bitmap.cast(),
                    std::mem::size_of::<BITMAP>() as i32,
                    (&mut deleted as *mut BITMAP).cast()
                ),
                0
            );
        }
        Ok(())
    }
}
