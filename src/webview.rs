// ── All WebView2 / raw-Win32 code lives here so the windows::* globs ──────
// ── don't clash with the NWG derive macro in main.rs.                ──────

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::null_mut;

use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Com::*, LibraryLoader::GetModuleHandleW, WinRT::EventRegistrationToken},
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
};
use webview2_com::{
    CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler,
    ExecuteScriptCompletedHandler,
    GetCookiesCompletedHandler,
    Microsoft::Web::WebView2::Win32::*,
    NavigationCompletedEventHandler,
    NavigationStartingEventHandler,
};

use crate::cookies;

pub const HOME_URL: &str = "https://hlr.simetris.net";

// ── Thread-local state ────────────────────────────────────────────────────
thread_local! {
    pub static WV:     RefCell<Option<ICoreWebView2>>            = RefCell::new(None);
    pub static CTRL:   RefCell<Option<ICoreWebView2Controller>>  = RefCell::new(None);
    static ENV:        RefCell<Option<ICoreWebView2Environment>> = RefCell::new(None);
    static CANVAS_U:   RefCell<usize>                            = RefCell::new(0);
    pub static ADDR_U: RefCell<usize>                            = RefCell::new(0);
    pub static ROOT_U: RefCell<usize>                            = RefCell::new(0);
}

// ── Helpers ───────────────────────────────────────────────────────────────
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub unsafe fn read_pwstr(p: PWSTR) -> String {
    if p.0.is_null() { return String::new(); }
    let mut n = 0usize;
    while *p.0.add(n) != 0 { n += 1; }
    let s = String::from_utf16_lossy(std::slice::from_raw_parts(p.0, n));
    CoTaskMemFree(Some(p.0 as *mut c_void));
    s
}

pub fn u2h(v: usize) -> HWND { HWND(v as *mut c_void) }

pub unsafe fn client_rect(hwnd: HWND) -> RECT {
    let mut r = RECT::default();
    let _ = GetClientRect(hwnd, &mut r);
    r
}

pub unsafe fn raw_set_text(u: usize, text: &str) {
    if u != 0 {
        let _ = SetWindowTextW(u2h(u), PCWSTR(wide(text).as_ptr()));
    }
}

pub unsafe fn raw_get_text(u: usize) -> String {
    if u == 0 { return String::new(); }
    let hwnd = u2h(u);
    let n = GetWindowTextLengthW(hwnd) as usize;
    if n == 0 { return String::new(); }
    let mut buf = vec![0u16; n + 1];
    GetWindowTextW(hwnd, &mut buf);
    String::from_utf16_lossy(&buf[..n])
}

pub unsafe fn mbox_u(u: usize, title: &str, body: &str, flags: MESSAGEBOX_STYLE) {
    let _ = MessageBoxW(
        u2h(u),
        PCWSTR(wide(body).as_ptr()),
        PCWSTR(wide(title).as_ptr()),
        flags,
    );
}

pub fn normalise_url(raw: &str) -> String {
    if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.to_string()
    } else {
        format!("https://{raw}")
    }
}

unsafe fn dpi_for_hwnd(hwnd: HWND) -> u32 {
    let d = GetDpiForWindow(hwnd);
    if d == 0 { 96 } else { d }
}

// ═══════════════════════════════════════════════════════════════════════════
//  Canvas child window — host for the main WebView2
// ═══════════════════════════════════════════════════════════════════════════
unsafe extern "system" fn canvas_proc(
    hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe fn create_canvas(parent: HWND, x: i32, y: i32, w: i32, h: i32) -> HWND {
    let inst = HINSTANCE(GetModuleHandleW(None).unwrap().0);
    let cls  = wide("HlrCanvas");
    let _ = RegisterClassExW(&WNDCLASSEXW {
        cbSize:        std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc:   Some(canvas_proc),
        hInstance:     inst,
        hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
        lpszClassName: PCWSTR(cls.as_ptr()),
        ..Default::default()
    });
    CreateWindowExW(
        WINDOW_EX_STYLE(0),
        PCWSTR(cls.as_ptr()),
        w!(""),
        WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN,
        x, y, w.max(1), h.max(1),
        parent, HMENU(null_mut()), inst, None,
    ).expect("CreateWindowExW for canvas failed")
}

// ═══════════════════════════════════════════════════════════════════════════
//  WebView2 init (main browser)
// ═══════════════════════════════════════════════════════════════════════════
pub unsafe fn init_webview(root_u: usize, x: i32, y: i32, w: i32, h: i32) {
    let canvas   = create_canvas(u2h(root_u), x, y, w, h);
    let canvas_u = canvas.0 as usize;
    CANVAS_U.with(|c| *c.borrow_mut() = canvas_u);

    CreateCoreWebView2EnvironmentWithOptions(
        PCWSTR::null(), PCWSTR::null(), None,
        &CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
            move |_, env| {
                let env = match env { Some(e) => e, None => return Ok(()) };
                // ── Store env for reuse by HTML viewer popups ──────────
                ENV.with(|s| *s.borrow_mut() = Some(env.clone()));

                env.CreateCoreWebView2Controller(
                    u2h(canvas_u),
                    &CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                        move |_, ctrl| {
                            let ctrl = match ctrl { Some(c) => c, None => return Ok(()) };
                            let wv   = ctrl.CoreWebView2()?;

                            let rc = client_rect(u2h(canvas_u));
                            ctrl.SetBounds(RECT {
                                left: 0, top: 0,
                                right: rc.right.max(1), bottom: rc.bottom.max(1),
                            })?;

                            if let Ok(ctrl3) = ctrl.cast::<ICoreWebView2Controller3>() {
                                let dpi   = dpi_for_hwnd(u2h(canvas_u));
                                let scale = dpi as f64 / 96.0;
                                let _ = ctrl3.SetRasterizationScale(scale);
                                let _ = ctrl3.SetShouldDetectMonitorScaleChanges(TRUE);
                                let _ = ctrl3.SetBoundsMode(
                                    COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS,
                                );
                            }

                            if let Ok(s) = wv.Settings() {
                                let _ = s.SetIsStatusBarEnabled(TRUE);
                                let _ = s.SetAreDevToolsEnabled(TRUE);
                                let _ = s.SetIsZoomControlEnabled(TRUE);
                            }

                            // ── Set the default zoom level to 90% (0.9) ──
                            let _ = ctrl.SetZoomFactor(0.9);

                            let _ = wv.add_NavigationStarting(
                                &NavigationStartingEventHandler::create(Box::new(
                                    move |_, args| {
                                        if let Some(a) = args {
                                            let mut p = PWSTR(null_mut());
                                            if a.Uri(&mut p).is_ok() {
                                                let u = ADDR_U.with(|h| *h.borrow());
                                                raw_set_text(u, &read_pwstr(p));
                                            }
                                        }
                                        Ok(())
                                    },
                                )),
                                null_mut::<EventRegistrationToken>(),
                            );

                            let wvc = wv.clone();
                            let _ = wv.add_NavigationCompleted(
                                &NavigationCompletedEventHandler::create(Box::new(
                                    move |_, _| {
                                        let mut p = PWSTR(null_mut());
                                        if wvc.Source(&mut p).is_ok() {
                                            let u = ADDR_U.with(|h| *h.borrow());
                                            raw_set_text(u, &read_pwstr(p));
                                        }
                                        Ok(())
                                    },
                                )),
                                null_mut::<EventRegistrationToken>(),
                            );

                            wv.Navigate(PCWSTR(wide(HOME_URL).as_ptr()))?;
                            WV.with(  |w| *w.borrow_mut() = Some(wv));
                            CTRL.with(|c| *c.borrow_mut() = Some(ctrl));
                            Ok(())
                        },
                    )),
                )?;
                Ok(())
            },
        )),
    )
    .expect("WebView2 Runtime not found — install from https://aka.ms/webview2");
}

// ── Resize canvas + WebView2 bounds ───────────────────────────────────────
pub fn resize_canvas(x: i32, y: i32, w: i32, h: i32) {
    let canvas_u = CANVAS_U.with(|c| *c.borrow());
    if canvas_u == 0 { return; }
    let (w, h) = (w.max(1), h.max(1));
    unsafe {
        let _ = SetWindowPos(u2h(canvas_u), None, x, y, w, h,
            SWP_NOZORDER | SWP_NOACTIVATE);
    }
    CTRL.with(|c| {
        let b = c.borrow();
        if let Some(ctrl) = b.as_ref() {
            let _ = unsafe {
                ctrl.SetBounds(RECT { left: 0, top: 0, right: w, bottom: h })
            };
        }
    });
}

// ── View HTML  ────────────────────────────────────────────────────────────
pub fn exec_view_html(root_u: usize) {
    let url = WV.with(|wv| {
        let b = wv.borrow();
        b.as_ref().and_then(|wv| unsafe {
            let mut p = PWSTR(null_mut());
            if wv.Source(&mut p).is_ok() { Some(read_pwstr(p)) } else { None }
        })
    });
    let url = match url {
        Some(u) if !u.is_empty() => u,
        _ => return,
    };
    let view_src_url = format!("view-source:{url}");
    unsafe { open_source_popup(u2h(root_u), view_src_url); }
}

// ── Extract Data — singleton spreadsheet table ───────────────────────────
thread_local! {
    static TABLE_WV:   RefCell<Option<ICoreWebView2>>           = RefCell::new(None);
    static TABLE_CTRL: RefCell<Option<ICoreWebView2Controller>> = RefCell::new(None);
    static TABLE_HWND: RefCell<usize>                           = RefCell::new(0);
}

unsafe extern "system" fn table_proc(
    hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM,
) -> LRESULT {
    if msg == WM_SIZE {
        let w = (lp.0 & 0xFFFF) as i32;
        let h = ((lp.0 >> 16) & 0xFFFF) as i32;
        TABLE_CTRL.with(|c| {
            let b = c.borrow();
            if let Some(ctrl) = b.as_ref() {
                let _ = ctrl.SetBounds(RECT {
                    left: 0, top: 0,
                    right: w.max(1), bottom: h.max(1),
                });
            }
        });
        return LRESULT(0);
    }
    if msg == WM_DESTROY {
        TABLE_WV  .with(|w| *w.borrow_mut() = None);
        TABLE_CTRL.with(|c| *c.borrow_mut() = None);
        TABLE_HWND.with(|h| *h.borrow_mut() = 0);
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

pub fn exec_extract_data(root_u: usize) {
    WV.with(|wv| {
        let b = wv.borrow();
        if let Some(wv) = b.as_ref() {
            let js = r#"(function(){
  var FIELDS =['No PA','Lokalisasi','Diagnosa','Kesimpulan','Anjuran'];
  var container = document.querySelector(
    '#dataUraianExpertiseRad .content_uraian_hasil.selected');
  if (!container)
    return JSON.stringify({error:'Tidak ada data expertise yang terpilih.'});
  var rows = container.querySelectorAll('tr');
  var data = {};
  for (var r of rows) {
    var tds = r.querySelectorAll('td');
    if (tds.length >= 3) {
      var key = tds[0].textContent.trim();
      if (FIELDS.indexOf(key) >= 0)
        data[key] = tds[2].innerText.trim();
    }
  }
  return JSON.stringify(data);
})()"#;
            let _ = unsafe {
                wv.ExecuteScript(
                    PCWSTR(wide(js).as_ptr()),
                    &ExecuteScriptCompletedHandler::create(Box::new(
                        move |result: windows::core::Result<()>, res: String| {
                            if result.is_err() { return Ok(()); }
                            let inner: String = serde_json::from_str(&res).unwrap_or(res);
                            let data: serde_json::Value =
                                serde_json::from_str(&inner).unwrap_or_default();
                            
                            // Removed the inner `unsafe {}` block per compiler warning fix
                            dispatch_to_table(u2h(root_u), data);
                            
                            Ok(())
                        },
                    )),
                )
            };
        }
    });
}

unsafe fn dispatch_to_table(parent: HWND, data: serde_json::Value) {
    if let Some(err) = data.get("error").and_then(|v| v.as_str()) {
        mbox_u(parent.0 as usize, "Extract Data", err, MB_OK | MB_ICONWARNING);
        return;
    }

    let get = |key: &str| -> String {
        data.get(key).and_then(|v| v.as_str()).unwrap_or("-").trim().to_string()
    };
    let no_pa      = get("No PA");
    let lokasi     = get("Lokalisasi");
    let diagnosa   = get("Diagnosa");
    let kesimpulan = get("Kesimpulan");
    let anjuran    = get("Anjuran");

    let row_js = format!(
        "addRow({},{},{},{},{});",
        serde_json::to_string(&no_pa)     .unwrap_or_default(),
        serde_json::to_string(&lokasi)    .unwrap_or_default(),
        serde_json::to_string(&diagnosa)  .unwrap_or_default(),
        serde_json::to_string(&kesimpulan).unwrap_or_default(),
        serde_json::to_string(&anjuran)   .unwrap_or_default(),
    );

    let already_open = TABLE_WV.with(|w| w.borrow().is_some());
    if already_open {
        let hwnd_u = TABLE_HWND.with(|h| *h.borrow());
        if hwnd_u != 0 {
            let _ = SetForegroundWindow(u2h(hwnd_u));
        }
        inject_row(row_js);
        return;
    }

    let inst = HINSTANCE(GetModuleHandleW(None).unwrap().0);
    let cls  = wide("HlrTable");
    let _ = RegisterClassExW(&WNDCLASSEXW {
        cbSize:        std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc:   Some(table_proc),
        hInstance:     inst,
        hbrBackground: HBRUSH(GetStockObject(WHITE_BRUSH).0),
        lpszClassName: PCWSTR(cls.as_ptr()),
        hCursor:       LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        ..Default::default()
    });
    let hwnd = match CreateWindowExW(
        WS_EX_OVERLAPPEDWINDOW,
        PCWSTR(cls.as_ptr()),
        w!("Tabel Hasil Ekstraksi — Expertise PA"),
        WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CLIPCHILDREN,
        CW_USEDEFAULT, CW_USEDEFAULT, 1300, 600,
        parent, HMENU(null_mut()), inst, None,
    ) { Ok(h) => h, Err(_) => return };

    TABLE_HWND.with(|h| *h.borrow_mut() = hwnd.0 as usize);

    let env = match ENV.with(|e| e.borrow().clone()) {
        Some(e) => e,
        None    => return,
    };
    let hwnd_u = hwnd.0 as usize;
    env.CreateCoreWebView2Controller(
        hwnd,
        &CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |_, ctrl| {
                let ctrl = match ctrl { Some(c) => c, None => return Ok(()) };
                let wv   = ctrl.CoreWebView2()?;

                let rc = client_rect(u2h(hwnd_u));
                ctrl.SetBounds(RECT {
                    left: 0, top: 0,
                    right: rc.right.max(1), bottom: rc.bottom.max(1),
                })?;

                if let Ok(ctrl3) = ctrl.cast::<ICoreWebView2Controller3>() {
                    let dpi   = dpi_for_hwnd(u2h(hwnd_u));
                    let scale = dpi as f64 / 96.0;
                    let _ = ctrl3.SetRasterizationScale(scale);
                    let _ = ctrl3.SetShouldDetectMonitorScaleChanges(TRUE);
                    let _ = ctrl3.SetBoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS);
                }

                if let Ok(s) = wv.Settings() {
                    let _ = s.SetAreDefaultContextMenusEnabled(TRUE);
                    let _ = s.SetAreDevToolsEnabled(FALSE);
                    let _ = s.SetIsStatusBarEnabled(FALSE);
                }

                wv.NavigateToString(PCWSTR(wide(TABLE_PAGE).as_ptr()))?;

                let wvc      = wv.clone();
                let rj       = row_js.clone();
                let _ = wv.add_NavigationCompleted(
                    &NavigationCompletedEventHandler::create(Box::new(
                        move |_, _| {
                            let _ = wvc.ExecuteScript(
                                PCWSTR(wide(&rj).as_ptr()),
                                &ExecuteScriptCompletedHandler::create(Box::new(
                                    |_, _| Ok(())
                                )),
                            );
                            Ok(())
                        },
                    )),
                    null_mut::<EventRegistrationToken>(),
                );

                TABLE_WV  .with(|w| *w.borrow_mut() = Some(wv));
                TABLE_CTRL.with(|c| *c.borrow_mut() = Some(ctrl));
                Ok(())
            },
        )),
    ).ok();
}

fn inject_row(row_js: String) {
    TABLE_WV.with(|wv| {
        let b = wv.borrow();
        if let Some(wv) = b.as_ref() {
            let _ = unsafe {
                wv.ExecuteScript(
                    PCWSTR(wide(&row_js).as_ptr()),
                    &ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(()))),
                )
            };
        }
    });
}

// ── Table page (NavigateToString) ─────────────────────────────────────────
// Clean, Excel-style table without badges.
const TABLE_PAGE: &str = r#"<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8">
<style>
*{box-sizing:border-box;margin:0;padding:0}
body{
  font-family:'Segoe UI',Calibri,sans-serif;font-size:13px;
  background:#fff;color:#000;
  display:flex;flex-direction:column;height:100vh;overflow:hidden
}
/* ── Toolbar ── */
#bar{
  display:flex;align-items:center;gap:8px;
  padding:8px 14px;background:#f8f9fa;border-bottom:1px solid #d4d4d4;flex-shrink:0
}
#bar span{color:#333;font-size:13px;flex:1;font-weight:500}
#bar button{
  background:#fff;color:#333;border:1px solid #ccc;border-radius:3px;
  padding:5px 14px;cursor:pointer;font-size:12px;font-weight:500;
  transition:background .15s;white-space:nowrap
}
#bar button:hover{background:#e9ecef}
#bar button.ok{background:#d1e7dd;border-color:#badbcc;color:#0f5132}
#bar button.del{color:#dc3545}
#bar button.del:hover{background:#f8d7da;border-color:#f5c2c7}
/* ── Table wrapper ── */
#wrap{flex:1;overflow:auto}
table{
  border-collapse:collapse;width:100%;
  min-width:900px;
}
thead tr{
  background:#f3f3f3;
  position:sticky;top:0;z-index:10;
}
thead th{
  padding:6px 10px;text-align:left;
  font-size:13px;font-weight:bold;
  border:1px solid #d4d4d4;
  white-space:nowrap;
}
/* Column widths */
th:nth-child(1),td:nth-child(1){width:120px;min-width:100px}
th:nth-child(2),td:nth-child(2){width:150px;min-width:100px}
th:nth-child(3),td:nth-child(3){width:250px;min-width:160px}
th:nth-child(4),td:nth-child(4){min-width:260px}
th:nth-child(5),td:nth-child(5){width:150px;min-width:100px}
th:nth-child(6),td:nth-child(6){width:38px;min-width:38px;text-align:center}
td{
  padding:6px 10px;
  border:1px solid #d4d4d4;
  vertical-align:top;
  word-break:break-word;
  white-space:pre-wrap; /* Preserves newlines like Excel */
}
td:last-child{text-align:center}
.del-btn{
  background:none;border:none;cursor:pointer;
  color:#999;font-size:16px;padding:2px 6px;
  transition:color .1s;
}
.del-btn:hover{color:#ef4444}
#empty{
  text-align:center;color:#666;padding:60px 20px;
  font-size:14px;font-style:italic
}
</style>
</head>
<body>
<div id="bar">
  <span id="counter">0 data</span>
  <button onclick="copyToExcel()">📋 Copy to Excel</button>
  <button onclick="clearAll()" class="del">🗑 Delete</button>
</div>
<div id="wrap">
<table id="tbl">
  <thead>
    <tr>
      <th>No PA</th>
      <th>Lokalisasi</th>
      <th>Diagnosa</th>
      <th>Kesimpulan</th>
      <th>Anjuran</th>
      <th></th>
    </tr>
  </thead>
  <tbody id="tbody">
    <tr id="empty"><td colspan="6">
      Belum ada data. Klik <strong>Extract Data</strong> di sidebar untuk menambahkan.
    </td></tr>
  </tbody>
</table>
</div>
<script>
let rows =[];

function esc(s) {
  return String(s)
    .replace(/&/g,'&amp;').replace(/</g,'&lt;')
    .replace(/>/g,'&gt;').replace(/"/g,'&quot;');
}

function render() {
  const tb = document.getElementById('tbody');
  if (!rows.length) {
    tb.innerHTML = '<tr id="empty"><td colspan="6">' +
      'Belum ada data. Klik <strong>Extract Data</strong> di sidebar untuk menambahkan.' +
      '</td></tr>';
    document.getElementById('counter').textContent = '0 data';
    return;
  }
  document.getElementById('counter').textContent = rows.length + ' data';
  tb.innerHTML = rows.map((r, i) => `
    <tr>
      <td>${esc(r[0])}</td>
      <td>${esc(r[1])}</td>
      <td>${esc(r[2])}</td>
      <td>${esc(r[3])}</td>
      <td>${esc(r[4])}</td>
      <td><button class="del-btn" onclick="deleteRow(${i})" title="Hapus baris ini">✕</button></td>
    </tr>`).join('');
}

function addRow(noPa, lokasi, diagnosa, kesimpulan, anjuran) {
  if (rows.some(r => r[0] === noPa)) {
    if (!confirm('No PA "' + noPa + '" sudah ada di tabel.\nTambahkan lagi?')) return;
  }
  rows.push([noPa, lokasi, diagnosa, kesimpulan, anjuran]);
  render();
  document.getElementById('wrap').scrollTop = 999999;
}

function deleteRow(i) {
  rows.splice(i, 1);
  render();
}

function clearAll() {
  if (!rows.length) return;
  if (confirm('Hapus semua ' + rows.length + ' data?')) { rows =[]; render(); }
}

function copyToExcel() {
  if (!rows.length) return;
  
  function escapeForExcel(str) {
    if (str == null) return '';
    let s = String(str).trim();
    if (s.includes('\n') || s.includes('\r') || s.includes('\t') || s.includes('"')) {
      return '"' + s.replace(/"/g, '""') + '"';
    }
    return s;
  }

  // Map rows to strictly[Lokalisasi, Diagnosa, Combined_Kesimpulan]
  const body = rows.map(r => {
    const lokasi = r[1];
    const diagnosa = r[2];
    
    let kesimpulan = r[3] ? r[3].trim() : '';
    const anjuran = r[4] ? r[4].trim() : '';

    // Ignore if Anjuran is empty or just a dash (default extracted value)
    if (anjuran !== '' && anjuran !== '-') {
      if (kesimpulan !== '' && kesimpulan !== '-') {
        kesimpulan += '\n\nAnjuran: ' + anjuran;
      } else {
        kesimpulan = 'Anjuran: ' + anjuran; // If kesimpulan was empty
      }
    }

    return [lokasi, diagnosa, kesimpulan].map(escapeForExcel).join('\t');
  }).join('\n');

  // Skip the header, only use the body
  const textToCopy = body;

  const ta = document.createElement('textarea');
  ta.style.position = 'fixed';
  ta.style.opacity = '0';
  ta.value = textToCopy;
  document.body.appendChild(ta);
  ta.focus();
  ta.select();
  
  try {
    document.execCommand('copy');
    const b = document.querySelector('#bar button');
    b.textContent = '✓ Copied!';
    b.classList.add('ok');
    setTimeout(() => { b.textContent = '📋 Copy to Excel'; b.classList.remove('ok'); }, 2000);
  } catch (err) {
    alert('Gagal menyalin data.');
  }
  
  document.body.removeChild(ta);
}
</script>
</body>
</html>"#;

// ── Source viewer popup ───────────────────────────────────────────────────
unsafe extern "system" fn viewer_proc(
    hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM,
) -> LRESULT {
    match msg {
        m if m == WM_SIZE => {
            let w = (lp.0 & 0xFFFF) as i32;
            let h = ((lp.0 >> 16) & 0xFFFF) as i32;
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
            if ptr != 0 {
                let ctrl = &*(ptr as *const ICoreWebView2Controller);
                let _ = ctrl.SetBounds(RECT {
                    left: 0, top: 0,
                    right: w.max(1), bottom: h.max(1),
                });
            }
            LRESULT(0)
        }
        m if m == WM_DESTROY => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
            if ptr != 0 {
                drop(Box::from_raw(ptr as *mut ICoreWebView2Controller));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn open_source_popup(parent: HWND, url: String) {
    let inst = HINSTANCE(GetModuleHandleW(None).unwrap().0);
    let cls  = wide("HlrViewer");
    let _ = RegisterClassExW(&WNDCLASSEXW {
        cbSize:        std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc:   Some(viewer_proc),
        hInstance:     inst,
        hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
        lpszClassName: PCWSTR(cls.as_ptr()),
        hCursor:       LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        ..Default::default()
    });
    let title = wide(&format!("Source — {url}"));
    let hwnd  = match CreateWindowExW(
        WS_EX_OVERLAPPEDWINDOW,
        PCWSTR(cls.as_ptr()),
        PCWSTR(title.as_ptr()),
        WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CLIPCHILDREN,
        CW_USEDEFAULT, CW_USEDEFAULT, 1100, 820,
        parent, HMENU(null_mut()), inst, None,
    ) { Ok(h) => h, Err(_) => return };

    let env = match ENV.with(|e| e.borrow().clone()) {
        Some(e) => e,
        None    => return,
    };
    let hwnd_u = hwnd.0 as usize;
    env.CreateCoreWebView2Controller(
        hwnd,
        &CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |_, ctrl| {
                let ctrl = match ctrl { Some(c) => c, None => return Ok(()) };
                let wv   = ctrl.CoreWebView2()?;

                let rc = client_rect(u2h(hwnd_u));
                ctrl.SetBounds(RECT {
                    left: 0, top: 0,
                    right: rc.right.max(1), bottom: rc.bottom.max(1),
                })?;

                if let Ok(ctrl3) = ctrl.cast::<ICoreWebView2Controller3>() {
                    let dpi   = dpi_for_hwnd(u2h(hwnd_u));
                    let scale = dpi as f64 / 96.0;
                    let _ = ctrl3.SetRasterizationScale(scale);
                    let _ = ctrl3.SetShouldDetectMonitorScaleChanges(TRUE);
                    let _ = ctrl3.SetBoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS);
                }

                if let Ok(s) = wv.Settings() {
                    let _ = s.SetAreDevToolsEnabled(TRUE);
                    let _ = s.SetIsStatusBarEnabled(FALSE);
                    let _ = s.SetAreDefaultContextMenusEnabled(TRUE);
                }

                wv.Navigate(PCWSTR(wide(&url).as_ptr()))?;

                let ctrl_box = Box::new(ctrl);
                let ptr      = Box::into_raw(ctrl_box) as isize;
                SetWindowLongPtrW(u2h(hwnd_u), GWLP_USERDATA, ptr);
                Ok(())
            },
        )),
    ).ok();
}

// ═══════════════════════════════════════════════════════════════════════════
//  Cookie export / import
// ═══════════════════════════════════════════════════════════════════════════
pub fn do_export(root_u: usize, path: String) {
    WV.with(|wv| {
        let borrow = wv.borrow();
        if let Some(wv) = borrow.as_ref() {
            let wv2: ICoreWebView2_2 = match wv.cast() {
                Ok(v)  => v,
                Err(e) => { unsafe { mbox_u(root_u, "Error", &e.to_string(), MB_OK | MB_ICONERROR) }; return; }
            };
            let mgr = match unsafe { wv2.CookieManager() } {
                Ok(m)  => m,
                Err(e) => { unsafe { mbox_u(root_u, "Error", &e.to_string(), MB_OK | MB_ICONERROR) }; return; }
            };
            let _ = unsafe {
                mgr.GetCookies(
                    PCWSTR(wide(HOME_URL).as_ptr()),
                    &GetCookiesCompletedHandler::create(Box::new(move |_, list| {
                        let mut jar: Vec<cookies::CookieData> = Vec::new();
                        if let Some(list) = list {
                            let mut count = 0u32;
                            let _ = list.Count(&mut count);
                            for i in 0..count {
                                if let Ok(c) = list.GetValueAtIndex(i) {
                                    let mut np = PWSTR(null_mut()); let _ = c.Name(&mut np);
                                    let mut vp = PWSTR(null_mut()); let _ = c.Value(&mut vp);
                                    let mut dp = PWSTR(null_mut()); let _ = c.Domain(&mut dp);
                                    let mut pp = PWSTR(null_mut()); let _ = c.Path(&mut pp);
                                    let mut exp = -1.0f64;          let _ = c.Expires(&mut exp);
                                    let mut sb = BOOL(0);           let _ = c.IsSecure(&mut sb);
                                    let mut hb = BOOL(0);           let _ = c.IsHttpOnly(&mut hb);
                                    let mut ss = COREWEBVIEW2_COOKIE_SAME_SITE_KIND_NONE;
                                    let _ = c.SameSite(&mut ss);
                                    jar.push(cookies::CookieData {
                                        name:      read_pwstr(np),
                                        value:     read_pwstr(vp),
                                        domain:    read_pwstr(dp),
                                        path:      read_pwstr(pp),
                                        expires:   if exp < 0.0 { None } else { Some(exp) },
                                        secure:    sb.as_bool(),
                                        http_only: hb.as_bool(),
                                        same_site: match ss {
                                            COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX    => "Lax",
                                            COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT => "Strict",
                                            _ => "None",
                                        }.to_string(),
                                    });
                                }
                            }
                        }
                        match cookies::save(&path, &jar) {
                            Ok(()) => mbox_u(root_u, "Exported",
                                &format!("Saved {} cookie(s) to:\n{path}", jar.len()),
                                MB_OK | MB_ICONINFORMATION),
                            Err(e) => mbox_u(root_u, "Export failed", &e, MB_OK | MB_ICONERROR),
                        }
                        Ok(())
                    })),
                )
            };
        }
    });
}

pub fn do_import(root_u: usize, path: String) {
    let jar = match cookies::load(&path) {
        Ok(j)  => j,
        Err(e) => { unsafe { mbox_u(root_u, "Import failed", &e, MB_OK | MB_ICONERROR) }; return; }
    };
    WV.with(|wv| {
        let borrow = wv.borrow();
        if let Some(wv) = borrow.as_ref() {
            let wv2: ICoreWebView2_2 = match wv.cast() {
                Ok(v)  => v,
                Err(e) => { unsafe { mbox_u(root_u, "Error", &e.to_string(), MB_OK | MB_ICONERROR) }; return; }
            };
            let mgr = match unsafe { wv2.CookieManager() } {
                Ok(m)  => m,
                Err(e) => { unsafe { mbox_u(root_u, "Error", &e.to_string(), MB_OK | MB_ICONERROR) }; return; }
            };
            let mut added = 0usize;
            for cd in &jar {
                unsafe {
                    if let Ok(cookie) = mgr.CreateCookie(
                        PCWSTR(wide(&cd.name)  .as_ptr()),
                        PCWSTR(wide(&cd.value) .as_ptr()),
                        PCWSTR(wide(&cd.domain).as_ptr()),
                        PCWSTR(wide(&cd.path)  .as_ptr()),
                    ) {
                        if let Some(e) = cd.expires { let _ = cookie.SetExpires(e); }
                        let _ = cookie.SetIsSecure  (BOOL(cd.secure    as i32));
                        let _ = cookie.SetIsHttpOnly(BOOL(cd.http_only as i32));
                        let _ = cookie.SetSameSite(match cd.same_site.as_str() {
                            "Lax"    => COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX,
                            "Strict" => COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT,
                            _        => COREWEBVIEW2_COOKIE_SAME_SITE_KIND_NONE,
                        });
                        if mgr.AddOrUpdateCookie(&cookie).is_ok() { added += 1; }
                    }
                }
            }
            unsafe {
                mbox_u(root_u, "Imported",
                    &format!("Imported {added}/{} cookie(s) from:\n{path}", jar.len()),
                    MB_OK | MB_ICONINFORMATION);
            }
        }
    });
}