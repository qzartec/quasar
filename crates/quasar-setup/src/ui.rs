#[derive(Clone, Copy, Debug)]
pub struct LayoutRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl LayoutRect {
    pub fn right(self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(self) -> i32 {
        self.y + self.h
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SetupLayout {
    pub scale: f32,
    pub client_h: i32,
    pub hero_w: i32,
    pub content_left: i32,
    pub content_right: i32,
    pub header_sep_y: i32,
    pub edit_dir: LayoutRect,
    pub btn_browse: LayoutRect,
    pub chk_start_menu: LayoutRect,
    pub chk_desktop: LayoutRect,
    pub chk_launch: LayoutRect,
    pub btn_install: LayoutRect,
    pub btn_cancel: LayoutRect,
    pub btn_close: LayoutRect,
    pub progress_bar: LayoutRect,
}

pub const LOGICAL_W: f32 = 680.0;
pub const LOGICAL_H: f32 = 430.0;
pub const MIN_SCALE: f32 = 0.75;
pub const MAX_SCALE: f32 = 1.75;

impl SetupLayout {
    pub fn compute(client_w: i32, client_h: i32, raw_scale: f32) -> Self {
        let scale = raw_scale.clamp(MIN_SCALE, MAX_SCALE);
        let px = |v: f32| (v * scale).round() as i32;
        let hero_w = px(216.0).min(client_w / 2);
        let pad = px(24.0);
        let gap = px(10.0);
        let content_left = hero_w + pad;
        let content_right = (client_w - pad).max(content_left + px(120.0));
        let content_w = (content_right - content_left).max(px(120.0));

        let browse_w = px(96.0);
        let input_h = px(30.0);
        let input_y = px(130.0);
        let edit_w = (content_w - browse_w - gap).max(px(80.0));
        let edit_dir = LayoutRect {
            x: content_left,
            y: input_y,
            w: edit_w,
            h: input_h,
        };
        let btn_browse = LayoutRect {
            x: content_right - browse_w,
            y: input_y,
            w: browse_w,
            h: input_h,
        };

        let chk_h = px(24.0);
        let chk_step = px(32.0);
        let chk_y0 = px(180.0);
        let chk_start_menu = LayoutRect {
            x: content_left,
            y: chk_y0,
            w: content_w,
            h: chk_h,
        };
        let chk_desktop = LayoutRect {
            x: content_left,
            y: chk_y0 + chk_step,
            w: content_w,
            h: chk_h,
        };
        let chk_launch = LayoutRect {
            x: content_left,
            y: chk_y0 + chk_step * 2,
            w: content_w,
            h: chk_h,
        };

        let btn_h = px(34.0);
        let btn_y = (client_h - px(20.0) - btn_h).max(chk_launch.bottom() + px(12.0));
        let cancel_w = px(104.0);
        let install_w = px(128.0);
        let btn_cancel = LayoutRect {
            x: content_right - cancel_w,
            y: btn_y,
            w: cancel_w,
            h: btn_h,
        };
        let btn_install = LayoutRect {
            x: btn_cancel.x - gap - install_w,
            y: btn_y,
            w: install_w,
            h: btn_h,
        };
        let btn_close = LayoutRect {
            x: content_right - install_w,
            y: btn_y,
            w: install_w,
            h: btn_h,
        };
        let progress_bar = LayoutRect {
            x: content_left,
            y: px(270.0),
            w: content_w,
            h: px(18.0),
        };

        Self {
            scale,
            client_h,
            hero_w,
            content_left,
            content_right,
            header_sep_y: px(88.0),
            edit_dir,
            btn_browse,
            chk_start_menu,
            chk_desktop,
            chk_launch,
            btn_install,
            btn_cancel,
            btn_close,
            progress_bar,
        }
    }
}

#[cfg(windows)]
mod win32 {
    use super::{LayoutRect, SetupLayout, LOGICAL_H, LOGICAL_W, MAX_SCALE, MIN_SCALE};
    use crate::artwork::HeroAnimator;
    use crate::i18n::Strings;
    use crate::installer::{run_install, InstallConfig, ProgressEvent};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
        CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, GetDC,
        GetDeviceCaps, InvalidateRect, LineTo, MoveToEx, Rectangle, ReleaseDC, RoundRect,
        SelectObject, SetBkColor, SetBkMode, SetDIBitsToDevice, SetTextColor, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT,
        DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, HBRUSH, HDC, HFONT, LOGPIXELSY, PAINTSTRUCT,
        PS_SOLID, SRCCOPY, TRANSPARENT,
    };
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::{
        AdjustWindowRectExForDpi, GetDpiForWindow, SetProcessDpiAwarenessContext,
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows_sys::Win32::UI::Shell::{
        SHBrowseForFolderW, SHGetPathFromIDListW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS,
        BROWSEINFOW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
        GetMessageW, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, KillTimer,
        LoadCursorW, LoadImageW, MessageBoxW, MoveWindow, PostMessageW, PostQuitMessage,
        RegisterClassW, SendMessageW, SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW,
        ShowWindow, SystemParametersInfoW, TranslateMessage, BM_GETCHECK, BM_SETCHECK,
        BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_OWNERDRAW, BS_PUSHBUTTON, ES_AUTOHSCROLL,
        GWLP_USERDATA, HICON, IDC_ARROW, IMAGE_ICON, MB_ICONERROR, MB_ICONINFORMATION,
        MB_ICONQUESTION, MB_OK, MB_YESNO, MSG, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOZORDER,
        SW_HIDE, SW_SHOW, WM_APP, WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLOREDIT,
        WM_CTLCOLORSTATIC, WM_DESTROY, WM_DPICHANGED, WM_DRAWITEM, WM_ERASEBKGND, WM_PAINT,
        WM_SETFONT, WM_TIMER, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX,
        WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
    };

    const ID_DIR_EDIT: usize = 101;
    const ID_BROWSE_BTN: usize = 102;
    const ID_CHK_START_MENU: usize = 103;
    const ID_CHK_DESKTOP: usize = 104;
    const ID_CHK_LAUNCH: usize = 105;
    const ID_INSTALL_BTN: usize = 106;
    const ID_CANCEL_BTN: usize = 107;
    const ID_CLOSE_BTN: usize = 108;
    const ID_HERO_TIMER: usize = 1;
    const HERO_FRAME_MS: u32 = 33;

    const WM_APP_PROGRESS: u32 = WM_APP + 1;
    const WM_APP_DONE: u32 = WM_APP + 2;
    const ODS_SELECTED: u32 = 0x0001;
    const ODS_FOCUS: u32 = 0x0010;

    const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
        (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
    }

    const COL_BG_MAIN: COLORREF = rgb(16, 20, 18);
    const COL_BG_INPUT: COLORREF = rgb(26, 34, 30);
    const COL_BG_BTN_PRESSED: COLORREF = rgb(36, 48, 42);
    const COL_BORDER: COLORREF = rgb(44, 62, 52);
    const COL_DIVIDER: COLORREF = rgb(32, 52, 42);
    const COL_TEXT: COLORREF = rgb(238, 246, 240);
    const COL_TEXT_DIM: COLORREF = rgb(152, 174, 162);
    const COL_TEXT_MUTED: COLORREF = rgb(104, 122, 113);
    const COL_ACCENT: COLORREF = rgb(76, 224, 118);
    const COL_ACCENT_DARK: COLORREF = rgb(32, 108, 60);
    const COL_ACCENT_PRESS: COLORREF = rgb(44, 138, 78);
    const COL_PILL_BG: COLORREF = rgb(14, 28, 21);
    const COL_AMBER: COLORREF = rgb(229, 148, 43);
    const COL_RED: COLORREF = rgb(224, 82, 82);

    #[repr(C)]
    struct DrawItemStruct {
        ctl_type: u32,
        ctl_id: u32,
        item_id: u32,
        item_action: u32,
        item_state: u32,
        hwnd_item: HWND,
        hdc: HDC,
        rc_item: RECT,
        item_data: usize,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Phase {
        Setup,
        Installing,
        Done,
        Failed,
    }

    struct SharedProgress {
        progress: ProgressEvent,
        finished: Option<Result<String, String>>,
    }

    struct Fonts {
        wordmark: HFONT,
        title: HFONT,
        body: HFONT,
        bold: HFONT,
        mono: HFONT,
        small: HFONT,
    }

    impl Fonts {
        fn create(scale: f32) -> Self {
            let px = |v: f32| ((v * scale).round() as i32).max(9);
            Self {
                wordmark: make_font("Segoe UI", px(21.0), true),
                title: make_font("Segoe UI", px(18.0), true),
                body: make_font("Segoe UI", px(14.0), false),
                bold: make_font("Segoe UI", px(14.0), true),
                mono: make_font("Consolas", px(12.5), false),
                small: make_font("Segoe UI", px(11.5), false),
            }
        }

        fn destroy(&self) {
            // SAFETY: Destroying GDI fonts created by CreateFontW.
            unsafe {
                DeleteObject(self.wordmark);
                DeleteObject(self.title);
                DeleteObject(self.body);
                DeleteObject(self.bold);
                DeleteObject(self.mono);
                DeleteObject(self.small);
            }
        }
    }

    struct HeroCache {
        width: usize,
        height: usize,
        animator: HeroAnimator,
    }

    struct AppState {
        strings: &'static Strings,
        config: InstallConfig,
        target_version: String,
        existing_version: Option<String>,
        phase: Phase,
        layout: SetupLayout,
        fixed_scale: Option<f32>,
        hwnd: HWND,
        br_main: HBRUSH,
        br_input: HBRUSH,
        fonts: Fonts,
        hero: HeroCache,
        anim_start: Instant,
        hero_time_secs: f32,
        edit_dir: HWND,
        btn_browse: HWND,
        chk_start_menu: HWND,
        chk_desktop: HWND,
        chk_launch: HWND,
        btn_install: HWND,
        btn_cancel: HWND,
        btn_close: HWND,
        shared: Arc<Mutex<SharedProgress>>,
        error_text: String,
        exit_code: i32,
    }

    impl AppState {
        fn px(&self, logical: f32) -> i32 {
            (logical * self.layout.scale).round() as i32
        }

        fn ensure_hero_bitmap(&mut self) {
            let w = self.layout.hero_w.max(1) as usize;
            let h = self.layout.client_h.max(1) as usize;
            if self.hero.width != w || self.hero.height != h {
                self.hero.animator = HeroAnimator::new(w, h);
                self.hero.width = w;
                self.hero.height = h;
            }
        }

        fn apply_layout_to_controls(&self) {
            let mv = |h: HWND, r: LayoutRect, font: HFONT| {
                if !h.is_null() {
                    // SAFETY: Moving and setting font on valid child HWND.
                    unsafe {
                        SendMessageW(h, WM_SETFONT, font as WPARAM, 0);
                        MoveWindow(h, r.x, r.y, r.w, r.h, 1);
                    }
                }
            };
            mv(self.edit_dir, self.layout.edit_dir, self.fonts.body);
            mv(self.btn_browse, self.layout.btn_browse, self.fonts.body);
            mv(
                self.chk_start_menu,
                self.layout.chk_start_menu,
                self.fonts.body,
            );
            mv(self.chk_desktop, self.layout.chk_desktop, self.fonts.body);
            mv(self.chk_launch, self.layout.chk_launch, self.fonts.body);
            mv(self.btn_install, self.layout.btn_install, self.fonts.bold);
            mv(self.btn_cancel, self.layout.btn_cancel, self.fonts.body);
            mv(self.btn_close, self.layout.btn_close, self.fonts.body);
        }

        fn set_setup_controls_visible(&self, show: bool) {
            let cmd = if show { SW_SHOW } else { SW_HIDE };
            for h in [
                self.edit_dir,
                self.btn_browse,
                self.chk_start_menu,
                self.chk_desktop,
                self.chk_launch,
                self.btn_install,
                self.btn_cancel,
            ] {
                if !h.is_null() {
                    // SAFETY: Valid child HWND.
                    unsafe { ShowWindow(h, cmd) };
                }
            }
        }

        fn start_install(&mut self) {
            if self.phase != Phase::Setup && !self.config.is_update {
                return;
            }
            if !self.config.is_update {
                let text = read_hwnd_text(self.edit_dir);
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    self.config.install_dir = PathBuf::from(trimmed);
                }
                // SAFETY: Reading checkbox states from valid child button HWNDs.
                unsafe {
                    self.config.create_start_menu =
                        SendMessageW(self.chk_start_menu, BM_GETCHECK, 0, 0) == 1;
                    self.config.create_desktop =
                        SendMessageW(self.chk_desktop, BM_GETCHECK, 0, 0) == 1;
                    self.config.launch_after =
                        SendMessageW(self.chk_launch, BM_GETCHECK, 0, 0) == 1;
                }
            }
            self.phase = Phase::Installing;
            self.set_setup_controls_visible(false);
            // SAFETY: Hiding close button during active installation.
            unsafe {
                ShowWindow(self.btn_close, SW_HIDE);
                InvalidateRect(self.hwnd, std::ptr::null(), 0);
            }

            let cfg = self.config.clone();
            let shared = Arc::clone(&self.shared);
            let hwnd_val = self.hwnd as isize;
            std::thread::spawn(move || {
                let shared_cb = Arc::clone(&shared);
                let outcome = run_install(&cfg, move |ev| {
                    if let Ok(mut g) = shared_cb.lock() {
                        g.progress = ev;
                    }
                    // SAFETY: Posting WM_APP_PROGRESS to main window handle.
                    unsafe { PostMessageW(hwnd_val as HWND, WM_APP_PROGRESS, 0, 0) };
                });
                if let Ok(mut g) = shared.lock() {
                    g.finished = Some(outcome);
                }
                // SAFETY: Posting WM_APP_DONE to main window handle.
                unsafe { PostMessageW(hwnd_val as HWND, WM_APP_DONE, 0, 0) };
            });
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn read_hwnd_text(hwnd: HWND) -> String {
        // SAFETY: Querying window text from valid HWND.
        unsafe {
            let len = GetWindowTextLengthW(hwnd);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (len as usize) + 1];
            let got = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            String::from_utf16_lossy(&buf[..got.max(0) as usize])
        }
    }

    fn browse_for_folder(owner: HWND, prompt: &str) -> Option<PathBuf> {
        let title = to_wide(prompt);
        let mut bi: BROWSEINFOW = unsafe { std::mem::zeroed() };
        bi.hwndOwner = owner;
        bi.lpszTitle = title.as_ptr();
        bi.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
        // SAFETY: Calling Win32 shell folder picker.
        let pidl = unsafe { SHBrowseForFolderW(&mut bi) };
        if pidl.is_null() {
            return None;
        }
        let mut path_buf = [0u16; 1024];
        // SAFETY: Converting PIDL to filesystem path.
        let ok = unsafe { SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr()) };
        #[link(name = "ole32")]
        extern "system" {
            fn CoTaskMemFree(pv: *const core::ffi::c_void);
        }
        // SAFETY: Freeing shell PIDL.
        unsafe { CoTaskMemFree(pidl.cast()) };
        if ok == 0 {
            return None;
        }
        let end = path_buf.iter().position(|&c| c == 0).unwrap_or(path_buf.len());
        let s = String::from_utf16_lossy(&path_buf[..end]);
        (!s.is_empty()).then(|| PathBuf::from(s))
    }

    fn enable_dark_titlebar(hwnd: HWND) {
        #[link(name = "dwmapi")]
        extern "system" {
            fn DwmSetWindowAttribute(
                hwnd: HWND,
                dw_attribute: u32,
                pv_attribute: *const core::ffi::c_void,
                cb_attribute: u32,
            ) -> i32;
        }
        let dark: i32 = 1;
        // SAFETY: Setting immersive dark mode attribute on top-level HWND.
        unsafe {
            if DwmSetWindowAttribute(hwnd, 20, (&dark as *const i32).cast(), 4) != 0 {
                let _ = DwmSetWindowAttribute(hwnd, 19, (&dark as *const i32).cast(), 4);
            }
        }
    }

    fn make_font(name: &str, height_px: i32, bold: bool) -> HFONT {
        let face = to_wide(name);
        let weight = if bold { 700 } else { 400 };
        // SAFETY: Creating ClearType GDI font.
        unsafe {
            CreateFontW(
                -height_px,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                1,
                0,
                0,
                5,
                0,
                face.as_ptr(),
            )
        }
    }

    fn draw_text_line(
        hdc: HDC,
        text: &str,
        rect: &RECT,
        font: HFONT,
        color: COLORREF,
        flags: u32,
    ) {
        let wide = to_wide(text);
        let mut r = *rect;
        // SAFETY: Drawing UTF-16 text into valid HDC.
        unsafe {
            SelectObject(hdc, font);
            SetTextColor(hdc, color);
            SetBkMode(hdc, TRANSPARENT as i32);
            DrawTextW(hdc, wide.as_ptr(), -1, &mut r, flags);
        }
    }

    fn paint_scene(state: &mut AppState, hdc: HDC, client: RECT) {
        state.ensure_hero_bitmap();
        let boost = if state.phase == Phase::Installing {
            1.25
        } else {
            1.0
        };
        let hero_pixels = state.hero.animator.render_frame(state.hero_time_secs, boost);
        // SAFETY: Filling main background and blitting animated BGRA hero artwork.
        unsafe {
            FillRect(hdc, &client, state.br_main);

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: state.hero.width as i32,
                    biHeight: -(state.hero.height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB as u32,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [std::mem::zeroed()],
            };
            SetDIBitsToDevice(
                hdc,
                0,
                0,
                state.hero.width as u32,
                state.hero.height as u32,
                0,
                0,
                0,
                state.hero.height as u32,
                hero_pixels.as_ptr().cast(),
                &bmi,
                DIB_RGB_COLORS,
            );

            let hw = state.layout.hero_w;
            let ch = client.bottom;

            let word_rect = RECT {
                left: state.px(16.0),
                top: state.px(22.0),
                right: hw - state.px(16.0),
                bottom: state.px(48.0),
            };
            draw_text_line(
                hdc,
                "QUASAR",
                &word_rect,
                state.fonts.wordmark,
                COL_TEXT,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
            );
            let sub_rect = RECT {
                left: state.px(16.0),
                top: state.px(47.0),
                right: hw - state.px(16.0),
                bottom: state.px(65.0),
            };
            draw_text_line(
                hdc,
                "T E R M I N A L",
                &sub_rect,
                state.fonts.mono,
                COL_ACCENT,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
            );

            let pill_w = (hw - state.px(44.0)).max(state.px(90.0));
            let pill_h = state.px(24.0);
            let pill_x = (hw - pill_w) / 2;
            let pill_y = ch - state.px(74.0);
            let pill_pen = CreatePen(PS_SOLID as i32, 1, COL_BORDER);
            let pill_br = CreateSolidBrush(COL_PILL_BG);
            let old_p = SelectObject(hdc, pill_pen);
            let old_b = SelectObject(hdc, pill_br);
            let rad = state.px(12.0);
            RoundRect(hdc, pill_x, pill_y, pill_x + pill_w, pill_y + pill_h, rad, rad);
            SelectObject(hdc, old_p);
            SelectObject(hdc, old_b);
            DeleteObject(pill_pen);
            DeleteObject(pill_br);

            let pill_rect = RECT {
                left: pill_x,
                top: pill_y,
                right: pill_x + pill_w,
                bottom: pill_y + pill_h,
            };
            draw_text_line(
                hdc,
                &format!("v{}", state.target_version),
                &pill_rect,
                state.fonts.mono,
                COL_ACCENT,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
            );

            let feat_rect = RECT {
                left: state.px(10.0),
                top: ch - state.px(44.0),
                right: hw - state.px(10.0),
                bottom: ch - state.px(26.0),
            };
            draw_text_line(
                hdc,
                "SSH • SFTP • RDP • VNC • Vault",
                &feat_rect,
                state.fonts.small,
                COL_TEXT_DIM,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
            );

            let brand_rect = RECT {
                left: state.px(10.0),
                top: ch - state.px(24.0),
                right: hw - state.px(10.0),
                bottom: ch - state.px(8.0),
            };
            draw_text_line(
                hdc,
                "Qzartec",
                &brand_rect,
                state.fonts.small,
                COL_TEXT_MUTED,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
            );

            let div_pen = CreatePen(PS_SOLID as i32, 1, COL_DIVIDER);
            let old_div = SelectObject(hdc, div_pen);
            MoveToEx(hdc, hw, 0, std::ptr::null_mut());
            LineTo(hdc, hw, ch);
            MoveToEx(
                hdc,
                state.layout.content_left,
                state.layout.header_sep_y,
                std::ptr::null_mut(),
            );
            LineTo(hdc, state.layout.content_right, state.layout.header_sep_y);
            SelectObject(hdc, old_div);
            DeleteObject(div_pen);

            let title = if state.config.is_update {
                state.strings.update_title
            } else {
                state.strings.setup_title
            };
            let title_rect = RECT {
                left: state.layout.content_left,
                top: state.px(22.0),
                right: state.layout.content_right,
                bottom: state.px(52.0),
            };
            draw_text_line(
                hdc,
                title,
                &title_rect,
                state.fonts.title,
                COL_TEXT,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
            );

            let ver_text = match &state.existing_version {
                Some(old) if old != &state.target_version => {
                    format!("v{old}  ->  v{}", state.target_version)
                }
                _ => format!("v{}", state.target_version),
            };
            let ver_rect = RECT {
                left: state.layout.content_left,
                top: state.px(54.0),
                right: state.layout.content_right,
                bottom: state.px(76.0),
            };
            draw_text_line(
                hdc,
                &ver_text,
                &ver_rect,
                state.fonts.mono,
                COL_ACCENT,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER,
            );

            match state.phase {
                Phase::Setup => {
                    let lbl_rect = RECT {
                        left: state.layout.content_left,
                        top: state.px(102.0),
                        right: state.layout.content_right,
                        bottom: state.px(124.0),
                    };
                    draw_text_line(
                        hdc,
                        state.strings.install_dir_label,
                        &lbl_rect,
                        state.fonts.body,
                        COL_TEXT_DIM,
                        DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                    );
                }
                Phase::Installing | Phase::Done | Phase::Failed => {
                    let prog = state
                        .shared
                        .lock()
                        .map(|g| g.progress.clone())
                        .unwrap_or(ProgressEvent {
                            step: 0,
                            percent: 0,
                            detail: String::new(),
                            rollback: false,
                        });
                    let steps = [
                        state.strings.step_wait,
                        state.strings.step_verify,
                        state.strings.step_backup,
                        state.strings.step_install,
                        if state.config.launch_after || state.config.is_update {
                            state.strings.step_launch
                        } else {
                            state.strings.step_finish
                        },
                    ];
                    let row_h = state.px(30.0);
                    let mut y = state.px(104.0);
                    let line_x = state.layout.content_left + state.px(8.0);
                    let conn_pen = CreatePen(PS_SOLID as i32, 1, COL_DIVIDER);
                    let old_cp = SelectObject(hdc, conn_pen);
                    MoveToEx(hdc, line_x, y + state.px(14.0), std::ptr::null_mut());
                    LineTo(hdc, line_x, y + row_h * 4 + state.px(10.0));
                    SelectObject(hdc, old_cp);
                    DeleteObject(conn_pen);

                    for (idx, label) in steps.iter().enumerate() {
                        let (marker, m_col, t_col, font) = if state.phase == Phase::Done
                            || idx < prog.step
                        {
                            ("\u{2713}", COL_ACCENT, COL_TEXT_DIM, state.fonts.body)
                        } else if idx == prog.step {
                            let mc = if state.phase == Phase::Failed {
                                COL_RED
                            } else if prog.rollback {
                                COL_AMBER
                            } else {
                                COL_ACCENT
                            };
                            ("\u{25CF}", mc, COL_TEXT, state.fonts.bold)
                        } else {
                            ("\u{25CB}", COL_TEXT_MUTED, COL_TEXT_MUTED, state.fonts.body)
                        };
                        let m_bg = RECT {
                            left: state.layout.content_left,
                            top: y + state.px(2.0),
                            right: state.layout.content_left + state.px(20.0),
                            bottom: y + state.px(22.0),
                        };
                        FillRect(hdc, &m_bg, state.br_main);
                        let m_rect = RECT {
                            left: state.layout.content_left,
                            top: y,
                            right: state.layout.content_left + state.px(22.0),
                            bottom: y + state.px(24.0),
                        };
                        draw_text_line(
                            hdc,
                            marker,
                            &m_rect,
                            state.fonts.bold,
                            m_col,
                            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
                        );
                        let t_rect = RECT {
                            left: state.layout.content_left + state.px(28.0),
                            top: y,
                            right: state.layout.content_right,
                            bottom: y + state.px(24.0),
                        };
                        draw_text_line(
                            hdc,
                            label,
                            &t_rect,
                            font,
                            t_col,
                            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
                        );
                        y += row_h;
                    }

                    let br = state.layout.progress_bar;
                    let bar_rect = RECT {
                        left: br.x,
                        top: br.y,
                        right: br.right(),
                        bottom: br.bottom(),
                    };
                    let track_pen = CreatePen(PS_SOLID as i32, 1, COL_BORDER);
                    let old_tp = SelectObject(hdc, track_pen);
                    let old_tb = SelectObject(hdc, state.br_input);
                    let brad = state.px(8.0);
                    RoundRect(
                        hdc,
                        bar_rect.left,
                        bar_rect.top,
                        bar_rect.right,
                        bar_rect.bottom,
                        brad,
                        brad,
                    );
                    SelectObject(hdc, old_tp);
                    SelectObject(hdc, old_tb);
                    DeleteObject(track_pen);

                    let pct = if state.phase == Phase::Done {
                        100
                    } else {
                        prog.percent.min(100)
                    };
                    let inner_w = (bar_rect.right - bar_rect.left - 4).max(0);
                    let fill_w = (inner_w * i32::from(pct)) / 100;
                    if fill_w > 0 {
                        let fill_col = if state.phase == Phase::Failed {
                            COL_RED
                        } else if prog.rollback {
                            COL_AMBER
                        } else {
                            COL_ACCENT
                        };
                        let fpen = CreatePen(PS_SOLID as i32, 1, fill_col);
                        let fbr = CreateSolidBrush(fill_col);
                        let old_fp = SelectObject(hdc, fpen);
                        let old_fb = SelectObject(hdc, fbr);
                        let frad = state.px(6.0);
                        RoundRect(
                            hdc,
                            bar_rect.left + 2,
                            bar_rect.top + 2,
                            (bar_rect.left + 2 + fill_w).min(bar_rect.right - 2),
                            bar_rect.bottom - 2,
                            frad,
                            frad,
                        );
                        SelectObject(hdc, old_fp);
                        SelectObject(hdc, old_fb);
                        DeleteObject(fpen);
                        DeleteObject(fbr);
                    }

                    let detail_text = if state.phase == Phase::Failed {
                        state.strings.install_failed
                    } else if state.phase == Phase::Done {
                        state.strings.install_complete
                    } else if prog.rollback {
                        state.strings.rollback_status
                    } else {
                        prog.detail.as_str()
                    };
                    let det_rect = RECT {
                        left: state.layout.content_left,
                        top: bar_rect.bottom + state.px(8.0),
                        right: state.layout.content_right - state.px(60.0),
                        bottom: bar_rect.bottom + state.px(30.0),
                    };
                    draw_text_line(
                        hdc,
                        detail_text,
                        &det_rect,
                        state.fonts.mono,
                        if state.phase == Phase::Failed {
                            COL_RED
                        } else if state.phase == Phase::Done {
                            COL_ACCENT
                        } else {
                            COL_TEXT_DIM
                        },
                        DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
                    );

                    let pct_rect = RECT {
                        left: state.layout.content_right - state.px(58.0),
                        top: bar_rect.bottom + state.px(8.0),
                        right: state.layout.content_right,
                        bottom: bar_rect.bottom + state.px(30.0),
                    };
                    draw_text_line(
                        hdc,
                        &format!("{pct}%"),
                        &pct_rect,
                        state.fonts.mono,
                        COL_TEXT,
                        DT_RIGHT | DT_SINGLELINE | DT_VCENTER,
                    );

                    if state.phase == Phase::Failed && !state.error_text.is_empty() {
                        let err_rect = RECT {
                            left: state.layout.content_left,
                            top: bar_rect.bottom + state.px(34.0),
                            right: state.layout.content_right,
                            bottom: state.layout.btn_close.y - state.px(8.0),
                        };
                        draw_text_line(
                            hdc,
                            &state.error_text,
                            &err_rect,
                            state.fonts.small,
                            COL_TEXT_DIM,
                            DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS,
                        );
                    } else if state.phase == Phase::Installing {
                        let note_rect = RECT {
                            left: state.layout.content_left,
                            top: ch - state.px(42.0),
                            right: state.layout.content_right,
                            bottom: ch - state.px(16.0),
                        };
                        draw_text_line(
                            hdc,
                            state.strings.notice_wait,
                            &note_rect,
                            state.fonts.small,
                            COL_TEXT_MUTED,
                            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
                        );
                    }
                }
            }
        }
    }

    fn draw_owner_button(
        state: &AppState,
        hdc: HDC,
        rc_item: &RECT,
        is_primary: bool,
        pressed: bool,
        focused: bool,
        label: &str,
    ) {
        let bg = if is_primary {
            if pressed {
                COL_ACCENT_PRESS
            } else {
                COL_ACCENT_DARK
            }
        } else if pressed {
            COL_BG_BTN_PRESSED
        } else {
            COL_BG_INPUT
        };
        let border = if is_primary || focused {
            COL_ACCENT
        } else {
            COL_BORDER
        };
        // SAFETY: Drawing owner-drawn button into valid HDC using caller-owned brush/font state.
        unsafe {
            let br = CreateSolidBrush(bg);
            let pen = CreatePen(PS_SOLID as i32, 1, border);
            let old_br = SelectObject(hdc, br);
            let old_pen = SelectObject(hdc, pen);
            FillRect(hdc, rc_item, state.br_main);
            let rad = state.px(6.0);
            if rad >= 4 {
                RoundRect(
                    hdc,
                    rc_item.left,
                    rc_item.top,
                    rc_item.right,
                    rc_item.bottom,
                    rad,
                    rad,
                );
            } else {
                Rectangle(hdc, rc_item.left, rc_item.top, rc_item.right, rc_item.bottom);
            }
            SelectObject(hdc, old_br);
            SelectObject(hdc, old_pen);
            DeleteObject(br);
            DeleteObject(pen);
            draw_text_line(
                hdc,
                label,
                rc_item,
                if is_primary {
                    state.fonts.bold
                } else {
                    state.fonts.body
                },
                COL_TEXT,
                DT_SINGLELINE | DT_VCENTER | DT_CENTER,
            );
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;
        match msg {
            WM_ERASEBKGND => 1,
            WM_CLOSE => {
                if state.phase == Phase::Installing {
                    return 0;
                }
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                KillTimer(hwnd, ID_HERO_TIMER);
                PostQuitMessage(0);
                0
            }
            WM_TIMER => {
                if wparam == ID_HERO_TIMER {
                    state.hero_time_secs = state.anim_start.elapsed().as_secs_f32();
                    let hero_rect = RECT {
                        left: 0,
                        top: 0,
                        right: state.layout.hero_w.max(1),
                        bottom: state.layout.client_h.max(1),
                    };
                    InvalidateRect(hwnd, &hero_rect, 0);
                }
                0
            }
            WM_DPICHANGED => {
                if state.fixed_scale.is_none() {
                    let new_dpi = (wparam & 0xFFFF) as u32;
                    let new_scale = ((new_dpi as f32) / 96.0).clamp(MIN_SCALE, MAX_SCALE);
                    let suggested = &*(lparam as *const RECT);
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        suggested.left,
                        suggested.top,
                        suggested.right - suggested.left,
                        suggested.bottom - suggested.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    let mut client: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut client);
                    state.fonts.destroy();
                    state.fonts = Fonts::create(new_scale);
                    state.layout = SetupLayout::compute(client.right, client.bottom, new_scale);
                    state.apply_layout_to_controls();
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                0
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                let hdc = wparam as HDC;
                SetTextColor(hdc, COL_TEXT);
                SetBkColor(hdc, COL_BG_MAIN);
                state.br_main as LRESULT
            }
            WM_CTLCOLOREDIT => {
                let hdc = wparam as HDC;
                SetTextColor(hdc, COL_TEXT);
                SetBkColor(hdc, COL_BG_INPUT);
                state.br_input as LRESULT
            }
            WM_DRAWITEM => {
                let dis = &*(lparam as *const DrawItemStruct);
                let is_primary = dis.ctl_id == ID_INSTALL_BTN as u32;
                let pressed = (dis.item_state & ODS_SELECTED) != 0;
                let focused = (dis.item_state & ODS_FOCUS) != 0;
                let label = read_hwnd_text(dis.hwnd_item);
                draw_owner_button(
                    state,
                    dis.hdc,
                    &dis.rc_item,
                    is_primary,
                    pressed,
                    focused,
                    &label,
                );
                1
            }
            WM_COMMAND => {
                let id = (wparam & 0xFFFF) as usize;
                match id {
                    ID_BROWSE_BTN => {
                        if let Some(dir) = browse_for_folder(hwnd, state.strings.browse_prompt) {
                            let w = to_wide(&dir.to_string_lossy());
                            SetWindowTextW(state.edit_dir, w.as_ptr());
                        }
                    }
                    ID_INSTALL_BTN => {
                        state.start_install();
                    }
                    ID_CANCEL_BTN | ID_CLOSE_BTN => {
                        if state.phase != Phase::Installing {
                            DestroyWindow(hwnd);
                        }
                    }
                    _ => {}
                }
                0
            }
            WM_APP_PROGRESS => {
                InvalidateRect(hwnd, std::ptr::null(), 0);
                0
            }
            WM_APP_DONE => {
                let finished = state.shared.lock().ok().and_then(|mut g| g.finished.take());
                match finished {
                    Some(Ok(_)) => {
                        state.phase = Phase::Done;
                        state.exit_code = 0;
                        if state.config.launch_after || state.config.is_update {
                            DestroyWindow(hwnd);
                            return 0;
                        }
                        let w = to_wide(state.strings.finish_btn);
                        SetWindowTextW(state.btn_close, w.as_ptr());
                        ShowWindow(state.btn_close, SW_SHOW);
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    Some(Err(err)) => {
                        state.phase = Phase::Failed;
                        state.exit_code = 1;
                        state.error_text = err;
                        let w = to_wide(state.strings.close_btn);
                        SetWindowTextW(state.btn_close, w.as_ptr());
                        ShowWindow(state.btn_close, SW_SHOW);
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    None => {}
                }
                0
            }
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut client: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut client);
                let cw = client.right.max(1);
                let ch = client.bottom.max(1);
                let mem_dc = CreateCompatibleDC(hdc);
                let mem_bmp = CreateCompatibleBitmap(hdc, cw, ch);
                let old_bmp = SelectObject(mem_dc, mem_bmp);
                paint_scene(state, mem_dc, client);
                BitBlt(hdc, 0, 0, cw, ch, mem_dc, 0, 0, SRCCOPY);
                SelectObject(mem_dc, old_bmp);
                DeleteObject(mem_bmp);
                DeleteDC(mem_dc);
                EndPaint(hwnd, &mut ps);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub fn run_gui(
        config: InstallConfig,
        strings: &'static Strings,
        target_version: String,
        existing_version: Option<String>,
        scale_override: Option<f32>,
    ) -> i32 {
        // SAFETY: Enable Per-Monitor V2 DPI awareness and STA COM before creating UI.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        }
        let hinst: HINSTANCE = unsafe { GetModuleHandleW(std::ptr::null()) };
        let sys_dpi = unsafe {
            let hdc = GetDC(std::ptr::null_mut());
            let d = if hdc.is_null() {
                96
            } else {
                let v = GetDeviceCaps(hdc, LOGPIXELSY as i32);
                ReleaseDC(std::ptr::null_mut(), hdc);
                v.max(72)
            };
            d as u32
        };

        let mut work_area: RECT = unsafe { std::mem::zeroed() };
        let has_work = unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                (&mut work_area as *mut RECT).cast(),
                0,
            ) != 0
        };
        let mut scale = scale_override
            .unwrap_or_else(|| (sys_dpi as f32) / 96.0)
            .clamp(MIN_SCALE, MAX_SCALE);
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_VISIBLE;

        if has_work {
            let wa_w = (work_area.right - work_area.left - 24).max(400) as f32;
            let wa_h = (work_area.bottom - work_area.top - 48).max(300) as f32;
            let fit = (wa_w / LOGICAL_W).min(wa_h / LOGICAL_H);
            if fit < scale {
                scale = fit.clamp(MIN_SCALE, MAX_SCALE);
            }
        }

        let desired_cw = (LOGICAL_W * scale).round() as i32;
        let desired_ch = (LOGICAL_H * scale).round() as i32;
        let mut win_rect = RECT {
            left: 0,
            top: 0,
            right: desired_cw,
            bottom: desired_ch,
        };
        let eff_dpi = (scale * 96.0).round() as u32;
        // SAFETY: Adjusting client rect to outer window rect for exact DPI.
        unsafe {
            let _ = AdjustWindowRectExForDpi(&mut win_rect, style, 0, 0, eff_dpi);
        }
        let win_w = win_rect.right - win_rect.left;
        let win_h = win_rect.bottom - win_rect.top;
        let (x, y) = if has_work {
            let cx = work_area.left + ((work_area.right - work_area.left) - win_w) / 2;
            let cy = work_area.top + ((work_area.bottom - work_area.top) - win_h) / 2;
            (cx.max(work_area.left), cy.max(work_area.top))
        } else {
            (100, 100)
        };

        let class_name = to_wide("QuasarSetupWindowClass");
        let ico_px = (32.0 * scale).round() as i32;
        // SAFETY: Loading embedded icon resource ID 1.
        let icon = unsafe {
            LoadImageW(
                hinst,
                1usize as *const u16,
                IMAGE_ICON,
                ico_px,
                ico_px,
                0,
            ) as HICON
        };
        let wc = WNDCLASSW {
            style: 0x0003,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: icon,
            hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        // SAFETY: Registering installer window class.
        unsafe { RegisterClassW(&wc) };

        let title_w = to_wide(if config.is_update {
            strings.update_title
        } else {
            strings.setup_title
        });
        // SAFETY: Creating main installer window.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                title_w.as_ptr(),
                style,
                x,
                y,
                win_w,
                win_h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            unsafe { CoUninitialize() };
            return 1;
        }
        enable_dark_titlebar(hwnd);

        if scale_override.is_none() {
            // SAFETY: Querying exact per-monitor DPI of created window.
            let win_dpi = unsafe { GetDpiForWindow(hwnd) };
            if win_dpi > 0 {
                let actual = ((win_dpi as f32) / 96.0).clamp(MIN_SCALE, MAX_SCALE);
                if (actual - scale).abs() > 0.02 {
                    scale = actual;
                }
            }
        }

        let mut client: RECT = unsafe { std::mem::zeroed() };
        unsafe { GetClientRect(hwnd, &mut client) };
        let layout = SetupLayout::compute(client.right, client.bottom, scale);
        let fonts = Fonts::create(layout.scale);
        let br_main = unsafe { CreateSolidBrush(COL_BG_MAIN) };
        let br_input = unsafe { CreateSolidBrush(COL_BG_INPUT) };

        let make_ctrl = |cls: &str, text: &str, st: u32, r: LayoutRect, id: usize, f: HFONT| -> HWND {
            let wc = to_wide(cls);
            let wt = to_wide(text);
            // SAFETY: Creating standard Win32 child control inside valid parent hwnd.
            let child = unsafe {
                CreateWindowExW(
                    0,
                    wc.as_ptr(),
                    wt.as_ptr(),
                    WS_CHILD | st,
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    hwnd,
                    id as _,
                    hinst,
                    std::ptr::null(),
                )
            };
            unsafe { SendMessageW(child, WM_SETFONT, f as WPARAM, 1) };
            child
        };

        let edit_dir = make_ctrl(
            "EDIT",
            &config.install_dir.to_string_lossy(),
            WS_VISIBLE | WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            layout.edit_dir,
            ID_DIR_EDIT,
            fonts.body,
        );
        let btn_browse = make_ctrl(
            "BUTTON",
            strings.browse_btn,
            WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW as u32,
            layout.btn_browse,
            ID_BROWSE_BTN,
            fonts.body,
        );
        let chk_start_menu = make_ctrl(
            "BUTTON",
            strings.start_menu_shortcut,
            WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX as u32,
            layout.chk_start_menu,
            ID_CHK_START_MENU,
            fonts.body,
        );
        let chk_desktop = make_ctrl(
            "BUTTON",
            strings.desktop_shortcut,
            WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX as u32,
            layout.chk_desktop,
            ID_CHK_DESKTOP,
            fonts.body,
        );
        let chk_launch = make_ctrl(
            "BUTTON",
            strings.launch_after_install,
            WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX as u32,
            layout.chk_launch,
            ID_CHK_LAUNCH,
            fonts.body,
        );
        let install_lbl = if existing_version.is_some() {
            strings.update_btn
        } else {
            strings.install_btn
        };
        let btn_install = make_ctrl(
            "BUTTON",
            install_lbl,
            WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON as u32 | BS_OWNERDRAW as u32,
            layout.btn_install,
            ID_INSTALL_BTN,
            fonts.bold,
        );
        let btn_cancel = make_ctrl(
            "BUTTON",
            strings.cancel_btn,
            WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32 | BS_OWNERDRAW as u32,
            layout.btn_cancel,
            ID_CANCEL_BTN,
            fonts.body,
        );
        let btn_close = make_ctrl(
            "BUTTON",
            strings.close_btn,
            WS_TABSTOP | BS_PUSHBUTTON as u32 | BS_OWNERDRAW as u32,
            layout.btn_close,
            ID_CLOSE_BTN,
            fonts.body,
        );

        // SAFETY: Setting initial checkbox states.
        unsafe {
            SendMessageW(
                chk_start_menu,
                BM_SETCHECK,
                usize::from(config.create_start_menu),
                0,
            );
            SendMessageW(
                chk_desktop,
                BM_SETCHECK,
                usize::from(config.create_desktop),
                0,
            );
            SendMessageW(
                chk_launch,
                BM_SETCHECK,
                usize::from(config.launch_after),
                0,
            );
        }

        let is_update = config.is_update;
        let hero_w = layout.hero_w.max(1) as usize;
        let hero_h = layout.client_h.max(1) as usize;
        let mut boxed = Box::new(AppState {
            strings,
            config,
            target_version,
            existing_version,
            phase: Phase::Setup,
            layout,
            fixed_scale: scale_override,
            hwnd,
            br_main,
            br_input,
            fonts,
            hero: HeroCache {
                width: hero_w,
                height: hero_h,
                animator: HeroAnimator::new(hero_w, hero_h),
            },
            anim_start: Instant::now(),
            hero_time_secs: 0.0,
            edit_dir,
            btn_browse,
            chk_start_menu,
            chk_desktop,
            chk_launch,
            btn_install,
            btn_cancel,
            btn_close,
            shared: Arc::new(Mutex::new(SharedProgress {
                progress: ProgressEvent {
                    step: 0,
                    percent: 0,
                    detail: String::new(),
                    rollback: false,
                },
                finished: None,
            })),
            error_text: String::new(),
            exit_code: 0,
        });

        let state_ptr: *mut AppState = &mut *boxed;
        // SAFETY: Storing Box pointer in GWLP_USERDATA for lifetime of message loop.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
            SetTimer(hwnd, ID_HERO_TIMER, HERO_FRAME_MS, None);
        }

        if is_update {
            boxed.start_install();
        }

        let mut msg: MSG = unsafe { std::mem::zeroed() };
        // SAFETY: Standard Win32 message loop.
        unsafe {
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            boxed.fonts.destroy();
            DeleteObject(br_main);
            DeleteObject(br_input);
            CoUninitialize();
        }
        boxed.exit_code
    }

    pub fn confirm_uninstall(strings: &Strings) -> bool {
        let title = to_wide(strings.uninstall_title);
        let text = to_wide(strings.uninstall_confirm);
        // SAFETY: Standard Win32 MessageBoxW confirmation.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_YESNO | MB_ICONQUESTION,
            ) == 6
        }
    }

    pub fn show_message(title: &str, text: &str, is_error: bool) {
        let wt = to_wide(title);
        let wm = to_wide(text);
        let flags = MB_OK | if is_error { MB_ICONERROR } else { MB_ICONINFORMATION };
        // SAFETY: Standard Win32 MessageBoxW notification.
        unsafe { MessageBoxW(std::ptr::null_mut(), wm.as_ptr(), wt.as_ptr(), flags) };
    }

    
}

#[cfg(windows)]
pub use win32::{confirm_uninstall, run_gui, show_message};

#[cfg(not(windows))]
pub fn run_gui(
    _config: crate::installer::InstallConfig,
    _strings: &'static crate::i18n::Strings,
    _target_version: String,
    _existing_version: Option<String>,
    _scale_override: Option<f32>,
) -> i32 {
    1
}

#[cfg(not(windows))]
pub fn confirm_uninstall(_strings: &crate::i18n::Strings) -> bool {
    false
}

#[cfg(not(windows))]
pub fn show_message(_title: &str, _text: &str, _is_error: bool) {}


