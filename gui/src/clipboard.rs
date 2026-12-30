//! Чтение буфера обмена Windows: текст, файлы и изображения.

use std::ffi::c_void;
use std::path::PathBuf;

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;

#[link(name = "user32")]
extern "system" {
    fn OpenClipboard(owner: *mut c_void) -> i32;
    fn CloseClipboard() -> i32;
    fn GetClipboardData(format: u32) -> *mut c_void;
    fn IsClipboardFormatAvailable(format: u32) -> i32;
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GlobalLock(mem: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(mem: *mut c_void) -> i32;
    fn GlobalSize(mem: *mut c_void) -> usize;
}

#[link(name = "shell32")]
extern "system" {
    fn DragQueryFileW(drop: *mut c_void, index: u32, out: *mut u16, len: u32) -> u32;
}

pub enum Clip {
    Text(String),
    Files(Vec<PathBuf>),
    Image(image::RgbaImage),
    Empty,
}

struct Open;

impl Open {
    fn new() -> Option<Self> {
        for _ in 0..10 {
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                return Some(Open);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        None
    }

    fn bytes(&self, format: u32) -> Option<Vec<u8>> {
        if !has(format) {
            return None;
        }
        unsafe {
            let mem = GetClipboardData(format);
            if mem.is_null() {
                return None;
            }
            let size = GlobalSize(mem);
            let ptr = GlobalLock(mem) as *const u8;
            if ptr.is_null() {
                return None;
            }
            let out = std::slice::from_raw_parts(ptr, size).to_vec();
            GlobalUnlock(mem);
            Some(out)
        }
    }

    fn files(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if !has(CF_HDROP) {
            return out;
        }
        unsafe {
            let drop = GetClipboardData(CF_HDROP);
            if drop.is_null() {
                return out;
            }
            for i in 0..DragQueryFileW(drop, u32::MAX, std::ptr::null_mut(), 0).min(20) {
                let len = DragQueryFileW(drop, i, std::ptr::null_mut(), 0);
                let mut buf = vec![0u16; len as usize + 1];
                let got = DragQueryFileW(drop, i, buf.as_mut_ptr(), len + 1);
                out.push(PathBuf::from(String::from_utf16_lossy(&buf[..got as usize])));
            }
        }
        out
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

fn has(format: u32) -> bool {
    format != 0 && unsafe { IsClipboardFormatAvailable(format) } != 0
}

fn png_format() -> u32 {
    let name: Vec<u16> = "PNG\0".encode_utf16().collect();
    unsafe { RegisterClipboardFormatW(name.as_ptr()) }
}

pub fn has_text() -> bool {
    has(CF_UNICODETEXT)
}

pub fn has_files() -> bool {
    has(CF_HDROP)
}

/// В буфере есть что прикрепить: файлы или изображение.
pub fn has_attachment() -> bool {
    has(CF_HDROP) || has(CF_DIB) || has(CF_DIBV5) || has(png_format())
}

pub fn available() -> bool {
    has_text() || has_attachment()
}

/// Скопированные файлы важнее текста, а текст важнее картинки: таблицы кладут в буфер и то и другое.
pub fn read() -> Clip {
    let Some(open) = Open::new() else { return Clip::Empty };
    let files = open.files();
    if !files.is_empty() {
        return Clip::Files(files);
    }
    if let Some(raw) = open.bytes(CF_UNICODETEXT) {
        let wide: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
        let text = String::from_utf16_lossy(&wide);
        if !text.is_empty() {
            return Clip::Text(text);
        }
    }
    let png = open.bytes(png_format());
    let dib = open.bytes(CF_DIBV5).or_else(|| open.bytes(CF_DIB));
    drop(open);
    if let Some(img) = png.and_then(|b| image::load_from_memory_with_format(&b, image::ImageFormat::Png).ok()) {
        return Clip::Image(img.to_rgba8());
    }
    dib.and_then(|b| decode_dib(&b)).map_or(Clip::Empty, Clip::Image)
}

/// Разбирает растр Windows без заголовка файла: 24 и 32 бита на точку.
fn decode_dib(b: &[u8]) -> Option<image::RgbaImage> {
    let u32_at = |i: usize| b.get(i..i + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]));
    let head = u32_at(0)? as usize;
    let width = u32_at(4)? as i32;
    let height = u32_at(8)? as i32;
    let bits = u16::from_le_bytes([*b.get(14)?, *b.get(15)?]) as usize;
    let compression = u32_at(16)?;
    let colors = u32_at(32)? as usize;
    if head < 40 || width <= 0 || height == 0 || width > 30000 || height.unsigned_abs() > 30000 {
        return None;
    }
    if !matches!((bits, compression), (24, 0) | (32, 0) | (32, 3) | (32, 6)) {
        return None;
    }
    let mut start = head + colors * 4;
    let mut masks = [0x00ff_0000u32, 0x0000_ff00, 0x0000_00ff, 0xff00_0000];
    if compression != 0 {
        masks = [u32_at(40)?, u32_at(44)?, u32_at(48)?, if head >= 56 { u32_at(52)? } else { 0 }];
        if head == 40 {
            start += if compression == 6 { 16 } else { 12 };
        }
    }
    let (w, h) = (width as usize, height.unsigned_abs() as usize);
    let step = bits / 8;
    let stride = (w * step + 3) & !3;
    let data = b.get(start..start + stride * h)?;
    let channel = |v: u32, m: u32| -> u8 {
        if m == 0 {
            return 0;
        }
        let shift = m.trailing_zeros();
        let max = (m >> shift) as u64;
        (((v & m) >> shift) as u64 * 255 / max) as u8
    };
    let mut out = image::RgbaImage::new(w as u32, h as u32);
    let mut any_alpha = false;
    for y in 0..h {
        let src = if height > 0 { h - 1 - y } else { y };
        let row = &data[src * stride..];
        for x in 0..w {
            let p = &row[x * step..x * step + step];
            let px = if step == 3 {
                [p[2], p[1], p[0], 255]
            } else {
                let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                [channel(v, masks[0]), channel(v, masks[1]), channel(v, masks[2]), channel(v, masks[3])]
            };
            any_alpha |= px[3] != 0;
            out.put_pixel(x as u32, y as u32, image::Rgba(px));
        }
    }
    // Снимки экрана часто приходят с нулевой прозрачностью.
    if !any_alpha {
        out.pixels_mut().for_each(|p| p.0[3] = 255);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dib(bits: u16, w: i32, h: i32, data: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; 40];
        b[0] = 40;
        b[4..8].copy_from_slice(&w.to_le_bytes());
        b[8..12].copy_from_slice(&h.to_le_bytes());
        b[14..16].copy_from_slice(&bits.to_le_bytes());
        b.extend_from_slice(data);
        b
    }

    #[test]
    fn decodes_bitmaps() {
        // 24 бита снизу вверх, строка выровнена до 4 байт.
        let img = decode_dib(&dib(24, 1, 2, &[255, 0, 0, 0, 0, 0, 255, 0])).unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(0, 1).0, [0, 0, 255, 255]);
        let img = decode_dib(&dib(32, 1, -1, &[10, 20, 30, 0])).unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [30, 20, 10, 255]);
        assert!(decode_dib(&dib(32, 100, 100, &[0; 8])).is_none());
    }
}
