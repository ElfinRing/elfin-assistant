use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

#[cfg(windows)]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

static JARVIS_HWND: AtomicIsize = AtomicIsize::new(0);
static OVERLAY_HWND: AtomicIsize = AtomicIsize::new(0);
static ORB_ALPHA: AtomicBool = AtomicBool::new(false);
static THREAD_ON: AtomicBool = AtomicBool::new(false);

const KEY_R: u8 = 255;
const KEY_G: u8 = 0;
const KEY_B: u8 = 255;

pub fn remember_hwnd_from_handle(handle: &impl HasWindowHandle) {
    #[cfg(windows)]
    {
        if let Ok(window) = handle.window_handle() {
            if let RawWindowHandle::Win32(win32) = window.as_raw() {
                JARVIS_HWND.store(win32.hwnd.get(), Ordering::Relaxed);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = handle;
    }
}

pub fn jarvis_hwnd() -> Option<windows_sys::Win32::Foundation::HWND> {
    #[cfg(windows)]
    {
        let cached = JARVIS_HWND.load(Ordering::Relaxed);
        if cached != 0 {
            return Some(cached as windows_sys::Win32::Foundation::HWND);
        }
        find_process_hwnd()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn set_orb_alpha(enabled: bool) {
    #[cfg(windows)]
    {
        let Some(hwnd) = jarvis_hwnd() else {
            return;
        };
        unsafe {
            if enabled {
                ORB_ALPHA.store(true, Ordering::Relaxed);
                enable_layered(hwnd);
                hide_source_window(hwnd);
                let _ = ensure_overlay(hwnd);
                start_compositor_thread();
                let _ = composite();
            } else if ORB_ALPHA.swap(false, Ordering::Relaxed) || is_layered(hwnd) {
                destroy_overlay();
                show_source_window(hwnd);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
    }
}

#[cfg(windows)]
fn find_process_hwnd() -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    };

    struct FindState {
        pid: u32,
        hwnd: HWND,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = &mut *(lparam as *mut FindState);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != state.pid || IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        let mut title = [0u16; 64];
        let len = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32);
        let title = String::from_utf16_lossy(&title[..len.max(0) as usize]);
        if title == crate::draw::WINDOW_TITLE {
            state.hwnd = hwnd;
            return 0;
        }
        1
    }

    let mut state = FindState {
        pid: std::process::id(),
        hwnd: std::ptr::null_mut(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), &mut state as *mut FindState as LPARAM);
    }
    if state.hwnd.is_null() {
        None
    } else {
        JARVIS_HWND.store(state.hwnd as isize, Ordering::Relaxed);
        Some(state.hwnd)
    }
}

#[cfg(windows)]
unsafe fn is_layered(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongW, GWL_EXSTYLE, WS_EX_LAYERED};
    (GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_LAYERED) != 0
}

#[cfg(windows)]
unsafe fn enable_layered(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetWindowLongW, SetWindowPos, GWL_EXSTYLE, SWP_FRAMECHANGED, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_LAYERED,
    };
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if ex & WS_EX_LAYERED == 0 {
        SetWindowLongW(hwnd, GWL_EXSTYLE, (ex | WS_EX_LAYERED) as i32);
        let _ = SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

#[cfg(windows)]
unsafe fn hide_source_window(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetLayeredWindowAttributes, LWA_ALPHA};
    let _ = SetLayeredWindowAttributes(hwnd, 0, 0, LWA_ALPHA);
}

#[cfg(windows)]
unsafe fn show_source_window(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetLayeredWindowAttributes, LWA_ALPHA};
    let _ = SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
    let _ = InvalidateRect(hwnd, std::ptr::null(), 1);
    let _ = UpdateWindow(hwnd);
}

#[cfg(windows)]
fn start_compositor_thread() {
    if THREAD_ON.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(|| loop {
        if ORB_ALPHA.load(Ordering::Relaxed) {
            unsafe {
                let _ = composite();
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(8));
    });
}

#[cfg(windows)]
unsafe fn ensure_overlay(
    main: windows_sys::Win32::Foundation::HWND,
) -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, GetWindowRect, RegisterClassW, SetWindowPos, ShowWindow, CS_DBLCLKS,
        HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, WNDCLASSW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    let existing = OVERLAY_HWND.load(Ordering::Relaxed);
    if existing != 0 {
        let overlay = existing as windows_sys::Win32::Foundation::HWND;
        sync_overlay(main, overlay);
        return Some(overlay);
    }

    let class_name: Vec<u16> = "JARVIS_ORB_OVERLAY\0".encode_utf16().collect();
    let class = WNDCLASSW {
        style: CS_DBLCLKS,
        lpfnWndProc: Some(overlay_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: std::ptr::null_mut(),
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr(),
    };
    let _ = RegisterClassW(&class);

    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    if GetWindowRect(main, &mut rect) == 0 {
        return None;
    }
    let overlay = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        class_name.as_ptr(),
        class_name.as_ptr(),
        WS_POPUP,
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null(),
    );
    if overlay.is_null() {
        return None;
    }
    OVERLAY_HWND.store(overlay as isize, Ordering::Relaxed);
    let _ = ShowWindow(overlay, SW_SHOWNOACTIVATE);
    let _ = SetWindowPos(
        overlay,
        HWND_TOPMOST,
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
        SWP_NOACTIVATE | SWP_SHOWWINDOW,
    );
    Some(overlay)
}

#[cfg(windows)]
unsafe fn destroy_overlay() {
    use windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow;
    let overlay = OVERLAY_HWND.swap(0, Ordering::Relaxed);
    if overlay != 0 {
        let _ = DestroyWindow(overlay as windows_sys::Win32::Foundation::HWND);
    }
}

#[cfg(windows)]
unsafe fn sync_overlay(
    main: windows_sys::Win32::Foundation::HWND,
    overlay: windows_sys::Win32::Foundation::HWND,
) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    };
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    if GetWindowRect(main, &mut rect) == 0 {
        return;
    }
    let _ = SetWindowPos(
        overlay,
        HWND_TOPMOST,
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
        SWP_NOACTIVATE | SWP_SHOWWINDOW,
    );
}

#[cfg(windows)]
unsafe extern "system" fn overlay_proc(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, PostMessageW, SetForegroundWindow, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
        WM_LBUTTONUP, WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
        WM_MOUSEWHEEL, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR,
    };
    let mouse = matches!(
        msg,
        WM_MOUSEMOVE
            | WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | WM_LBUTTONDBLCLK
            | WM_RBUTTONDOWN
            | WM_RBUTTONUP
            | WM_RBUTTONDBLCLK
            | WM_MBUTTONDOWN
            | WM_MBUTTONUP
            | WM_MBUTTONDBLCLK
            | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL
            | WM_SETCURSOR
    );
    if mouse {
        if let Some(main) = jarvis_hwnd() {
            if matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_LBUTTONDBLCLK) {
                let _ = SetForegroundWindow(main);
            }
            let _ = PostMessageW(main, msg, wparam, lparam);
            return 0;
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

#[cfg(windows)]
unsafe fn composite() -> bool {
    use windows_sys::Win32::Foundation::{POINT, RECT, SIZE};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
        AC_SRC_ALPHA, BLENDFUNCTION, DIB_RGB_COLORS,
    };
    use windows_sys::Win32::Storage::Xps::PrintWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, UpdateLayeredWindow, PW_RENDERFULLCONTENT, ULW_ALPHA,
    };

    let Some(main) = jarvis_hwnd() else {
        return false;
    };
    let Some(overlay) = ensure_overlay(main) else {
        return false;
    };
    hide_source_window(main);
    sync_overlay(main, overlay);

    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    if GetWindowRect(main, &mut rect) == 0 {
        return false;
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 1 || height <= 1 {
        return false;
    }

    let hdc_screen = GetDC(std::ptr::null_mut());
    if hdc_screen.is_null() {
        return false;
    }
    let hdc_capture = CreateCompatibleDC(hdc_screen);
    let hdc_layer = CreateCompatibleDC(hdc_screen);
    if hdc_capture.is_null() || hdc_layer.is_null() {
        if !hdc_capture.is_null() {
            let _ = DeleteDC(hdc_capture);
        }
        if !hdc_layer.is_null() {
            let _ = DeleteDC(hdc_layer);
        }
        let _ = ReleaseDC(std::ptr::null_mut(), hdc_screen);
        return false;
    }

    let capture_info = dib_info(width, height);
    let layer_info = dib_info(width, height);
    let mut capture_bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut layer_bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let capture_bmp = CreateDIBSection(
        hdc_screen,
        &capture_info,
        DIB_RGB_COLORS,
        &mut capture_bits,
        std::ptr::null_mut(),
        0,
    );
    let layer_bmp = CreateDIBSection(
        hdc_screen,
        &layer_info,
        DIB_RGB_COLORS,
        &mut layer_bits,
        std::ptr::null_mut(),
        0,
    );
    if capture_bmp.is_null() || layer_bmp.is_null() || capture_bits.is_null() || layer_bits.is_null()
    {
        if !capture_bmp.is_null() {
            let _ = DeleteObject(capture_bmp);
        }
        if !layer_bmp.is_null() {
            let _ = DeleteObject(layer_bmp);
        }
        let _ = DeleteDC(hdc_capture);
        let _ = DeleteDC(hdc_layer);
        let _ = ReleaseDC(std::ptr::null_mut(), hdc_screen);
        return false;
    }

    let old_capture = SelectObject(hdc_capture, capture_bmp);
    let mut printed = PrintWindow(main, hdc_capture, PW_RENDERFULLCONTENT);
    if printed == 0 {
        printed = PrintWindow(main, hdc_capture, 0);
    }
    let stride = width * 4;
    let pixel_count = (width * height) as usize;
    let capture = std::slice::from_raw_parts(capture_bits as *const u8, pixel_count * 4);
    let layer = std::slice::from_raw_parts_mut(layer_bits as *mut u8, pixel_count * 4);

    for y in 0..height {
        for x in 0..width {
            let src = ((y * stride) + x * 4) as usize;
            let b = capture[src];
            let g = capture[src + 1];
            let r = capture[src + 2];
            let (pb, pg, pr, pa) = key_magenta(r, g, b);
            layer[src] = pb;
            layer[src + 1] = pg;
            layer[src + 2] = pr;
            layer[src + 3] = pa;
        }
    }

    let old_layer = SelectObject(hdc_layer, layer_bmp);
    let size = SIZE {
        cx: width,
        cy: height,
    };
    let src_pt = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: 0,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let updated = if printed != 0 {
        UpdateLayeredWindow(
            overlay,
            hdc_screen,
            std::ptr::null(),
            &size,
            hdc_layer,
            &src_pt,
            0,
            &blend,
            ULW_ALPHA,
        )
    } else {
            0
        };
    let _ = SelectObject(hdc_capture, old_capture);
    let _ = SelectObject(hdc_layer, old_layer);
    let _ = DeleteObject(capture_bmp);
    let _ = DeleteObject(layer_bmp);
    let _ = DeleteDC(hdc_capture);
    let _ = DeleteDC(hdc_layer);
    let _ = ReleaseDC(std::ptr::null_mut(), hdc_screen);
    updated != 0
}

#[cfg(windows)]
fn dib_info(width: i32, height: i32) -> windows_sys::Win32::Graphics::Gdi::BITMAPINFO {
    use windows_sys::Win32::Graphics::Gdi::{BITMAPINFO, BITMAPINFOHEADER, BI_RGB, RGBQUAD};
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [RGBQUAD {
            rgbBlue: 0,
            rgbGreen: 0,
            rgbRed: 0,
            rgbReserved: 0,
        }],
    }
}

fn key_magenta(r: u8, g: u8, b: u8) -> (u8, u8, u8, u8) {
    let dist = (KEY_R.saturating_sub(r))
        .max(g.saturating_sub(KEY_G))
        .max(KEY_B.saturating_sub(b));
    if dist <= 28 {
        return (0, 0, 0, 0);
    }
    let spill = r.min(b).saturating_sub(g);
    if spill >= 140 && g < 110 {
        return (0, 0, 0, 0);
    }
    let mut alpha = 255u8;
    if dist < 140 {
        alpha = (((dist - 28) as u16 * 255) / 112) as u8;
    }
    if spill > 18 {
        let spill_alpha = 255u16.saturating_sub((spill as u16 * 240) / 160) as u8;
        alpha = alpha.min(spill_alpha.max(8));
    }
    let r = r.saturating_sub(spill);
    let b = b.saturating_sub(spill);
    let pr = ((r as u16 * alpha as u16) / 255) as u8;
    let pg = ((g as u16 * alpha as u16) / 255) as u8;
    let pb = ((b as u16 * alpha as u16) / 255) as u8;
    (pb, pg, pr, alpha)
}
