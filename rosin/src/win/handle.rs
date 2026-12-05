use std::{any::Any, num::NonZeroIsize, sync::Arc, time::Duration};

use raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle as RWHWindowHandle};
use windows::Win32::{
    Foundation::{GlobalFree, HGLOBAL},
    System::{
        LibraryLoader::GetModuleHandleW,
        Memory::{GlobalLock, GlobalUnlock},
    },
    UI::{Shell::Common::COMDLG_FILTERSPEC, WindowsAndMessaging::PostMessageW},
};

use crate::{
    kurbo::{Point, Size},
    platform::view::{RosinView, ThreadLockedView},
    prelude::*,
    win::view::f64_to_i32,
};

pub(crate) struct WindowHandle {
    /// TODO make thread safe - force to only be accesable on the main thread
    /// Most likely to some extra struct
    ///  - Do the check internally or use the same MainKey kinda initialization as the macos version?
    pub(in crate::win) view: Arc<ThreadLockedView>,
}

impl Clone for WindowHandle {
    fn clone(&self) -> Self {
        Self { view: self.view.clone() }
    }
}

impl HasWindowHandle for WindowHandle {
    fn window_handle(&self) -> Result<RWHWindowHandle<'_>, HandleError> {
        self.view
            .try_on_thread(|view| {
                let raw_ptr = view.hwnd().0;
                let mut handle = Win32WindowHandle::new(NonZeroIsize::new(raw_ptr as isize).ok_or(HandleError::Unavailable)?);

                let mod_handle = unsafe { GetModuleHandleW(None).map_err(|_| HandleError::Unavailable)? };
                handle.hinstance = NonZeroIsize::new(mod_handle.0 as isize);

                unsafe { Ok(RWHWindowHandle::borrow_raw(RawWindowHandle::Win32(handle))) }
            })
            .expect("RawWindowHandle must be requested from the main thread")
    }
}

impl HasDisplayHandle for WindowHandle {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::windows())
    }
}

impl WindowHandle {
    pub(crate) fn new(view: RosinView) -> WindowHandle {
        Self {
            view: Arc::new(ThreadLockedView::new(view)),
        }
    }

    pub fn set_input_handler(&self, node: Option<NodeId>, handler: Option<Box<dyn InputHandler + Send + Sync>>) {
        let payload = Box::new((node, handler));
        let ptr = Box::into_raw(payload) as isize;
        unsafe {
            self.view.try_on_trust(move |view| {
                let res = PostMessageW(
                    Some(view.hwnd()),
                    crate::win::proc_fn::WM_ROSIN_SET_INPUT,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(ptr),
                );
                if res.is_err() {
                    drop(Box::from_raw(ptr as *mut (Option<NodeId>, Option<Box<dyn InputHandler + Send + Sync>>)));
                }
            });
        }
    }

    pub fn get_logical_size(&self) -> Size {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::HiDpi::GetDpiForWindow;
        use windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow;
        use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

        self.view.block_on_thread(
            // uses the formula `DIPs = pixels / (DPI / USER_DEFAULT_SCREEN_DPI)` but refactored a bit
            |view| {
                let mut rect: RECT = Default::default();

                let desktop_dpi = unsafe { GetDpiForWindow(GetDesktopWindow()) as f64 };

                let view_dpi = unsafe { GetDpiForWindow(view.hwnd()) as f64 };

                let scale_factor = desktop_dpi / view_dpi;

                unsafe {
                    // SAFETY:
                    //  - view.hwnd() is a valid window handle
                    //  - &raw mut is a poitner to a valid RECT position in memory
                    if let Err(err) = GetWindowRect(view.hwnd(), &raw mut rect) {
                        eprintln!("`get_logical_size` {err}: {err:#?}");
                    }
                }

                Size::new((rect.right - rect.left) as f64 * scale_factor, (rect.bottom - rect.top) as f64 * scale_factor)
            },
        )
    }

    pub fn get_physical_size(&self) -> Size {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

        self.view.block_on_thread(|view| {
            let mut rect: RECT = Default::default();

            unsafe {
                // SAFETY:
                //  - view.hwnd() is a valid window handle
                //  - &raw mut is a poitner to a valid RECT position in memory
                if let Err(err) = GetWindowRect(view.hwnd(), &raw mut rect) {
                    eprintln!("`get_logical_size` {err}: {err:#?}");
                }
            }

            Size::new((rect.right - rect.left) as f64, (rect.bottom - rect.top) as f64)
        })
    }

    pub fn get_position(&self) -> Point {
        Point::ZERO
    }

    pub fn get_window_state(&self) -> WindowState {
        WindowState::Normal
    }

    pub fn is_active(&self) -> bool {
        // IsWindowEnabled
        true
    }

    pub fn activate(&self) {
        // EnableWindow (set to false)
    }

    pub fn deactivate(&self) {
        // SetActiveWindow
    }

    pub fn set_menu(&self, _menu: impl Into<Option<MenuDesc>>) {
        /* call DrawMenuBar to redraw the menu bar */
    }

    pub fn show_context_menu(&self, _node: Option<NodeId>, _menu: MenuDesc, _pos: Point) {}

    pub fn create_window<S: Any + Sync + 'static>(&self, desc: &WindowDesc<S>) {
        let inner: Box<dyn Any + Send + Sync> = Box::new(desc.clone());
        let ptr = Box::into_raw(Box::new(inner)) as isize;

        unsafe {
            self.view.try_on_trust(move |view| {
                let res = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(view.hwnd()),
                    crate::win::proc_fn::WM_ROSIN_CREATE_WINDOW,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(ptr),
                );
                if res.is_err() {
                    drop(Box::from_raw(ptr as *mut Box<dyn Any + Send + Sync>));
                }
            });
        }
    }

    pub fn request_close(&self) {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::WM_CLOSE;

        self.view.queue_on_thread(move |view| unsafe {
            let res = PostMessageW(Some(view.hwnd()), WM_CLOSE, WPARAM(0), LPARAM(0));

            #[cfg(debug_assertions)]
            println!("requested close with result {:?}", res);
        })
    }

    pub fn request_exit(&self) {
        use windows::Win32::UI::WindowsAndMessaging::PostQuitMessage;
        self.view.queue_on_thread(move |_| unsafe {
            PostQuitMessage(0);
        })
    }

    pub fn set_max_size(&self, size: Option<impl Into<Size>>) {
        let size = size.map(Into::into);

        self.view.queue_on_thread(move |view| {
            use crate::platform::view::ViewStateSize;

            let Some(view_state) = view.get_view_state() else { return };

            let max_size = match size {
                Some(size) => ViewStateSize {
                    x: f64_to_i32(size.width),
                    y: f64_to_i32(size.height),
                },
                None => ViewStateSize::default_max(),
            };

            unsafe {
                // SAFETY: view_state points to a valid ViewState
                (*view_state.as_ptr()).size_bounds.max = max_size
            }
        })
    }

    pub fn set_min_size(&self, size: Option<impl Into<Size>>) {
        let size = size.map(Into::into);

        self.view.queue_on_thread(move |view| {
            use crate::platform::view::ViewStateSize;

            let Some(view_state) = view.get_view_state() else { return };

            let min_size = match size {
                Some(size) => ViewStateSize {
                    x: f64_to_i32(size.width),
                    y: f64_to_i32(size.height),
                },
                None => ViewStateSize::default_min(),
            };

            unsafe {
                // SAFETY: view_state points to a valid ViewState
                (*view_state.as_ptr()).size_bounds.min = min_size
            }
        })
    }

    pub fn set_position(&self, position: impl Into<Point>) {
        use crate::platform::view::f64_to_i32;
        use windows::Win32::UI::WindowsAndMessaging::{SWP_ASYNCWINDOWPOS, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos};

        let position = position.into();

        unsafe {
            // TEMP SAFETY: read the **WIN32 THREAD SAFETY** comment from `.../rosin/src/win/mod.rs`
            // SAFETY: SWP_ASYNCWINDOWPOS guarantees thread safety
            self.view.try_on_trust(move |view| {
                // SAFETY:
                //  - view.hwnd() is a valid handle
                //  - None is a valid optional handle
                //  - SWP_ASYNCWINDOWPOS, SWP_NOSIZE and SWP_NOZORDER are a valid value when xor'ed
                let _res =
                    SetWindowPos(view.hwnd(), None, f64_to_i32(position.x), f64_to_i32(position.y), 0, 0, SWP_ASYNCWINDOWPOS | SWP_NOSIZE | SWP_NOZORDER);

                #[cfg(debug_assertions)]
                if let Err(err) = _res {
                    eprintln!("`set_size` failed to change the size for `{hwnd:?}` \"{err}\": {err:#?}", hwnd = view.hwnd())
                }
            })
        }
    }

    pub fn set_resizable(&self, resizeable: bool) {
        use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_SIZEBOX};

        unsafe {
            // TEMP SAFETY: read the **WIN32 THREAD SAFETY** comment from `.../rosin/src/win/mod.rs`
            self.view.try_on_trust(move |view| {
                let style = GetWindowLongPtrW(view.hwnd(), GWL_STYLE);

                match resizeable {
                    true => SetWindowLongPtrW(view.hwnd(), GWL_STYLE, style | WS_SIZEBOX.0 as isize),
                    false => SetWindowLongPtrW(view.hwnd(), GWL_STYLE, style & !(WS_SIZEBOX.0 as isize)),
                };
            })
        }
    }

    pub fn set_size(&self, size: impl Into<Size>) {
        use crate::platform::view::f64_to_i32;
        use windows::Win32::UI::WindowsAndMessaging::{SWP_ASYNCWINDOWPOS, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos};

        let size = size.into();

        unsafe {
            // TEMP SAFETY: read the **WIN32 THREAD SAFETY** comment from `.../rosin/src/win/mod.rs`
            // SAFETY: SWP_ASYNCWINDOWPOS guarantees thread safety
            self.view.try_on_trust(move |view| {
                // SAFETY:
                //  - view.hwnd() is a valid handle
                //  - None is a valid optional handle
                //  - SWP_ASYNCWINDOWPOS, SWP_NOMOVE and SWP_NOZORDER are a valid value when xor'ed
                let _res =
                    SetWindowPos(view.hwnd(), None, 0, 0, f64_to_i32(size.width), f64_to_i32(size.height), SWP_ASYNCWINDOWPOS | SWP_NOMOVE | SWP_NOZORDER);

                #[cfg(debug_assertions)]
                if let Err(err) = _res {
                    eprintln!("`set_size` failed to change the size for `{hwnd:?}` \"{err}\": {err:#?}", hwnd = view.hwnd())
                }
            })
        }
    }

    // NOTE: maybe add a `set_position_and_size` method for microptimizations?

    pub fn set_title(&self, title: impl Into<String>) {
        let title = title.into();
        unsafe {
            self.view.queue_on_thread(move |view| {
                let res = windows::Win32::UI::WindowsAndMessaging::SetWindowTextW(view.hwnd(), &windows::core::HSTRING::from(&title));
                #[cfg(debug_assertions)]
                println!("set title {0} with result {1:?}", title, res)
            })
        }
    }

    pub fn minimize(&self) {
        unsafe {
            self.view.try_on_trust(|view| {
                use windows::Win32::UI::WindowsAndMessaging::SW_MINIMIZE;

                // SAFETY: all given values are valid
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindowAsync(view.hwnd(), SW_MINIMIZE);
            });
        }
    }

    pub fn maximize(&self) {
        unsafe {
            self.view.try_on_trust(|view| {
                use windows::Win32::UI::WindowsAndMessaging::SW_MAXIMIZE;

                // SAFETY: all given values are valid
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindowAsync(view.hwnd(), SW_MAXIMIZE);
            });
        }
    }

    pub fn restore(&self) {
        unsafe {
            self.view.try_on_trust(|view| {
                use windows::Win32::UI::WindowsAndMessaging::SW_RESTORE;

                // SAFETY: all given values are valid
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindowAsync(view.hwnd(), SW_RESTORE);
            });
        }
    }

    pub fn set_cursor(&self, cursor: CursorType) {
        use windows::Win32::UI::WindowsAndMessaging::*;

        self.view.queue_on_thread(move |_| {
            unsafe {
                // the none can be replaced later for custom cursors
                let handle_cursor: Option<HCURSOR> = LoadCursorW(
                    None,
                    match cursor {
                        CursorType::Default => IDC_ARROW,

                        CursorType::ContextMenu => IDC_ARROW,
                        CursorType::Help => IDC_HELP,
                        CursorType::Pointer => IDC_HAND,

                        CursorType::Cell => IDC_CROSS,
                        CursorType::Crosshair => IDC_CROSS,
                        CursorType::Text => IDC_IBEAM,
                        CursorType::VerticalText => IDC_IBEAM,

                        CursorType::Alias => IDC_ARROW,
                        CursorType::Copy => IDC_ARROW,
                        CursorType::Move => IDC_SIZEALL,
                        CursorType::NotAllowed => IDC_NO,
                        CursorType::Grab => IDC_HAND,
                        CursorType::Grabbing => IDC_HAND,

                        CursorType::ColResize => IDC_SIZEWE,
                        CursorType::RowResize => IDC_SIZENS,
                        CursorType::NResize => IDC_SIZENS,
                        CursorType::EResize => IDC_SIZEWE,
                        CursorType::SResize => IDC_SIZENS,
                        CursorType::WResize => IDC_SIZEWE,
                        CursorType::NEResize => IDC_SIZENESW,
                        CursorType::NWResize => IDC_SIZENWSE,
                        CursorType::SEResize => IDC_SIZENWSE,
                        CursorType::SWResize => IDC_SIZENESW,
                        CursorType::EWResize => IDC_SIZEWE,
                        CursorType::NSResize => IDC_SIZENS,
                        CursorType::NESWResize => IDC_SIZENESW,
                        CursorType::NWSEResize => IDC_SIZENWSE,

                        CursorType::ZoomIn => IDC_ARROW,
                        CursorType::ZoomOut => IDC_ARROW,
                    },
                )
                .ok();
                super::proc_fn::CURSOR.with(|c| c.set(handle_cursor));

                SetCursor(handle_cursor);
            }
        })
    }

    pub fn hide_cursor(&self) {
        use windows::Win32::UI::WindowsAndMessaging::ShowCursor;

        self.view.queue_on_thread(|_| unsafe {
            ShowCursor(false);
        })
    }

    pub fn unhide_cursor(&self) {
        use windows::Win32::UI::WindowsAndMessaging::ShowCursor;

        self.view.queue_on_thread(|_| unsafe {
            ShowCursor(true);
        })
    }

    pub fn set_clipboard_text(&self, text: &str) {
        use crate::platform::view::utf8_to_utf16;

        use windows::Win32::System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc},
            Ole::CF_UNICODETEXT,
        };

        let utf16 = utf8_to_utf16(text);

        self.view.block_on_thread(move |view| unsafe {
            let res = OpenClipboard(Some(view.hwnd()));
            if res.is_err() {
                return;
            }
            let res = EmptyClipboard();
            if res.is_err(){
                CloseClipboard().ok();
                return;
            }

            let bytes = utf16.len() * 2;

            let Some(mem) = GlobalAlloc(GMEM_MOVEABLE, bytes).ok() else { CloseClipboard().ok(); return; };

            let destination = GlobalLock(mem);

            if !destination.is_null() {
                std::ptr::copy_nonoverlapping(utf16.as_ptr(), destination as *mut u16, utf16.len());
                let _ = GlobalUnlock(mem);

                let res = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(windows::Win32::Foundation::HANDLE(mem.0)));
                if res.is_err() {
                    let _ = GlobalFree(Some(mem));
                }
            }
            else {
                let _ = GlobalFree(Some(mem));
            }

            CloseClipboard().ok();
        })
    }

    pub fn get_clipboard_text(&self) -> Option<String> {
        use windows::Win32::System::{
            DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
            Ole::CF_UNICODETEXT,
        };

        self.view.block_on_thread(move |view| {
            unsafe { OpenClipboard(Some(view.hwnd())).ok()? }

            let Ok(handle) = (unsafe { GetClipboardData(CF_UNICODETEXT.0 as u32) }) else {
                unsafe { CloseClipboard().ok() };
                return None;
            };

            let hglobal = HGLOBAL(handle.0);
            let win32_str = unsafe { GlobalLock(hglobal) } as *const u16;
            if win32_str.is_null() {
                unsafe { CloseClipboard().ok() };
                return None;
            }

            let mut idx = 0;
            while unsafe { *win32_str.add(idx) } != 0 {
                idx += 1;
            }

            let slice = unsafe { std::slice::from_raw_parts(win32_str, idx) };

            let str = String::from_utf16_lossy(slice).replace("\r\n", "\n");

            unsafe {
                let _ = GlobalUnlock(hglobal);
            };

            unsafe { CloseClipboard().ok()? }

            Some(str)
        })
    }

    pub fn open_url(&self, url: &str) {
        use windows::{
            Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_NORMAL},
            core::w,
        };

        use super::view::{utf8_to_utf16, utf16_as_pcwstr};

        let url_utf16 = utf8_to_utf16(url);

        let job: Box<dyn FnOnce() + Send> = Box::new(move || {
            let result = unsafe { ShellExecuteW(None, w!("open"), utf16_as_pcwstr(&url_utf16), None, None, SW_NORMAL) };

            // incase error handling is ever added this link lists all the error codes
            // https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shellexecutew
            match result.0 as usize {
                0..=32 => {
                    let err = unsafe {
                        // SAFETY: The ShellExecuteW function guarantees that
                        //   an error did not occur only if the return code is > 32
                        windows::Win32::Foundation::GetLastError()
                    };
                    eprintln!("`open_url` An error occured! #{code:p} {err:#?}", code = result.0);
                }
                33.. => (),
            }
        });

        let payload = Box::new(job);
        let ptr = Box::into_raw(payload) as isize;
        unsafe {
            self.view.try_on_trust(move |view| {
                let res = PostMessageW(
                    Some(view.hwnd()),
                    crate::win::proc_fn::WM_ROSIN_QUEUE_FN,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(ptr),
                );
                if res.is_err() {
                    drop(Box::from_raw(ptr as *mut Box<dyn FnOnce() + Send>));
                }
            });
        }

        // https://learn.microsoft.com/en-us/windows/win32/winhttp/iwinhttprequest-open
        // https://learn.microsoft.com/en-us/windows/win32/winhttp/winhttprequest
        // https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/Networking/WinHttp/struct.IWinHttpRequest.html
    }

    pub fn open_file_dialog(&self, _node: Option<NodeId>, options: FileDialogOptions) {
        use std::path::*;
        use windows::Win32::System::Com::*;
        use windows::Win32::UI::Shell::*;
        use windows::core::{HSTRING, PCWSTR};

        let options = options.clone();

        self.view.queue_on_thread(move |view| unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).expect("open-file-dialog-opening-failed--rosin/src/win/handle.rs--open_file_dialog()");

            {
                if let Some(title) = &options.title {
                    let _ = dialog.SetTitle(&HSTRING::from(title));
                }

                if let Some(label) = &options.submit_label {
                    let _ = dialog.SetOkButtonLabel(&HSTRING::from(label));
                }

                if let Some(path) = &options.initial_path {
                    let dir: &Path;
                    if path.is_file() {
                        dir = path.parent().unwrap_or(path);
                    } else {
                        dir = path;
                    }

                    let hstringpath = HSTRING::from(dir);

                    if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&hstringpath, None) {
                        let _ = dialog.SetFolder(&item);
                    }
                }

                let mut flags = dialog.GetOptions().unwrap_or_default();
                if options.pick_folders {
                    flags |= FOS_PICKFOLDERS;
                }

                if options.allow_multiple {
                    flags |= FOS_ALLOWMULTISELECT;
                }

                if options.show_hidden {
                    flags |= FOS_FORCESHOWHIDDEN;
                }

                let _ = dialog.SetOptions(flags);

                let mut names: Vec<HSTRING> = Vec::new();
                let mut exts: Vec<HSTRING> = Vec::new();
                if let Some(types) = &options.allowed_types {
                    if !options.pick_folders && !types.iter().any(|filedesc| filedesc.extensions.contains(&"*")) {
                        for filedesc in types {
                            let name = HSTRING::from(filedesc.name);
                            names.push(name);

                            let extensions = filedesc.extensions.iter().map(|ext| format!("*.{ext}")).collect::<Vec<_>>().join(";");
                            exts.push(HSTRING::from(extensions));
                        }
                    }
                }
                let filter = names
                    .iter()
                    .zip(exts.iter())
                    .map(|(name, ext)| COMDLG_FILTERSPEC {
                        pszName: PCWSTR(name.as_ptr()),
                        pszSpec: PCWSTR(ext.as_ptr()),
                    })
                    .collect::<Vec<_>>();

                if !filter.is_empty() {
                    let _ = dialog.SetFileTypes(&filter);
                    let _ = dialog.SetFileTypeIndex(1);
                }

                if dialog.Show(Some(view.hwnd())).is_err() {
                    CoUninitialize();
                    return;
                }

                let items = dialog.GetResults().expect("failed-get-results--rosin/src/win/handle.rs--open_file_dialog()");
                let count = items.GetCount().expect("failed-get-count--rosin/src/win/handle.rs--open_file_dialog()");

                let mut paths: Vec<String> = Vec::new();

                for i in 0..count {
                    let item = items.GetItemAt(i).expect("failed-get-item-at--rosin/src/win/handle.rs--open_file_dialog()");

                    let name = item
                        .GetDisplayName(SIGDN_FILESYSPATH)
                        .expect("failed-get-displayname--rosin/src/win/handle.rs--open_file_dialog()");

                    let path = name.to_string().expect("failed-get-path--rosin/src/win/handle.rs--open_file_dialog()");
                    paths.push(path);
                }
                println!("paths: {:?}", paths);
            }

            CoUninitialize();
        });
    }

    //TODO: use the _node
    pub fn save_file_dialog(&self, _node: Option<NodeId>, options: FileDialogOptions) {
        use std::path::*;
        use windows::Win32::System::Com::*;
        use windows::Win32::UI::Shell::*;
        use windows::core::{HSTRING, PCWSTR};

        let options = options.clone();

        self.view.queue_on_thread(move |view| unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

            let dialog: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL).expect("save-file-dialog-open-failed--rosin/src/win/handle.rs--save_file_dialog()");

            {
                // TODO: shared options handlers?
                if let Some(title) = &options.title {
                    let _ = dialog.SetTitle(&HSTRING::from(title));
                }

                if let Some(label) = &options.submit_label {
                    let _ = dialog.SetOkButtonLabel(&HSTRING::from(label));
                }

                if let Some(name) = &options.initial_name {
                    let _ = dialog.SetFileName(&HSTRING::from(name));
                }

                if let Some(label) = &options.filename_label {
                    let _ = dialog.SetFileNameLabel(&HSTRING::from(label));
                }

                if let Some(path) = &options.initial_path {
                    let dir: &Path;
                    if path.is_file() {
                        dir = path.parent().unwrap_or(path);
                    } else {
                        dir = path;
                    }

                    let hstringpath = HSTRING::from(dir);

                    if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&hstringpath, None) {
                        let _ = dialog.SetFolder(&item);
                    }
                }

                let mut flags = dialog.GetOptions().unwrap_or_default();

                if options.show_hidden {
                    flags |= FOS_FORCESHOWHIDDEN;
                }

                let _ = dialog.SetOptions(flags);

                let mut names: Vec<HSTRING> = Vec::new();
                let mut exts: Vec<HSTRING> = Vec::new();
                if let Some(types) = &options.allowed_types {
                    if !options.pick_folders && !types.iter().any(|filedesc| filedesc.extensions.contains(&"*")) {
                        for filedesc in types {
                            let name = HSTRING::from(filedesc.name);
                            names.push(name);

                            let extensions = filedesc.extensions.iter().map(|ext| format!("*.{ext}")).collect::<Vec<_>>().join(";");
                            exts.push(HSTRING::from(extensions));
                        }
                    }
                }
                let filter = names
                    .iter()
                    .zip(exts.iter())
                    .map(|(name, ext)| COMDLG_FILTERSPEC {
                        pszName: PCWSTR(name.as_ptr()),
                        pszSpec: PCWSTR(ext.as_ptr()),
                    })
                    .collect::<Vec<_>>();

                if !filter.is_empty() {
                    let _ = dialog.SetFileTypes(&filter);
                    let _ = dialog.SetFileTypeIndex(1);
                }

                if dialog.Show(Some(view.hwnd())).is_err() {
                    CoUninitialize();
                    return;
                }

                // TODO: remove expect()s?
                let item = dialog.GetResult().expect("failed-get-result--rosin/src/win/handle.rs--save_file_dialog()");
                let name = item
                    .GetDisplayName(SIGDN_FILESYSPATH)
                    .expect("failed-get-display-name--rosin/src/win/handle.rs--save_file_dialog()");
                let path = name.to_string().expect("failed-name-to-string--rosin/src/win/handle.rs--save_file_dialog()");
                CoTaskMemFree(Some(name.0 as _)); // cleanup
                println!("saved to: {path}");
            }

            CoUninitialize();
        });
    }

    pub fn send_command(&self, node: Option<NodeId>, command: CommandId) {
        let payload = Box::new((node, command));
        let ptr = Box::into_raw(payload) as isize;
        unsafe {
            self.view.try_on_trust(move |view| {
                let res = PostMessageW(
                    Some(view.hwnd()),
                    crate::win::proc_fn::WM_ROSIN_COMMAND,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(ptr),
                );
                if res.is_err() {
                    drop(Box::from_raw(ptr as *mut (Option<NodeId>, CommandId)));
                }
            });
        }
    }

    pub fn timer(&self, node: Option<NodeId>, delay: Duration) {
        use windows::Win32::UI::WindowsAndMessaging::SetTimer;

        if let Some(node) = node {
            let ms = delay.as_millis().min(u32::MAX as u128) as u32;

            self.view.queue_on_thread(move |view| unsafe {
                let sz = super::proc_fn::NEXT_TIMERID.with(|cell| cell.replace(cell.get() + 1)) + 1;

                super::proc_fn::TIMERS.with(|cell| {
                    cell.borrow_mut().insert(sz, node);
                });

                SetTimer(Some(view.hwnd()), sz, ms, None);
            });
        } else {
            return;
        };
    }

    pub fn alert<C>(&self, _node: Option<NodeId>, _png_bytes: Option<&'static [u8]>, title: &str, details: &str, _options: &[(&'static str, C)])
    where
        C: Into<CommandId> + Copy,
    {
        use windows::Win32::UI::WindowsAndMessaging::{MB_OK, MessageBoxW};
        use windows::core::HSTRING;

        let title = String::from(title);
        let details = String::from(details);

        self.view.queue_on_thread(move |view| unsafe {
            let _ = MessageBoxW(Some(view.hwnd()), &HSTRING::from(details), &HSTRING::from(title), MB_OK);
        });
    }
}
