use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ptr::NonNull,
};

use crate::{
    events::FileDialogResponse,
    ime::{Action, HorizontalDirection, InputHandler, Movement, SelectionUnit, VerticalDirection},
    keyboard_types::*,
    kurbo::{Point, Vec2},
    nodeid::NodeId,
    platform::view::get_view_state,
    pointer::{PointerButton, PointerButtons, PointerEvent},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT, ScreenToClient},
    UI::{
        Controls::WM_MOUSELEAVE,
        HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow},
        Input::KeyboardAndMouse::{
            GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_A, VK_BACK, VK_C, VK_CONTROL, VK_DELETE,
            VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP, VK_V, VK_X,
        },
        WindowsAndMessaging::{
            CREATESTRUCTW, DefWindowProcW, GWL_EXSTYLE, GWL_STYLE, GWLP_USERDATA, GetWindowLongPtrW, HCURSOR, HTCLIENT, KillTimer, MINMAXINFO, PostQuitMessage,
            SWP_NOACTIVATE, SWP_NOZORDER, SetCursor, SetWindowLongPtrW, SetWindowPos, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CHAR, WM_DESTROY,
            WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE,
            WM_MOUSEWHEEL, WM_NCCREATE, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SIZE, WM_TIMER,
        },
    },
};
use windows::core::{PCWSTR, w};

/// The main class of all windows on windows_os in rosin
pub(crate) const ROSIN_CLASS: PCWSTR = w!("RosinGUI Windows Class");
const OK: LRESULT = LRESULT(0);

// here be custom messages
pub(crate) const WM_ROSIN_COMMAND: u32 = WM_APP + 1;
pub(crate) const WM_ROSIN_CREATE_WINDOW: u32 = WM_APP + 2;
pub(crate) const WM_ROSIN_SET_INPUT: u32 = WM_APP + 3;
pub(crate) const WM_ROSIN_QUEUE_FN: u32 = WM_APP + 4;
pub(crate) const WM_ROSIN_FILE_DIALOG: u32 = WM_APP + 5;

thread_local! {
    pub(crate) static CURSOR: Cell<Option<HCURSOR>> = Cell::new(None);
    pub(crate) static TIMERS: RefCell<HashMap<usize, NodeId>> = RefCell::new(HashMap::new());
    pub(crate) static NEXT_TIMERID: Cell<usize> = Cell::new(0);
    pub(crate) static ALL_WINDOWS: Cell<usize> = Cell::new(0);
    pub(crate) static HIGH_SURROGATE: Cell<Option<u16>> = Cell::new(None);
    pub(crate) static FRAME_TIMER_ID: usize = 0xFFFF_0001;
}

/// The main procedrual fuction for handling messages in rosin on windows
pub(crate) unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w_param: WPARAM, l_param: LPARAM) -> LRESULT {
    let view_state = match msg {
        WM_NCCREATE => {
            ALL_WINDOWS.with(|cell| {
                cell.set(cell.get() + 1);
            });
            return unsafe {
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
        WM_ROSIN_COMMAND => {
            let payload = unsafe { Box::from_raw(l_param.0 as *mut (Option<NodeId>, crate::prelude::CommandId)) };
            let (node, command) = *payload;

            if let Some(mut ptr) = view_state {
                let vs = unsafe { ptr.as_mut() };
                let handle = vs.handle.clone();
                if let Some(handle) = handle {
                    if vs.viewport.command_event(node, command, &handle) {
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
            }
            OK
        }
        WM_ROSIN_SET_INPUT => {
            let payload = unsafe { Box::from_raw(l_param.0 as *mut (Option<NodeId>, Option<Box<dyn InputHandler + Send + Sync>>)) };
            let (node, handler) = *payload;

            if let Some(mut ptr) = view_state {
                let vs = unsafe { ptr.as_mut() };
                vs.input_node = node;
                vs.input_handler = handler;
            }
            OK
        }
        WM_ROSIN_CREATE_WINDOW => {
            let payload = unsafe { Box::from_raw(l_param.0 as *mut Box<dyn std::any::Any + Send + Sync>) };
            let desc = *payload;

            if let Some(mut ptr) = view_state {
                let vs = unsafe { ptr.as_mut() };
                vs.viewport.create_window(desc);
            }
            OK
        }
        WM_ROSIN_FILE_DIALOG => {
            let payload = unsafe { Box::from_raw(l_param.0 as *mut (NodeId, FileDialogResponse)) };
            let (node, response) = *payload;

            if let Some(mut ptr) = view_state {
                let vs = unsafe { ptr.as_mut() };
                if let Some(handle) = vs.handle.clone() {
                    if vs.viewport.file_dialog_event(node, response, &handle) {
                        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    }
                }
            }
            OK
        }
        WM_ROSIN_QUEUE_FN => {
            let payload = unsafe { Box::from_raw(l_param.0 as *mut Box<dyn FnOnce() + Send>) };
            (*payload)();
            OK
        }
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP => {
            let x = (l_param.0 & 0xFFFF) as i16;
            let y = ((l_param.0 >> 16) & 0xFFFF) as i16;
            let scale = unsafe { GetDpiForWindow(hwnd) } as f64 / 96.0;

            let (kind, button, count) = match msg {
                WM_LBUTTONDOWN => (super::viewport::PointerKind::Down, PointerButton::Primary, 1),
                WM_RBUTTONDOWN => (super::viewport::PointerKind::Down, PointerButton::Secondary, 1),
                WM_MBUTTONDOWN => (super::viewport::PointerKind::Down, PointerButton::Auxiliary, 1),
                WM_LBUTTONUP => (super::viewport::PointerKind::Up, PointerButton::Primary, 0),
                WM_RBUTTONUP => (super::viewport::PointerKind::Up, PointerButton::Secondary, 0),
                WM_MBUTTONUP => (super::viewport::PointerKind::Up, PointerButton::Auxiliary, 0),
                WM_MOUSEMOVE | _ => {
                    unsafe {
                        let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        });
                    };
                    (super::viewport::PointerKind::Move, PointerButton::None, 0)
                }
            };

            if kind == super::viewport::PointerKind::Down {
                unsafe {
                    let _ = SetCapture(hwnd);
                }
            } else if kind == super::viewport::PointerKind::Up {
                unsafe {
                    if w_param.0 & 0x13 == 0 {
                        let _ = ReleaseCapture();
                    }
                }
            }

            let event = PointerEvent {
                viewport_pos: Point::new(x as f64 / scale, y as f64 / scale),
                button,
                count: count as u8,
                buttons: PointerButtons::from(((w_param.0 & 0x3) | ((w_param.0 & 0x10) >> 2)) as u8),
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
        WM_MOUSELEAVE => {
            if let Some(mut ptr) = view_state {
                let vs = unsafe { ptr.as_mut() };
                let handle = vs.handle.clone();
                if let Some(handle) = handle {
                    if vs.viewport.input_event(super::viewport::PointerKind::Leave, &PointerEvent::default(), &handle) {
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
            }
            OK
        }
        WM_MOUSEWHEEL => {
            let x = (l_param.0 & 0xFFFF) as i16 as i32;
            let y = ((l_param.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut point = windows::Win32::Foundation::POINT { x, y };
            let scale = unsafe { GetDpiForWindow(hwnd) } as f64 / 96.0;

            unsafe {
                let _ = ScreenToClient(hwnd, &mut point);
            }
            let delta = (w_param.0 >> 16) as i16;
            let event = PointerEvent {
                viewport_pos: Point::new(point.x as f64 / scale, point.y as f64 / scale),
                wheel_delta: Vec2::new(0.0, -(delta as f64 / 120.0) * 32.0),
                ..Default::default()
            };
            if let Some(mut ptr) = view_state {
                let vs = unsafe { ptr.as_mut() };
                let handle = vs.handle.clone();
                if let Some(handle) = handle {
                    if vs.viewport.input_event(super::viewport::PointerKind::Wheel, &event, &handle) {
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
            }
            OK
        }
        WM_DPICHANGED => {
            let rect = unsafe { &*(l_param.0 as *const RECT) };
            let _ = unsafe { SetWindowPos(hwnd, None, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_NOZORDER | SWP_NOACTIVATE) };
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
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
            let dpi = unsafe { GetDpiForWindow(hwnd) };
            let scale = dpi as f64 / 96.0;

            let mut min_rect = RECT {
                left: 0,
                right: (view_state.size_bounds.min.x as f64 * scale) as i32,
                bottom: (view_state.size_bounds.min.y as f64 * scale) as i32,
                top: 0,
            };
            let mut max_rect = RECT {
                left: 0,
                right: if view_state.size_bounds.max.x != i32::MAX {
                    (view_state.size_bounds.max.x as f64 * scale) as i32
                } else {
                    i32::MAX
                },
                bottom: if view_state.size_bounds.max.y != i32::MAX {
                    (view_state.size_bounds.max.y as f64 * scale) as i32
                } else {
                    i32::MAX
                },
                top: 0,
            };

            let window_style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
            let window_style = WINDOW_STYLE(window_style);
            let window_style_ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
            let window_style_ex = WINDOW_EX_STYLE(window_style_ex);

            let _ = unsafe { AdjustWindowRectExForDpi(&mut max_rect, window_style, false, window_style_ex, dpi as u32) };
            let _ = unsafe { AdjustWindowRectExForDpi(&mut min_rect, window_style, false, window_style_ex, dpi as u32) };

            let max_width = if view_state.size_bounds.max.x != i32::MAX {
                max_rect.right - max_rect.left
            } else {
                i32::MAX
            };
            let max_height = if view_state.size_bounds.max.y != i32::MAX {
                max_rect.bottom - max_rect.top
            } else {
                i32::MAX
            };
            let min_width = min_rect.right - min_rect.left;
            let min_height = min_rect.bottom - min_rect.top;

            minmaxinfo.ptMaxTrackSize.x = max_width;
            minmaxinfo.ptMaxTrackSize.y = max_height;
            minmaxinfo.ptMinTrackSize.y = min_height;
            minmaxinfo.ptMinTrackSize.x = min_width;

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
            if w_param.0 == FRAME_TIMER_ID.with(|id| *id) {
                if let Some(mut ptr) = view_state {
                    let vs = ptr.as_mut();
                    let handle = vs.handle.clone();
                    if let Some(handle) = handle {
                        if vs.viewport.anim_frame(&handle) {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
                return OK;
            }

            let _ = KillTimer(Some(hwnd), w_param.0);
            let node = TIMERS.with(|cell| cell.borrow_mut().remove(&w_param.0));
            if let Some(nodeid) = node {
                if let Some(mut ptr) = view_state {
                    let vs = ptr.as_mut();
                    let handle = vs.handle.clone();
                    if let Some(handle) = handle {
                        if vs.viewport.timer_event(nodeid, &handle) {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
            }
            OK
        },
        WM_KEYDOWN | WM_KEYUP => {
            let mut modifiers = Modifiers::empty();
            unsafe {
                if GetKeyState(VK_SHIFT.0 as i32) < 0 {
                    modifiers.insert(Modifiers::SHIFT);
                }
                if GetKeyState(VK_CONTROL.0 as i32) < 0 {
                    modifiers.insert(Modifiers::CONTROL);
                }
                if GetKeyState(VK_MENU.0 as i32) < 0 {
                    modifiers.insert(Modifiers::ALT);
                }
            }

            let key = match VIRTUAL_KEY(w_param.0 as u16) {
                VK_TAB => Key::Named(NamedKey::Tab),
                VK_RETURN => Key::Named(NamedKey::Enter),
                VK_ESCAPE => Key::Named(NamedKey::Escape),
                VK_BACK => Key::Named(NamedKey::Backspace),
                VK_DELETE => Key::Named(NamedKey::Delete),
                VK_HOME => Key::Named(NamedKey::Home),
                VK_END => Key::Named(NamedKey::End),
                VK_LEFT => Key::Named(NamedKey::ArrowLeft),
                VK_RIGHT => Key::Named(NamedKey::ArrowRight),
                VK_UP => Key::Named(NamedKey::ArrowUp),
                VK_DOWN => Key::Named(NamedKey::ArrowDown),
                VK_PRIOR => Key::Named(NamedKey::PageUp),
                VK_NEXT => Key::Named(NamedKey::PageDown),
                VK_SPACE => Key::Character(" ".into()),
                // shortcuts: paste, copy, cut, etc.
                VK_C if modifiers.ctrl() => Key::Character("c".into()),
                VK_A if modifiers.ctrl() => Key::Character("a".into()),
                VK_V if modifiers.ctrl() => Key::Character("v".into()),
                VK_X if modifiers.ctrl() => Key::Character("x".into()),
                _ => return OK,
            };

            if let Some(mut ptr) = view_state {
                let vs = unsafe { ptr.as_mut() };
                if msg == WM_KEYDOWN {
                    if let Some(input_handler) = vs.input_handler.as_mut() {
                        if let Some(action) = key_to_action(&key, modifiers) {
                            if input_handler.handle_action(action) {
                                let handle = vs.handle.clone();
                                if action.edits_text() {
                                    if let Some(node) = vs.input_node {
                                        if let Some(handle) = handle {
                                            let _ = vs.viewport.change_event(node, &handle);
                                        }
                                    }
                                }
                                unsafe {
                                    let _ = InvalidateRect(Some(hwnd), None, false);
                                }
                                return OK;
                            }
                        }
                    }
                }

                let event = KeyboardEvent {
                    key,
                    modifiers,
                    state: match msg {
                        WM_KEYDOWN => KeyState::Down,
                        WM_KEYUP => KeyState::Up,
                        _ => unreachable!(),
                    },
                    repeat: msg == WM_KEYDOWN && (l_param.0 & 0x40000000) != 0,
                    ..Default::default()
                };

                let handle = vs.handle.clone();
                if let Some(handle) = handle {
                    if vs.viewport.keyboard_event(&event, &handle) {
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
            }
            OK
        }
        WM_CHAR => {
            let char = w_param.0 as u16;

            if char >= 0xD800 && char <= 0xDBFF {
                HIGH_SURROGATE.with(|cell| cell.set(Some(char)));
                return OK;
            };

            let mut str = String::new();
            let surrogate = HIGH_SURROGATE.take();

            if char < 0x21 || char == 0x7F {
                return OK;
            }

            if surrogate.is_some() {
                str = String::from_utf16(&[surrogate.unwrap(), char]).unwrap_or(str);
            } else {
                str = String::from_utf16(&[char]).unwrap_or(str);
            };

            if str == String::new() {
                return OK;
            }

            let mut modifiers = Modifiers::empty();
            unsafe {
                if GetKeyState(VK_SHIFT.0 as i32) < 0 {
                    modifiers.insert(Modifiers::SHIFT);
                }
                if GetKeyState(VK_CONTROL.0 as i32) < 0 {
                    modifiers.insert(Modifiers::CONTROL);
                }
                if GetKeyState(VK_MENU.0 as i32) < 0 {
                    modifiers.insert(Modifiers::ALT);
                }
            }

            let event = KeyboardEvent {
                key: Key::Character(str.clone()),
                modifiers,
                state: KeyState::Down,
                repeat: (l_param.0 & 0x40000000) != 0,
                ..Default::default()
            };

            if let Some(mut ptr) = view_state {
                let vs = unsafe { ptr.as_mut() };
                let handle = vs.handle.clone();

                if let Some(handler) = vs.input_handler.as_mut() {
                    {
                        let range = handler.composition_range().unwrap_or_else(|| handler.selection());

                        handler.replace_range(range.clone(), &str);

                        let end = range.start + str.len();

                        handler.set_selection(end..end);
                        handler.set_composition_range(None);
                    }

                    if let Some(handle) = handle {
                        if let Some(node) = vs.input_node {
                            if vs.viewport.change_event(node, &handle) {
                                unsafe {
                                    let _ = InvalidateRect(Some(hwnd), None, false);
                                }
                            }
                        }
                    }
                    return OK;
                }

                if let Some(handle) = handle {
                    if vs.viewport.keyboard_event(&event, &handle) {
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
            }
            OK
        }
        WM_DESTROY => {
            // kill the tick timer
            let _ = unsafe { KillTimer(Some(hwnd), FRAME_TIMER_ID.with(|id| *id)) };

            ALL_WINDOWS.with(|cell| {
                cell.set(cell.get() - 1);
            });
            if ALL_WINDOWS.get() == 0 {
                unsafe {
                    // SAFETY: the window is getting destroyed here
                    PostQuitMessage(0);
                }
            };
            return OK;
        }
        WM_ERASEBKGND => LRESULT(1),
        _ => unsafe {
            // SAFETY: parameters are given as is => they are all valid
            DefWindowProcW(hwnd, msg, w_param, l_param)
        },
    }
}

fn key_to_action(key: &Key, mods: Modifiers) -> Option<Action> {
    let ctrl = mods.ctrl();
    let shift = mods.shift();

    match key {
        Key::Named(NamedKey::Backspace) => Some(Action::Delete(Movement::Grapheme(HorizontalDirection::Left))),
        Key::Named(NamedKey::Delete) => Some(Action::Delete(Movement::Grapheme(HorizontalDirection::Right))),
        Key::Named(NamedKey::ArrowLeft) => {
            let unit = if ctrl {
                Movement::Word(HorizontalDirection::Left)
            } else {
                Movement::Grapheme(HorizontalDirection::Left)
            };
            if shift {
                return Some(Action::MoveSelecting(unit));
            } else {
                return Some(Action::Move(unit));
            }
        }
        Key::Named(NamedKey::ArrowRight) => {
            let unit = if ctrl {
                Movement::Word(HorizontalDirection::Right)
            } else {
                Movement::Grapheme(HorizontalDirection::Right)
            };
            if shift {
                return Some(Action::MoveSelecting(unit));
            } else {
                return Some(Action::Move(unit));
            }
        }
        Key::Named(NamedKey::Home) => {
            let unit = if ctrl {
                Movement::Document(HorizontalDirection::Left)
            } else {
                Movement::Line(HorizontalDirection::Left)
            };
            if shift {
                return Some(Action::MoveSelecting(unit));
            } else {
                return Some(Action::Move(unit));
            }
        }
        Key::Named(NamedKey::End) => {
            let unit = if ctrl {
                Movement::Document(HorizontalDirection::Right)
            } else {
                Movement::Line(HorizontalDirection::Right)
            };
            if shift {
                return Some(Action::MoveSelecting(unit));
            } else {
                return Some(Action::Move(unit));
            }
        }
        Key::Named(NamedKey::ArrowUp) => {
            if shift {
                return Some(Action::MoveSelecting(Movement::Vertical(VerticalDirection::Up)));
            } else {
                return Some(Action::Move(Movement::Vertical(VerticalDirection::Up)));
            };
        }
        Key::Named(NamedKey::ArrowDown) => {
            if shift {
                return Some(Action::MoveSelecting(Movement::Vertical(VerticalDirection::Down)));
            } else {
                return Some(Action::Move(Movement::Vertical(VerticalDirection::Down)));
            };
        }
        Key::Named(NamedKey::PageUp) => {
            if shift {
                return Some(Action::MoveSelecting(Movement::Vertical(VerticalDirection::PageUp)));
            } else {
                return Some(Action::Move(Movement::Vertical(VerticalDirection::PageUp)));
            };
        }
        Key::Named(NamedKey::PageDown) => {
            if shift {
                return Some(Action::MoveSelecting(Movement::Vertical(VerticalDirection::PageDown)));
            } else {
                return Some(Action::Move(Movement::Vertical(VerticalDirection::PageDown)));
            };
        }
        Key::Named(NamedKey::Enter) => Some(Action::InsertNewLine),
        Key::Named(NamedKey::Escape) => Some(Action::Cancel),
        Key::Character(s) if ctrl => match s.as_str() {
            "a" => Some(Action::Select(SelectionUnit::All)),
            "c" => Some(Action::Copy),
            "v" => Some(Action::Paste),
            "x" => Some(Action::Cut),
            _ => None,
        },
        _ => None,
    }
}
