use std::ptr;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GUITHREADINFO, GWL_STYLE, GetGUIThreadInfo, GetWindowLongW,
    GetWindowThreadProcessId, WS_VISIBLE,
};
use windows_sys::core::PCWSTR;

const SHARING_WINDOWS: [PCWSTR; 4] = [
    windows_sys::w!("DeskflowDesk"),
    windows_sys::w!("SynergyDesk"),
    windows_sys::w!("BarrierDesk"),
    windows_sys::w!("InputLeapDesk"),
];

#[cfg(test)]
const DESK_CLASSES: &[PCWSTR] = &[windows_sys::w!("MSKeyTestDesk")];
#[cfg(not(test))]
const DESK_CLASSES: &[PCWSTR] = &SHARING_WINDOWS;

pub fn keyboard_controls_another_computer() -> bool {
    relay_active(DESK_CLASSES)
}

#[cfg(test)]
pub fn live_relay_active() -> bool {
    relay_active(&SHARING_WINDOWS)
}

fn relay_active(classes: &[PCWSTR]) -> bool {
    classes.iter().any(|&class| {
        let mut desk: HWND = ptr::null_mut();
        loop {
            desk = unsafe { FindWindowExW(ptr::null_mut(), desk, class, ptr::null()) };
            if desk.is_null() {
                return false;
            }
            if is_shown(desk) && !holds_mouse_capture(desk) {
                return true;
            }
        }
    })
}

fn is_shown(desk: HWND) -> bool {
    let style = unsafe { GetWindowLongW(desk, GWL_STYLE) } as u32;
    style & WS_VISIBLE != 0
}

fn holds_mouse_capture(desk: HWND) -> bool {
    let thread = unsafe { GetWindowThreadProcessId(desk, ptr::null_mut()) };
    let mut info: GUITHREADINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
    thread != 0 && unsafe { GetGUIThreadInfo(thread, &mut info) } != 0 && info.hwndCapture == desk
}

#[cfg(test)]
pub mod test_desk {
    use super::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_BOTTOM, HWND_TOP, RegisterClassW,
        SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos,
        WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
    };

    pub struct Desk(HWND);

    impl Desk {
        pub fn new() -> Self {
            let mut class: WNDCLASSW = unsafe { std::mem::zeroed() };
            class.lpfnWndProc = Some(DefWindowProcW);
            class.lpszClassName = DESK_CLASSES[0];
            unsafe { RegisterClassW(&class) };
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW,
                    DESK_CLASSES[0],
                    DESK_CLASSES[0],
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null(),
                )
            };
            assert!(!hwnd.is_null());
            Self(hwnd)
        }

        pub fn pointer_left(&self) {
            self.place(HWND_TOP, SWP_SHOWWINDOW);
        }

        pub fn pointer_returned(&self) {
            self.place(HWND_BOTTOM, SWP_HIDEWINDOW);
        }

        fn place(&self, order: HWND, visibility: u32) {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | visibility;
            assert_ne!(unsafe { SetWindowPos(self.0, order, 0, 0, 0, 0, flags) }, 0);
        }

        pub fn capture_mouse(&self) {
            unsafe { SetCapture(self.0) };
        }
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            unsafe {
                ReleaseCapture();
                DestroyWindow(self.0);
            }
        }
    }
}
