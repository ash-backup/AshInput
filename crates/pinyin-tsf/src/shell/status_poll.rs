use crate::factory::ModuleGuard;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetGUIThreadInfo, KillTimer, SetTimer, GUITHREADINFO,
    GUI_INMOVESIZE, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_NCDESTROY, WM_TIMER,
};

const TIMER: usize = 1;
const LAYOUT_TIMER: usize = 2;

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_MOVING: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn moving_window() -> bool {
    #[cfg(test)]
    if TEST_MOVING.get() { return true; }
    let mut info = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default()
    };
    unsafe { GetGUIThreadInfo(GetCurrentThreadId(), &mut info) }.is_ok()
        && info.flags.contains(GUI_INMOVESIZE)
}

struct Callback {
    tick: Box<dyn Fn(bool)>,
    layout_queued: Cell<bool>,
    _module: ModuleGuard,
}

impl Callback {
    fn on_timer(&self, hwnd: HWND, timer: usize, moving: bool) {
        // User32 pumps timers inside the move/size modal loop. Leave the
        // timer armed for the final position, without taking a TSF lock.
        if moving { return; }
        let refresh_profile = timer == TIMER;
        if self.layout_queued.replace(false) {
            let _ = unsafe { KillTimer(Some(hwnd), LAYOUT_TIMER) };
        } else if !refresh_profile {
            return; // A periodic refresh already consumed this queued WM_TIMER.
        }
        (self.tick)(refresh_profile);
    }
}

thread_local! {
    static TIMERS: RefCell<HashMap<usize, Rc<Callback>>> = RefCell::new(HashMap::new());
}

/// Watches profile saves and host geometry even while the popup is hidden.
pub(crate) struct StatusPoll {
    hwnd: HWND,
    callback: Rc<Callback>,
}

impl StatusPoll {
    pub fn start(callback: impl Fn(bool) + 'static) -> Option<Self> {
        // A queued WM_TIMER targets this window and carries no procedure address.
        let hwnd = unsafe {
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("Static"), w!(""), WINDOW_STYLE(0),
                0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
        }.ok()?;
        if !unsafe { SetWindowSubclass(hwnd, Some(window_proc), TIMER, 0) }.as_bool() {
            let _ = unsafe { DestroyWindow(hwnd) };
            return None;
        }
        let callback = Rc::new(Callback {
            tick: Box::new(callback), layout_queued: Cell::new(false), _module: ModuleGuard::new(),
        });
        TIMERS.with(|timers| timers.borrow_mut().insert(hwnd.0 as usize, callback.clone()));
        let poll = Self { hwnd, callback };
        (unsafe { SetTimer(Some(hwnd), TIMER, 300, None) } != 0).then_some(poll)
    }

    // Do not restart the timer on each notification. A continuous stream must
    // still get a chance to refresh, with the latest TSF selection.
    pub fn queue_layout(&self) -> bool {
        if self.callback.layout_queued.get() { return true; }
        let queued = unsafe { SetTimer(Some(self.hwnd), LAYOUT_TIMER, 16, None) } != 0;
        self.callback.layout_queued.set(queued);
        queued
    }
}

impl Drop for StatusPoll {
    fn drop(&mut self) {
        let hwnd = self.hwnd;
        let callback = TIMERS.try_with(|timers| timers.borrow_mut().remove(&(hwnd.0 as usize)));
        if let Ok(Some(callback)) = callback {
            let _ = unsafe { KillTimer(Some(hwnd), TIMER) };
            let _ = unsafe { KillTimer(Some(hwnd), LAYOUT_TIMER) };
            if unsafe { DestroyWindow(hwnd) }.is_err() {
                // User32 may still hold the subclass procedure.
                std::mem::forget(callback);
            }
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM, id: usize, _: usize,
) -> LRESULT {
    if message == WM_TIMER && matches!(wp.0, TIMER | LAYOUT_TIMER) {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let callback = TIMERS.with(|timers| timers.borrow().get(&(hwnd.0 as usize)).cloned());
            let Some(callback) = callback else { return; };
            callback.on_timer(hwnd, wp.0, moving_window());
        }));
        return LRESULT(0);
    }
    if message == WM_NCDESTROY {
        let _callback = TIMERS.try_with(|timers| timers.borrow_mut().remove(&(hwnd.0 as usize)));
        let _ = unsafe { RemoveWindowSubclass(hwnd, Some(window_proc), id) };
        return unsafe { DefSubclassProc(hwnd, message, wp, lp) };
    }
    unsafe { DefSubclassProc(hwnd, message, wp, lp) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, IsWindow, SendMessageW, MSG};

    #[test]
    fn move_loop_defers_layout_and_periodic_work_until_release() {
        let ticks = Rc::new(RefCell::new(Vec::new()));
        let recorded = ticks.clone();
        let poll = StatusPoll::start(move |refresh| recorded.borrow_mut().push(refresh)).unwrap();
        let timer = |id, moving| poll.callback.on_timer(poll.hwnd, id, moving);
        for _ in 0..32 {
            assert!(poll.queue_layout());
            timer(LAYOUT_TIMER, true);
        }
        timer(TIMER, true);
        assert!(ticks.borrow().is_empty());
        timer(LAYOUT_TIMER, false);
        timer(LAYOUT_TIMER, false);
        assert_eq!(*ticks.borrow(), [false]);
        assert!(poll.queue_layout());
        timer(TIMER, false);
        timer(LAYOUT_TIMER, false);
        assert_eq!(*ticks.borrow(), [false, true]);
    }

    #[test]
    fn status_poll_can_stop_during_a_tick_with_a_message_outstanding() {
        let active = Rc::new(RefCell::new(None));
        let ticks = Rc::new(Cell::new(0));
        let owner = Rc::downgrade(&active);
        let count = ticks.clone();
        let poll = StatusPoll::start(move |_| {
            count.set(count.get() + 1);
            if let Some(owner) = owner.upgrade() { owner.borrow_mut().take(); }
        }).unwrap();
        let hwnd = poll.hwnd;
        assert!(poll.queue_layout());
        active.replace(Some(poll));
        let queued = MSG { hwnd, message: WM_TIMER, wParam: WPARAM(LAYOUT_TIMER), ..Default::default() };
        unsafe { SendMessageW(hwnd, WM_TIMER, Some(WPARAM(TIMER)), None) };
        assert!(active.borrow().is_none());
        assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
        unsafe { DispatchMessageW(&queued) };
        assert_eq!(ticks.get(), 1);
    }
}
