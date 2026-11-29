use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ptr::NonNull;

use crate::kurbo::Point;
use crate::pointer::{PointerButton, PointerButtons, PointerEvent};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, HCURSOR, HTCLIENT, KillTimer, MINMAXINFO, PostQuitMessage, SetCursor, WM_DESTROY, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE, WM_PAINT, WM_SETCURSOR, WM_SIZE, WM_TIMER,
};
use windows::core::{PCWSTR, w};

use crate::nodeid::NodeId;
use crate::platform::view::get_view_state;

/// The main class of all windows on windows_os in rosin
pub(crate) const ROSIN_CLASS: PCWSTR = w!("RosinGUI Windows Class");
const OK: LRESULT = LRESULT(0);

thread_local! {
    pub(crate) static CURSOR: Cell<Option<HCURSOR>> = Cell::new(None);
    pub(crate) static TIMERS: RefCell<HashMap<usize, NodeId>> = RefCell::new(HashMap::new());
    pub(crate) static NEXT_TIMERID: Cell<usize> = Cell::new(0);
}

/// The main procedrual fuction for handling messages in rosin on windows
pub(crate) unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w_param: WPARAM, l_param: LPARAM) -> LRESULT {
    let view_state = match msg {
        WM_NCCREATE => {
            return unsafe {
                use windows::Win32::UI::WindowsAndMessaging::{CREATESTRUCTW, GWLP_USERDATA, SetWindowLongPtrW};
                #[cfg(debug_assertions)]
                println!("Creating window `{hwnd:?}`");

                // Guaranteed to get a CREATESTRUCT
                let create_struct = (l_param.0 as *const CREATESTRUCTW).as_ref().unwrap_unchecked();

                // SAFETY: parameters are given as is => they are all valid
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, create_struct.lpCreateParams as isize);

                // SAFETY: parameters are given as is => they are all valid
                DefWindowProcW(hwnd, msg, w_param, l_param)
            };
        }

        _ => {
            if cfg!(debug_assertions) && hwnd.is_invalid() {
                eprintln!("window handle `{hwnd:?}` is invalid!");
                None
            } else {
                unsafe {
                    // SAFETY:
                    //  - hwnd is a valid handle
                    get_view_state(hwnd)
                }
            }
        }
    };

    match msg {
        WM_PAINT => {
            let view_state = unsafe { get_view_state(hwnd) };
            let mut paint_struct = PAINTSTRUCT::default();

            unsafe {
                // SAFETY: all given inputs point to valid data
                let _ = BeginPaint(hwnd, &raw mut paint_struct);
            };

            if let Some(mut ptr) = view_state {
                let vs = unsafe { ptr.as_mut() };
                let handle = vs.handle.clone();
                if let Some(handle) = handle {
                    vs.viewport.render(&handle);
                }
            };

            unsafe {
                // SAFETY: all given inputs point to valid data
                let _ = EndPaint(hwnd, &raw mut paint_struct);
            }

            OK
        }
        // TODO: bottom/right edges flicker during resize
        WM_SIZE => {
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            OK
        }
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
            let x = (l_param.0 & 0xFFFF) as i16;
            let y = ((l_param.0 >> 16) & 0xFFFF) as i16;

            let (kind, button, count) = match msg {
                WM_LBUTTONDOWN => (super::viewport::PointerKind::Down, PointerButton::Primary, 1),
                WM_LBUTTONUP => (super::viewport::PointerKind::Up, PointerButton::Primary, 0),
                WM_MOUSEMOVE | _ => (super::viewport::PointerKind::Move, PointerButton::None, 0),
            };

            let event = PointerEvent {
                viewport_pos: Point::new(x as f64, y as f64),
                button,
                count: count as u8,
                buttons: PointerButtons::from((w_param.0 & 1) as u8),
                ..Default::default()
            };

            if let Some(mut ptr) = view_state {
                let vs = unsafe { ptr.as_mut() };
                let handle = vs.handle.clone();
                if let Some(handle) = handle {
                    if vs.viewport.input_event(kind, &event, &handle) {
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
            }

            OK
        }
        WM_GETMINMAXINFO => {
            let Some(view_state) = view_state else {
                return OK;
            };

            let minmaxinfo = unsafe {
                // SAFETY: l_param is guaranteed to be a pointer to MINMAXINFO
                NonNull::new_unchecked(l_param.0 as *mut MINMAXINFO).as_mut()
            };

            let view_state = unsafe {
                // SAFETY: View state is initialized
                view_state.as_ref()
            };

            // this is very annoying but I should probably keep it around :(
            /*#[cfg(debug_assertions)]
            println!(
                "CURRENT MIN/MAX SIZE:\n\tmax.x = {max_x}\n\tmax.y = {max_y}\n\tmin.x = {min_x}\n\tmin.y = {min_y}",
                max_x = minmaxinfo.ptMaxTrackSize.x,
                max_y = minmaxinfo.ptMaxTrackSize.y,
                min_y = minmaxinfo.ptMinTrackSize.y,
                min_x = minmaxinfo.ptMinTrackSize.x,
            );*/

            minmaxinfo.ptMaxTrackSize.x = view_state.size_bounds.max.x;
            minmaxinfo.ptMaxTrackSize.y = view_state.size_bounds.max.y;
            minmaxinfo.ptMinTrackSize.y = view_state.size_bounds.min.y;
            minmaxinfo.ptMinTrackSize.x = view_state.size_bounds.min.x;

            OK
        }
        WM_SETCURSOR => {
            unsafe {
                if (l_param.0 & 0xFFFF) as u32 == HTCLIENT {
                    let curr = CURSOR.with(|c| c.get());
                    if let Some(cursor) = curr {
                        let _ = SetCursor(Some(cursor));
                        return LRESULT(1);
                    }
                }
                // default
                DefWindowProcW(hwnd, msg, w_param, l_param)
            }
        }
        WM_TIMER => unsafe {
            let _ = KillTimer(Some(hwnd), w_param.0);
            let node = TIMERS.with(|cell| cell.borrow_mut().remove(&w_param.0));
            if let Some(nodeid) = node {
                println!("todo: return an On::Timer to the node id {nodeid:?}")
            }
            return OK;
        },
        WM_DESTROY => {
            unsafe {
                // SAFETY: the window is getting distroyed here
                // UNSAFETY(?): Other windows are ignored
                PostQuitMessage(0);
                return OK;
            }
        }
        WM_ERASEBKGND => LRESULT(1),
        _ => unsafe {
            // SAFETY: parameters are given as is => they are all valid
            DefWindowProcW(hwnd, msg, w_param, l_param)
        },
    }
}
