//! Safe Rust wrapper around `gtk4-session-lock` (`ext-session-lock-v1`) bundled
//! inside `libgtk4-layer-shell.so`.

use std::ffi::c_void;

use gtk::gdk;
use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::*;

#[link(name = "gtk4-layer-shell")]
unsafe extern "C" {
    fn gtk_session_lock_is_supported() -> i32;
    fn gtk_session_lock_instance_new() -> *mut c_void;
    fn gtk_session_lock_instance_lock(instance: *mut c_void) -> i32;
    fn gtk_session_lock_instance_unlock(instance: *mut c_void);
    fn gtk_session_lock_instance_is_locked(instance: *mut c_void) -> i32;
    fn gtk_session_lock_instance_assign_window_to_monitor(
        instance: *mut c_void,
        window: *mut c_void,
        monitor: *mut c_void,
    );
}

unsafe extern "C" {
    fn g_object_unref(object: *mut c_void);
}

/// Returns `true` if the active Wayland compositor supports `ext-session-lock-v1`.
pub fn is_supported() -> bool {
    unsafe { gtk_session_lock_is_supported() != 0 }
}

/// Owns a `GtkSessionLockInstance` handle for a single lock session.
pub struct SessionLockGuard {
    ptr: *mut c_void,
}

impl SessionLockGuard {
    /// Creates and acquires a Wayland `ext-session-lock-v1` lock.
    pub fn acquire() -> Option<Self> {
        if !is_supported() {
            return None;
        }
        let ptr = unsafe { gtk_session_lock_instance_new() };
        if ptr.is_null() {
            return None;
        }
        let ok = unsafe { gtk_session_lock_instance_lock(ptr) != 0 };
        if !ok {
            unsafe { g_object_unref(ptr) };
            return None;
        }
        Some(Self { ptr })
    }

    /// Assigns a GTK4 `ApplicationWindow` to lock `monitor`.
    pub fn assign_window(&self, window: &gtk::ApplicationWindow, monitor: &gdk::Monitor) {
        let win_ptr: *mut gtk::ffi::GtkWindow = window.upcast_ref::<gtk::Window>().to_glib_none().0;
        let mon_ptr: *mut gdk::ffi::GdkMonitor = monitor.to_glib_none().0;
        unsafe {
            gtk_session_lock_instance_assign_window_to_monitor(
                self.ptr,
                win_ptr.cast::<c_void>(),
                mon_ptr.cast::<c_void>(),
            );
        }
    }

    pub fn is_locked(&self) -> bool {
        unsafe { gtk_session_lock_instance_is_locked(self.ptr) != 0 }
    }

    /// Explicitly unlocks the compositor session.
    pub fn unlock(self) {
        if self.is_locked() {
            unsafe { gtk_session_lock_instance_unlock(self.ptr) };
        }
        // Drop unrefs the GObject cleanly.
    }
}

impl Drop for SessionLockGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                if gtk_session_lock_instance_is_locked(self.ptr) != 0 {
                    gtk_session_lock_instance_unlock(self.ptr);
                }
                g_object_unref(self.ptr);
            }
            self.ptr = std::ptr::null_mut();
        }
    }
}
