// ═══════════════════════════════════════════════════════════════════════════
//  HLR Browser  —  native-windows-gui + WebView2  (HiDPI, Segoe UI)
// ═══════════════════════════════════════════════════════════════════════════
#![windows_subsystem = "windows"]

mod cookies;
mod webview;

use std::cell::RefCell;

use windows::Win32::{
    Foundation::BOOL,
    System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
    UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER},
    UI::HiDpi::GetDpiForWindow,
};

use native_windows_gui    as nwg;
use native_windows_derive as nwd;

// Structure to cache all window handles so the layout engine can resize them
struct LayoutHwnds {
    window: usize,
    navbar: usize,
    btn_back: usize,
    btn_forward: usize,
    btn_refresh: usize,
    addr_bar: usize,
    btn_go: usize,
    sidebar: usize,
    lbl_tools: usize,
    btn_view_html: usize,
    btn_export: usize,
    btn_import: usize,
    sep_line: usize,
    btn_extract_data: usize,
}

thread_local! {
    static ENTER_HANDLER:  RefCell<Option<nwg::RawEventHandler>> = RefCell::new(None);
    static RESIZE_HANDLER: RefCell<Option<nwg::RawEventHandler>> = RefCell::new(None);
    // Cache UI handles for the resizer to access without fighting the borrow checker
    static UI_HWNDS:       RefCell<Option<LayoutHwnds>> = RefCell::new(None);
    // Prevents dynamic scaled fonts from dropping out of memory
    static DYNAMIC_FONTS:  RefCell<Vec<nwg::Font>> = RefCell::new(Vec::new());
}

// ═══════════════════════════════════════════════════════════════════════════
//  NWG Application struct
// ═══════════════════════════════════════════════════════════════════════════
#[derive(Default, nwd::NwgUi)]
pub struct HlrApp {

    // 1. Target the resources embedded into the .exe by winres
    #[nwg_resource]
    embed: nwg::EmbedResource,

    // 2. Load the specific icon using &data instead of &self
    #[nwg_resource(source_embed: Some(&data.embed), source_embed_id: 1)]
    app_icon: nwg::Icon,

    #[nwg_control(
        title: "HLR Browser  —  hlr.simetris.net",
        size:  (1366, 850),
        icon:  Some(&data.app_icon), // <--- Changed from &self to &data
        flags: "MAIN_WINDOW"
    )]
    #[nwg_events(OnWindowClose:[HlrApp::on_close])]
    window: nwg::Window,

    // ── Navigation bar (Positions are dummy values; DPI engine takes over) ─
    #[nwg_control(parent: window, flags: "VISIBLE")]
    navbar: nwg::Frame,

    #[nwg_control(parent: navbar, text: "\u{E72B}")]
    #[nwg_events(OnButtonClick:[HlrApp::nav_back])]
    btn_back: nwg::Button,

    #[nwg_control(parent: navbar, text: "\u{E72A}")]
    #[nwg_events(OnButtonClick: [HlrApp::nav_forward])]
    btn_forward: nwg::Button,

    #[nwg_control(parent: navbar, text: "\u{E72C}")]
    #[nwg_events(OnButtonClick:[HlrApp::nav_refresh])]
    btn_refresh: nwg::Button,

    #[nwg_control(parent: navbar, text: "https://hlr.simetris.net")]
    addr_bar: nwg::TextInput,

    #[nwg_control(parent: navbar, text: "Go")]
    #[nwg_events(OnButtonClick:[HlrApp::nav_go])]
    btn_go: nwg::Button,

    // ── Right sidebar ─────────────────────────────────────────────────
    #[nwg_control(parent: window, flags: "VISIBLE")]
    sidebar: nwg::Frame,

    #[nwg_control(parent: sidebar, text: "TOOLS")]
    lbl_tools: nwg::Label,

    #[nwg_control(parent: sidebar, text: "View HTML")]
    #[nwg_events(OnButtonClick:[HlrApp::view_html])]
    btn_view_html: nwg::Button,

    #[nwg_control(parent: sidebar, text: "Export Cookies")]
    #[nwg_events(OnButtonClick:[HlrApp::export_cookies])]
    btn_export: nwg::Button,

    #[nwg_control(parent: sidebar, text: "Import Cookies")]
    #[nwg_events(OnButtonClick:[HlrApp::import_cookies])]
    btn_import: nwg::Button,

    #[nwg_control(parent: sidebar, flags: "VISIBLE")]
    sep_line: nwg::Frame,

    #[nwg_control(parent: sidebar, text: "Extract Data")]
    #[nwg_events(OnButtonClick:[HlrApp::extract_data])]
    btn_extract_data: nwg::Button,

    // ── File dialogs ──────────────────────────────────────────────────
    #[nwg_resource(
        title:   "Open Cookie File",
        action:  nwg::FileDialogAction::Open,
        filters: "JSON(*.json)"
    )]
    open_dlg: nwg::FileDialog,

    #[nwg_resource(
        title:   "Save Cookie File",
        action:  nwg::FileDialogAction::Save,
        filters: "JSON(*.json)"
    )]
    save_dlg: nwg::FileDialog,
}

impl HlrApp {

    // ── One-time setup & Dynamic DPI Scaling ──────────────────────────
    fn setup(&self) {
        let root_u = hwnd_usize(&self.window.handle);
        let addr_u = hwnd_usize(&self.addr_bar.handle);

        webview::ADDR_U.with(|h| *h.borrow_mut() = addr_u);
        webview::ROOT_U.with(|h| *h.borrow_mut() = root_u);

        // 1. Fetch Window DPI and calculate scaling multiplier safely
        let dpi = unsafe { GetDpiForWindow(webview::u2h(root_u)) };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };

        // 2. Generate crisp, dynamically scaled fonts
        let mut normal_font = nwg::Font::default();
        nwg::Font::builder().family("Segoe UI").size((16.0 * scale) as u32).build(&mut normal_font).unwrap();

        let mut bold_font = nwg::Font::default();
        nwg::Font::builder().family("Segoe UI").size((16.0 * scale) as u32).weight(700).build(&mut bold_font).unwrap();

        let mut icon_font = nwg::Font::default();
        nwg::Font::builder().family("Segoe MDL2 Assets").size((15.0 * scale) as u32).build(&mut icon_font).unwrap();

        // 3. Apply fonts to UI elements
        self.addr_bar.set_font(Some(&normal_font));
        self.btn_go.set_font(Some(&normal_font));
        self.lbl_tools.set_font(Some(&bold_font));
        self.btn_view_html.set_font(Some(&normal_font));
        self.btn_export.set_font(Some(&normal_font));
        self.btn_import.set_font(Some(&normal_font));
        self.btn_extract_data.set_font(Some(&normal_font));
        
        self.btn_back.set_font(Some(&icon_font));
        self.btn_forward.set_font(Some(&icon_font));
        self.btn_refresh.set_font(Some(&icon_font));

        // Save fonts to prevent them from dropping out of memory
        DYNAMIC_FONTS.with(|f| {
            let mut vec = f.borrow_mut();
            vec.push(normal_font);
            vec.push(bold_font);
            vec.push(icon_font);
        });

        // Cache all Window Handles for the layout engine
        UI_HWNDS.with(|h| {
            *h.borrow_mut() = Some(LayoutHwnds {
                window: root_u,
                navbar: hwnd_usize(&self.navbar.handle),
                btn_back: hwnd_usize(&self.btn_back.handle),
                btn_forward: hwnd_usize(&self.btn_forward.handle),
                btn_refresh: hwnd_usize(&self.btn_refresh.handle),
                addr_bar: addr_u,
                btn_go: hwnd_usize(&self.btn_go.handle),
                sidebar: hwnd_usize(&self.sidebar.handle),
                lbl_tools: hwnd_usize(&self.lbl_tools.handle),
                btn_view_html: hwnd_usize(&self.btn_view_html.handle),
                btn_export: hwnd_usize(&self.btn_export.handle),
                btn_import: hwnd_usize(&self.btn_import.handle),
                sep_line: hwnd_usize(&self.sep_line.handle),
                btn_extract_data: hwnd_usize(&self.btn_extract_data.handle),
            })
        });

        // ── Enter key in address bar ──────────────────────────────────
        let enter_h = nwg::bind_raw_event_handler(
            &self.addr_bar.handle,
            0xDEAD_0001,
            move |_, msg, wp, _| {
                if msg == 0x0100 /* WM_KEYDOWN */ && wp == 0x0D /* VK_RETURN */ {
                    let raw = unsafe { webview::raw_get_text(addr_u) };
                    let url = webview::normalise_url(&raw);
                    webview::WV.with(|wv| {
                        if let Some(wv) = wv.borrow().as_ref() {
                            let _ = unsafe { wv.Navigate(windows::core::PCWSTR(webview::wide(&url).as_ptr())) };
                        }
                    });
                    return Some(0);
                }
                None
            },
        ).expect("bind Enter handler failed");
        ENTER_HANDLER.with(|h| *h.borrow_mut() = Some(enter_h));

        // ── WM_SIZE raw handler ───────────────────────────────────────
        let resize_h = nwg::bind_raw_event_handler(
            &self.window.handle,
            0xDEAD_0002,
            move |_, msg, _, lp| {
                if msg == 0x0005 /* WM_SIZE */ {
                    let cw_total = (lp & 0xFFFF) as i32;
                    let ch_total = ((lp >> 16) & 0xFFFF) as i32;
                    unsafe { apply_layout(cw_total, ch_total); }
                }
                None
            },
        ).expect("bind WM_SIZE handler failed");
        RESIZE_HANDLER.with(|h| *h.borrow_mut() = Some(resize_h));

        // ── Launch WebView2 & Trigger Initial Scaled Layout ───────────
        unsafe { webview::init_webview(root_u, 0, 0, 100, 100); }
        let rc = unsafe { webview::client_rect(webview::u2h(root_u)) };
        unsafe { apply_layout(rc.right, rc.bottom); }
    }

    // ── Window events ─────────────────────────────────────────────────
    fn on_close(&self) { nwg::stop_thread_dispatch(); }

    // ── Navigation ────────────────────────────────────────────────────
    fn nav_back(&self) {
        webview::WV.with(|wv| {
            if let Some(wv) = wv.borrow().as_ref() { unsafe {
                let mut can = BOOL(0);
                let _ = wv.CanGoBack(&mut can);
                if can.as_bool() { let _ = wv.GoBack(); }
            }}
        });
    }

    fn nav_forward(&self) {
        webview::WV.with(|wv| {
            if let Some(wv) = wv.borrow().as_ref() { unsafe {
                let mut can = BOOL(0);
                let _ = wv.CanGoForward(&mut can);
                if can.as_bool() { let _ = wv.GoForward(); }
            }}
        });
    }

    fn nav_refresh(&self) {
        webview::WV.with(|wv| {
            if let Some(wv) = wv.borrow().as_ref() {
                unsafe { let _ = wv.Reload(); }
            }
        });
    }

    fn nav_go(&self) {
        let url = webview::normalise_url(&self.addr_bar.text());
        webview::WV.with(|wv| {
            if let Some(wv) = wv.borrow().as_ref() { unsafe {
                let _ = wv.Navigate(windows::core::PCWSTR(webview::wide(&url).as_ptr()));
            }}
        });
    }

    // ── Sidebar actions ───────────────────────────────────────────────
    fn view_html(&self) {
        if !webview::WV.with(|w| w.borrow().is_some()) {
            nwg::modal_info_message(&self.window, "Not ready", "WebView2 is still initialising."); return;
        }
        webview::exec_view_html(webview::ROOT_U.with(|r| *r.borrow()));
    }

    fn export_cookies(&self) {
        if !webview::WV.with(|w| w.borrow().is_some()) {
            nwg::modal_info_message(&self.window, "Not ready", "WebView2 is still initialising."); return;
        }
        if self.save_dlg.run(Some(&self.window)) {
            if let Ok(p) = self.save_dlg.get_selected_item() {
                let raw  = p.to_string_lossy().into_owned();
                let path = if raw.ends_with(".json") { raw } else { raw + ".json" };
                webview::do_export(webview::ROOT_U.with(|r| *r.borrow()), path);
            }
        }
    }

    fn extract_data(&self) {
        if !webview::WV.with(|w| w.borrow().is_some()) {
            nwg::modal_info_message(&self.window, "Not ready", "WebView2 is still initialising."); return;
        }
        webview::exec_extract_data(webview::ROOT_U.with(|r| *r.borrow()));
    }

    fn import_cookies(&self) {
        if !webview::WV.with(|w| w.borrow().is_some()) {
            nwg::modal_info_message(&self.window, "Not ready", "WebView2 is still initialising."); return;
        }
        if self.open_dlg.run(Some(&self.window)) {
            if let Ok(p) = self.open_dlg.get_selected_item() {
                webview::do_import(webview::ROOT_U.with(|r| *r.borrow()), p.to_string_lossy().into_owned());
            }
        }
    }
}

// ── Dynamic DPI Scaled Layout Engine ──────────────────────────────────────
unsafe fn apply_layout(total_w: i32, total_h: i32) {
    UI_HWNDS.with(|h| {
        if let Some(h) = h.borrow().as_ref() {
            // Re-fetch scale so dragging to a new monitor dynamically recalculates layout geometry
            let dpi = GetDpiForWindow(webview::u2h(h.window));
            let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };

            // Dynamically scale base dimensions
            let sidebar_w = (190.0 * scale) as i32;
            let nav_h     = (56.0 * scale)  as i32; // Taller standard navigation bar
            let btn_w     = (40.0 * scale)  as i32;
            let btn_h     = (36.0 * scale)  as i32;
            let mg        = (12.0 * scale)  as i32;
            let go_w      = (50.0 * scale)  as i32;

            let cw = (total_w - sidebar_w).max(400); // Content area width
            let ch = (total_h - nav_h).max(0);       // Content area height
            
            // ── Navbar area ──────────────────────────────────────────
            setwpos(h.navbar, 0, 0, cw, nav_h);
            let by = (nav_h - btn_h) / 2; // Y-center for nav buttons

            setwpos(h.btn_back, mg, by, btn_w, btn_h);
            setwpos(h.btn_forward, mg + btn_w + mg, by, btn_w, btn_h);
            setwpos(h.btn_refresh, mg + 2*(btn_w + mg), by, btn_w, btn_h);

            let addr_x = mg + 3 * (btn_w + mg) + mg;
            let aw = (cw - addr_x - go_w - mg * 2).max(100);

            setwpos(h.addr_bar, addr_x, by, aw, btn_h);
            setwpos(h.btn_go, addr_x + aw + mg, by, go_w, btn_h);

            // ── Sidebar area ─────────────────────────────────────────
            setwpos(h.sidebar, cw, 0, sidebar_w, total_h);

            let sb_mg = (16.0 * scale) as i32; // Horizontal padding in sidebar
            let sb_inner_w = sidebar_w - sb_mg * 2;
            let sb_btn_h = (36.0 * scale) as i32;
            let mut sy = (16.0 * scale) as i32; // Vertical cursor

            setwpos(h.lbl_tools, sb_mg, sy, sb_inner_w, (24.0 * scale) as i32);
            sy += (36.0 * scale) as i32;

            setwpos(h.btn_view_html, sb_mg, sy, sb_inner_w, sb_btn_h);
            sy += sb_btn_h + mg;

            setwpos(h.btn_export, sb_mg, sy, sb_inner_w, sb_btn_h);
            sy += sb_btn_h + mg;

            setwpos(h.btn_import, sb_mg, sy, sb_inner_w, sb_btn_h);
            sy += sb_btn_h + (20.0 * scale) as i32;

            setwpos(h.sep_line, sb_mg, sy, sb_inner_w, (2.0 * scale).max(1.0) as i32);
            sy += (20.0 * scale) as i32;

            setwpos(h.btn_extract_data, sb_mg, sy, sb_inner_w, sb_btn_h);

            // ── WebView2 Canvas Resizing ─────────────────────────────
            webview::resize_canvas(0, nav_h, cw, ch);
        }
    });
}

#[inline]
unsafe fn setwpos(u: usize, x: i32, y: i32, w: i32, h: i32) {
    if u == 0 { return; }
    let _ = SetWindowPos(webview::u2h(u), None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
}

// ── Utility ───────────────────────────────────────────────────────────────
fn hwnd_usize(handle: &nwg::ControlHandle) -> usize {
    handle.hwnd().map(|p| p as usize).unwrap_or(0)
}

// ═══════════════════════════════════════════════════════════════════════════
//  Entry point
// ═══════════════════════════════════════════════════════════════════════════
fn main() {
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap(); }

    nwg::init().expect("nwg::init failed");
    nwg::Font::set_global_family("Segoe UI").expect("set_global_family failed");

    let app = {
        use nwg::NativeUi;
        HlrApp::build_ui(Default::default()).expect("Failed to build UI")
    };
    app.setup();
    app.window.set_visible(true);
    nwg::dispatch_thread_events();

    unsafe { CoUninitialize(); }
}