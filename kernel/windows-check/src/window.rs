//! `windows-check window` (docs/ampliacion.md, W2): a window of Win32, as any program of Windows
//! makes one, with raw calls to user32 and gdi32 and nothing else. It paints a colored rectangle
//! and a text with GDI, and says on its output, a line each: its size, where its client area and
//! its close button are inside the window (found with WM_NCHITTEST, as the system finds them),
//! and each WM_LBUTTONDOWN (with its point), WM_KEYDOWN and WM_CHAR it gets, and WM_CLOSE. On
//! WM_CLOSE it destroys its window and ends with 0.
//!
//! user32 and gdi32 are loaded here, with LoadLibraryW and GetProcAddress, and only in this mode:
//! the program's other modes (hito N10's cases) import the same DLLs as before.

use std::ffi::c_void;
use std::io::Write;

type Hwnd = isize;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct WndClassExW {
    size: u32,
    style: u32,
    proc_: unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize,
    cls_extra: i32,
    wnd_extra: i32,
    instance: isize,
    icon: isize,
    cursor: isize,
    background: isize,
    menu_name: *const u16,
    class_name: *const u16,
    icon_small: isize,
}

#[repr(C)]
#[derive(Default)]
struct Msg {
    hwnd: Hwnd,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: Point,
    private: u32,
}

#[repr(C)]
struct PaintStruct {
    hdc: isize,
    erase: i32,
    paint: Rect,
    restore: i32,
    inc_update: i32,
    reserved: [u8; 32],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> isize;
    fn GetProcAddress(module: isize, name: *const u8) -> *const c_void;
    fn GetModuleHandleW(name: *const u16) -> isize;
}

const WM_DESTROY: u32 = 0x0002;
const WM_CLOSE: u32 = 0x0010;
const WM_PAINT: u32 = 0x000F;
const WM_KEYDOWN: u32 = 0x0100;
const WM_CHAR: u32 = 0x0102;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_NCHITTEST: u32 = 0x0084;
const HTCLOSE: isize = 20;
const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
const SW_SHOWNORMAL: i32 = 1;
const IDC_ARROW: usize = 32512;
const COLOR_WINDOW: isize = 5;
const TRANSPARENT: i32 = 1;
const FW_NORMAL: i32 = 400;
const DEFAULT_CHARSET: u32 = 1;
const WIDTH: i32 = 420;
const HEIGHT: i32 = 300;
/// The rectangle's color (COLORREF: 0x00BBGGRR) and the text's.
const BLUE: u32 = 0x00CC_6633;
const INK: u32 = 0x0020_2020;
const TEXT: &str = "Hola desde Win32, en Hélix";

/// The calls of user32 and gdi32 this window uses, as GetProcAddress gives them.
struct Calls {
    register_class: unsafe extern "system" fn(*const WndClassExW) -> u16,
    create_window: unsafe extern "system" fn(
        u32,
        *const u16,
        *const u16,
        u32,
        i32,
        i32,
        i32,
        i32,
        Hwnd,
        isize,
        isize,
        *const c_void,
    ) -> Hwnd,
    show_window: unsafe extern "system" fn(Hwnd, i32) -> i32,
    update_window: unsafe extern "system" fn(Hwnd) -> i32,
    get_message: unsafe extern "system" fn(*mut Msg, Hwnd, u32, u32) -> i32,
    translate_message: unsafe extern "system" fn(*const Msg) -> i32,
    dispatch_message: unsafe extern "system" fn(*const Msg) -> isize,
    def_window_proc: unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize,
    post_quit_message: unsafe extern "system" fn(i32),
    destroy_window: unsafe extern "system" fn(Hwnd) -> i32,
    begin_paint: unsafe extern "system" fn(Hwnd, *mut PaintStruct) -> isize,
    end_paint: unsafe extern "system" fn(Hwnd, *const PaintStruct) -> i32,
    fill_rect: unsafe extern "system" fn(isize, *const Rect, isize) -> i32,
    get_window_rect: unsafe extern "system" fn(Hwnd, *mut Rect) -> i32,
    get_client_rect: unsafe extern "system" fn(Hwnd, *mut Rect) -> i32,
    client_to_screen: unsafe extern "system" fn(Hwnd, *mut Point) -> i32,
    send_message: unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize,
    load_cursor: unsafe extern "system" fn(isize, usize) -> isize,
    create_solid_brush: unsafe extern "system" fn(u32) -> isize,
    delete_object: unsafe extern "system" fn(isize) -> i32,
    select_object: unsafe extern "system" fn(isize, isize) -> isize,
    set_text_color: unsafe extern "system" fn(isize, u32) -> u32,
    set_bk_mode: unsafe extern "system" fn(isize, i32) -> i32,
    text_out: unsafe extern "system" fn(isize, i32, i32, *const u16, i32) -> i32,
    create_font:
        unsafe extern "system" fn(i32, i32, i32, i32, i32, u32, u32, u32, u32, u32, u32, u32, u32, *const u16) -> isize,
}

static mut CALLS: Option<Calls> = None;
static mut FONT: isize = 0;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// One call of a DLL, by its name: its address as the function type it has.
unsafe fn find<T>(module: isize, name: &str) -> T {
    let c: Vec<u8> = name.bytes().chain(std::iter::once(0)).collect();
    let p = unsafe { GetProcAddress(module, c.as_ptr()) };
    if p.is_null() {
        println!("window: no {name}");
        std::process::exit(2);
    }
    unsafe { std::mem::transmute_copy(&p) }
}

fn load() -> Calls {
    let user32 = unsafe { LoadLibraryW(wide("user32.dll").as_ptr()) };
    let gdi32 = unsafe { LoadLibraryW(wide("gdi32.dll").as_ptr()) };
    if user32 == 0 || gdi32 == 0 {
        println!("window: user32 or gdi32 did not load");
        std::process::exit(2);
    }
    unsafe {
        Calls {
            register_class: find(user32, "RegisterClassExW"),
            create_window: find(user32, "CreateWindowExW"),
            show_window: find(user32, "ShowWindow"),
            update_window: find(user32, "UpdateWindow"),
            get_message: find(user32, "GetMessageW"),
            translate_message: find(user32, "TranslateMessage"),
            dispatch_message: find(user32, "DispatchMessageW"),
            def_window_proc: find(user32, "DefWindowProcW"),
            post_quit_message: find(user32, "PostQuitMessage"),
            destroy_window: find(user32, "DestroyWindow"),
            begin_paint: find(user32, "BeginPaint"),
            end_paint: find(user32, "EndPaint"),
            fill_rect: find(user32, "FillRect"),
            get_window_rect: find(user32, "GetWindowRect"),
            get_client_rect: find(user32, "GetClientRect"),
            client_to_screen: find(user32, "ClientToScreen"),
            send_message: find(user32, "SendMessageW"),
            load_cursor: find(user32, "LoadCursorW"),
            create_solid_brush: find(gdi32, "CreateSolidBrush"),
            delete_object: find(gdi32, "DeleteObject"),
            select_object: find(gdi32, "SelectObject"),
            set_text_color: find(gdi32, "SetTextColor"),
            set_bk_mode: find(gdi32, "SetBkMode"),
            text_out: find(gdi32, "TextOutW"),
            create_font: find(gdi32, "CreateFontW"),
        }
    }
}

fn calls() -> &'static Calls {
    // Set once, before the first window exists, and only read after.
    unsafe { (*std::ptr::addr_of!(CALLS)).as_ref().expect("the calls, loaded") }
}

fn say(line: std::fmt::Arguments) {
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

unsafe extern "system" fn window_proc(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize {
    let c = calls();
    match msg {
        WM_PAINT => {
            let mut ps =
                PaintStruct { hdc: 0, erase: 0, paint: Rect::default(), restore: 0, inc_update: 0, reserved: [0; 32] };
            unsafe {
                let hdc = (c.begin_paint)(hwnd, &mut ps);
                let brush = (c.create_solid_brush)(BLUE);
                (c.fill_rect)(hdc, &Rect { left: 20, top: 20, right: 220, bottom: 120 }, brush);
                (c.delete_object)(brush);
                (c.set_bk_mode)(hdc, TRANSPARENT);
                (c.set_text_color)(hdc, INK);
                let old = (c.select_object)(hdc, FONT);
                let text: Vec<u16> = TEXT.encode_utf16().collect();
                (c.text_out)(hdc, 20, 140, text.as_ptr(), text.len() as i32);
                (c.select_object)(hdc, old);
                (c.end_paint)(hwnd, &ps);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let (x, y) = (lparam as u32 as u16 as i16, (lparam as u32 >> 16) as u16 as i16);
            say(format_args!("WM_LBUTTONDOWN {x},{y}"));
            0
        }
        WM_KEYDOWN => {
            say(format_args!("WM_KEYDOWN 0x{:02X}", wparam));
            0
        }
        WM_CHAR => {
            let ch = char::from_u32(wparam as u32).unwrap_or('?');
            say(format_args!("WM_CHAR {ch:?} U+{:04X}", wparam));
            0
        }
        WM_CLOSE => {
            say(format_args!("WM_CLOSE"));
            unsafe { (c.destroy_window)(hwnd) };
            0
        }
        WM_DESTROY => {
            unsafe { (c.post_quit_message)(0) };
            0
        }
        _ => unsafe { (c.def_window_proc)(hwnd, msg, wparam, lparam) },
    }
}

/// Where in the window (from its top left corner) the system says its close button is: the middle
/// of the points of its title bar for which WM_NCHITTEST says HTCLOSE.
fn close_button(hwnd: Hwnd, w: &Rect) -> Option<(i32, i32)> {
    let c = calls();
    let (mut lo, mut hi) = ((i32::MAX, i32::MAX), (i32::MIN, i32::MIN));
    let (width, height) = (w.right - w.left, w.bottom - w.top);
    for y in 0..height.min(64) {
        for x in (width - 96).max(0)..width {
            let lp = ((w.left + x) as u16 as u32 | ((w.top + y) as u16 as u32) << 16) as isize;
            if unsafe { (c.send_message)(hwnd, WM_NCHITTEST, 0, lp) } == HTCLOSE {
                lo = (lo.0.min(x), lo.1.min(y));
                hi = (hi.0.max(x), hi.1.max(y));
            }
        }
    }
    (lo.0 <= hi.0).then(|| ((lo.0 + hi.0) / 2, (lo.1 + hi.1) / 2))
}

pub fn run() -> ! {
    unsafe { CALLS = Some(load()) };
    let c = calls();
    let class = wide("HelixWindowCheck");
    let title = wide("Prueba de Windows");
    let face = wide("Tahoma");
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    unsafe {
        FONT = (c.create_font)(-20, 0, 0, 0, FW_NORMAL, 0, 0, 0, DEFAULT_CHARSET, 0, 0, 0, 0, face.as_ptr());
    }
    let wc = WndClassExW {
        size: std::mem::size_of::<WndClassExW>() as u32,
        style: 0,
        proc_: window_proc,
        cls_extra: 0,
        wnd_extra: 0,
        instance,
        icon: 0,
        cursor: unsafe { (c.load_cursor)(0, IDC_ARROW) },
        background: COLOR_WINDOW + 1,
        menu_name: std::ptr::null(),
        class_name: class.as_ptr(),
        icon_small: 0,
    };
    if unsafe { (c.register_class)(&wc) } == 0 {
        say(format_args!("window: RegisterClassExW failed"));
        std::process::exit(2);
    }
    let hwnd = unsafe {
        (c.create_window)(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            100,
            100,
            WIDTH,
            HEIGHT,
            0,
            0,
            instance,
            std::ptr::null(),
        )
    };
    if hwnd == 0 {
        say(format_args!("window: CreateWindowExW failed"));
        std::process::exit(2);
    }
    unsafe {
        (c.show_window)(hwnd, SW_SHOWNORMAL);
        (c.update_window)(hwnd);
    }
    let (mut w, mut cr, mut origin) = (Rect::default(), Rect::default(), Point::default());
    unsafe {
        (c.get_window_rect)(hwnd, &mut w);
        (c.get_client_rect)(hwnd, &mut cr);
        (c.client_to_screen)(hwnd, &mut origin);
    }
    say(format_args!("window: {}x{}", w.right - w.left, w.bottom - w.top));
    say(format_args!("client: {}x{} at {},{}", cr.right, cr.bottom, origin.x - w.left, origin.y - w.top));
    match close_button(hwnd, &w) {
        Some((x, y)) => say(format_args!("close: {x},{y}")),
        None => say(format_args!("close: not found")),
    }
    let mut msg = Msg::default();
    loop {
        let r = unsafe { (c.get_message)(&mut msg, 0, 0, 0) };
        if r <= 0 {
            break;
        }
        unsafe {
            (c.translate_message)(&msg);
            (c.dispatch_message)(&msg);
        }
    }
    std::process::exit(if msg.message == 0x0012 { msg.wparam as i32 } else { 1 })
}
