// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NativeWindow {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) process: String,
    pub(crate) pid: u32,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) minimized: bool,
}

fn native_id(handle: u64, pid: u32) -> String {
    format!("0x{handle:x}/{pid}")
}

fn parse_native_id(id: &str) -> Result<(u64, u32), String> {
    let (handle, pid) = id
        .split_once('/')
        .ok_or("window_id must be an ID returned by action=windows.")?;
    let handle = handle.strip_prefix("0x").unwrap_or(handle);
    let handle = u64::from_str_radix(handle, 16)
        .map_err(|_| "window_id contains an invalid native window handle.")?;
    let pid = pid
        .parse::<u32>()
        .map_err(|_| "window_id contains an invalid process ID.")?;
    if handle == 0 {
        return Err("window_id contains a null native window handle.".into());
    }
    Ok((handle, pid))
}

pub(crate) fn enumerate(desktop_origin: (i32, i32)) -> Result<Vec<NativeWindow>, String> {
    #[cfg(windows)]
    {
        let _ = desktop_origin;
        enumerate_windows()
    }
    #[cfg(target_os = "linux")]
    {
        enumerate_x11(desktop_origin)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = desktop_origin;
        Err("Application window discovery is supported on Windows and Linux X11 only.".into())
    }
}

pub(crate) fn find(id: &str, desktop_origin: (i32, i32)) -> Result<NativeWindow, String> {
    enumerate(desktop_origin)?
        .into_iter()
        .find(|window| window.id == id)
        .ok_or_else(|| {
            format!(
                "Application window ID {id:?} is no longer available. Call computer(action=\"windows\") and select a current window_id."
            )
        })
}

pub(crate) fn focus(id: &str, desktop_origin: (i32, i32)) -> Result<NativeWindow, String> {
    let target = find(id, desktop_origin)?;
    #[cfg(windows)]
    focus_windows(&target)?;
    #[cfg(target_os = "linux")]
    focus_x11(&target)?;
    std::thread::sleep(std::time::Duration::from_millis(150));
    find(id, desktop_origin)
}

#[cfg(windows)]
mod platform {
    use super::{native_id, NativeWindow};
    use std::{
        ffi::{c_int, c_void, OsString},
        os::windows::ffi::OsStringExt,
        path::Path,
    };

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(
            callback: Option<unsafe extern "system" fn(*mut c_void, isize) -> i32>,
            parameter: isize,
        ) -> i32;
        fn IsWindowVisible(window: *mut c_void) -> i32;
        fn IsIconic(window: *mut c_void) -> i32;
        fn GetWindowTextLengthW(window: *mut c_void) -> c_int;
        fn GetWindowTextW(window: *mut c_void, text: *mut u16, maximum: c_int) -> c_int;
        fn GetClientRect(window: *mut c_void, rect: *mut Rect) -> i32;
        fn ClientToScreen(window: *mut c_void, point: *mut Point) -> i32;
        fn GetWindowThreadProcessId(window: *mut c_void, process_id: *mut u32) -> u32;
        fn ShowWindow(window: *mut c_void, command: c_int) -> i32;
        fn BringWindowToTop(window: *mut c_void) -> i32;
        fn SetForegroundWindow(window: *mut c_void) -> i32;
        fn GetForegroundWindow() -> *mut c_void;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, process_id: u32) -> *mut c_void;
        fn QueryFullProcessImageNameW(
            process: *mut c_void,
            flags: u32,
            filename: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    fn process_name(process_id: u32) -> String {
        if process_id == 0 {
            return "Unknown process".into();
        }
        unsafe {
            let process = OpenProcess(0x1000, 0, process_id);
            if process.is_null() {
                return format!("PID {process_id}");
            }
            let mut buffer = vec![0u16; 32_768];
            let mut length = buffer.len() as u32;
            let success = QueryFullProcessImageNameW(
                process,
                0,
                buffer.as_mut_ptr(),
                &mut length,
            );
            CloseHandle(process);
            if success == 0 || length == 0 {
                return format!("PID {process_id}");
            }
            let executable = OsString::from_wide(&buffer[..length as usize]);
            Path::new(&executable)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| format!("PID {process_id}"))
        }
    }

    unsafe extern "system" fn collect_window(window: *mut c_void, parameter: isize) -> i32 {
        if IsWindowVisible(window) == 0 {
            return 1;
        }
        let title_length = GetWindowTextLengthW(window);
        let mut title_buffer = vec![0u16; title_length.max(0) as usize + 1];
        let copied = GetWindowTextW(
            window,
            title_buffer.as_mut_ptr(),
            title_buffer.len() as c_int,
        );
        let title = if copied > 0 {
            String::from_utf16_lossy(&title_buffer[..copied as usize])
                .trim()
                .to_owned()
        } else {
            String::new()
        };

        let mut client = Rect::default();
        if GetClientRect(window, &mut client) == 0 {
            return 1;
        }
        let width = client.right.saturating_sub(client.left);
        let height = client.bottom.saturating_sub(client.top);
        if width < 32 || height < 24 {
            return 1;
        }
        let mut origin = Point {
            x: client.left,
            y: client.top,
        };
        if ClientToScreen(window, &mut origin) == 0 {
            return 1;
        }

        let mut process_id = 0;
        GetWindowThreadProcessId(window, &mut process_id);
        let process = process_name(process_id);
        let title = if title.is_empty() {
            format!("[Untitled window: {process}]")
        } else {
            title
        };
        let windows = &mut *(parameter as *mut Vec<NativeWindow>);
        windows.push(NativeWindow {
            id: native_id(window as usize as u64, process_id),
            title,
            process,
            pid: process_id,
            x: origin.x,
            y: origin.y,
            width,
            height,
            minimized: IsIconic(window) != 0,
        });
        1
    }

    pub(super) fn enumerate_windows() -> Result<Vec<NativeWindow>, String> {
        let mut windows = Vec::new();
        let success = unsafe {
            EnumWindows(
                Some(collect_window),
                &mut windows as *mut Vec<NativeWindow> as isize,
            )
        };
        if success == 0 && windows.is_empty() {
            return Err("Windows top level application window enumeration failed.".into());
        }
        Ok(windows)
    }

    pub(super) fn focus_windows(target: &NativeWindow) -> Result<(), String> {
        let (handle, process_id) = super::parse_native_id(&target.id)?;
        if process_id != target.pid {
            return Err("The selected application window no longer matches its process.".into());
        }
        let handle = usize::try_from(handle)
            .map_err(|_| "Native window handle is outside the supported range.")?
            as *mut c_void;
        unsafe {
            if IsIconic(handle) != 0 {
                ShowWindow(handle, 9);
            }
            BringWindowToTop(handle);
            let activated = SetForegroundWindow(handle) != 0 || GetForegroundWindow() == handle;
            if !activated {
                return Err(format!(
                    "Windows refused to foreground '{}'. Focus the app manually, refresh action=windows, and select it again.",
                    target.title
                ));
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
fn enumerate_windows() -> Result<Vec<NativeWindow>, String> {
    platform::enumerate_windows()
}

#[cfg(windows)]
fn focus_windows(target: &NativeWindow) -> Result<(), String> {
    platform::focus_windows(target)
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{native_id, NativeWindow};
    use std::{
        ffi::{c_char, c_int, c_long, c_ulong, c_void, CStr, CString},
        ptr,
        slice,
    };

    #[link(name = "X11")]
    extern "C" {
        fn XOpenDisplay(name: *const c_char) -> *mut c_void;
        fn XCloseDisplay(display: *mut c_void) -> c_int;
        fn XDefaultRootWindow(display: *mut c_void) -> c_ulong;
        fn XInternAtom(
            display: *mut c_void,
            name: *const c_char,
            only_if_exists: c_int,
        ) -> c_ulong;
        fn XGetWindowProperty(
            display: *mut c_void,
            window: c_ulong,
            property: c_ulong,
            offset: c_long,
            length: c_long,
            delete: c_int,
            requested_type: c_ulong,
            actual_type: *mut c_ulong,
            actual_format: *mut c_int,
            item_count: *mut c_ulong,
            bytes_after: *mut c_ulong,
            data: *mut *mut u8,
        ) -> c_int;
        fn XFree(data: *mut c_void) -> c_int;
        fn XFetchName(display: *mut c_void, window: c_ulong, name: *mut *mut c_char) -> c_int;
        fn XGetGeometry(
            display: *mut c_void,
            drawable: c_ulong,
            root: *mut c_ulong,
            x: *mut c_int,
            y: *mut c_int,
            width: *mut u32,
            height: *mut u32,
            border_width: *mut u32,
            depth: *mut u32,
        ) -> c_int;
        fn XTranslateCoordinates(
            display: *mut c_void,
            source: c_ulong,
            destination: c_ulong,
            source_x: c_int,
            source_y: c_int,
            destination_x: *mut c_int,
            destination_y: *mut c_int,
            child: *mut c_ulong,
        ) -> c_int;
        fn XMapRaised(display: *mut c_void, window: c_ulong) -> c_int;
        fn XRaiseWindow(display: *mut c_void, window: c_ulong) -> c_int;
        fn XSetInputFocus(
            display: *mut c_void,
            focus: c_ulong,
            revert_to: c_int,
            time: c_ulong,
        ) -> c_int;
        fn XSync(display: *mut c_void, discard: c_int) -> c_int;
    }

    fn atom(display: *mut c_void, name: &str, create: bool) -> c_ulong {
        let Ok(name) = CString::new(name) else {
            return 0;
        };
        unsafe { XInternAtom(display, name.as_ptr(), i32::from(!create)) }
    }

    unsafe fn property_longs(
        display: *mut c_void,
        window: c_ulong,
        property_name: &str,
        length: c_long,
    ) -> Option<Vec<c_ulong>> {
        let property = atom(display, property_name, false);
        if property == 0 {
            return None;
        }
        let mut actual_type = 0;
        let mut actual_format = 0;
        let mut item_count = 0;
        let mut bytes_after = 0;
        let mut data = ptr::null_mut();
        let status = XGetWindowProperty(
            display,
            window,
            property,
            0,
            length,
            0,
            0,
            &mut actual_type,
            &mut actual_format,
            &mut item_count,
            &mut bytes_after,
            &mut data,
        );
        if status != 0 || data.is_null() || actual_format != 32 {
            if !data.is_null() {
                XFree(data as *mut c_void);
            }
            return None;
        }
        let values = slice::from_raw_parts(data as *const c_ulong, item_count as usize).to_vec();
        XFree(data as *mut c_void);
        Some(values)
    }

    unsafe fn property_bytes(
        display: *mut c_void,
        window: c_ulong,
        property_name: &str,
    ) -> Option<Vec<u8>> {
        let property = atom(display, property_name, false);
        let utf8 = atom(display, "UTF8_STRING", true);
        if property == 0 || utf8 == 0 {
            return None;
        }
        let mut actual_type = 0;
        let mut actual_format = 0;
        let mut item_count = 0;
        let mut bytes_after = 0;
        let mut data = ptr::null_mut();
        let status = XGetWindowProperty(
            display,
            window,
            property,
            0,
            4096,
            0,
            utf8,
            &mut actual_type,
            &mut actual_format,
            &mut item_count,
            &mut bytes_after,
            &mut data,
        );
        if status != 0 || data.is_null() || actual_format != 8 {
            if !data.is_null() {
                XFree(data as *mut c_void);
            }
            return None;
        }
        let bytes = slice::from_raw_parts(data, item_count as usize).to_vec();
        XFree(data as *mut c_void);
        Some(bytes)
    }

    unsafe fn title(display: *mut c_void, window: c_ulong) -> String {
        if let Some(bytes) = property_bytes(display, window, "_NET_WM_NAME") {
            let value = String::from_utf8_lossy(&bytes).trim().to_owned();
            if !value.is_empty() {
                return value;
            }
        }
        let mut name = ptr::null_mut();
        if XFetchName(display, window, &mut name) != 0 && !name.is_null() {
            let value = CStr::from_ptr(name).to_string_lossy().trim().to_owned();
            XFree(name as *mut c_void);
            return value;
        }
        String::new()
    }

    unsafe fn process_id(display: *mut c_void, window: c_ulong) -> u32 {
        property_longs(display, window, "_NET_WM_PID", 1)
            .and_then(|values| values.first().copied())
            .map(|value| value as u32)
            .unwrap_or(0)
    }

    fn process_name(process_id: u32) -> String {
        if process_id == 0 {
            return "Unknown process".into();
        }
        let executable = std::fs::read_link(format!("/proc/{process_id}/exe"))
            .ok()
            .and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()));
        executable
            .filter(|name| !name.is_empty())
            .or_else(|| {
                std::fs::read_to_string(format!("/proc/{process_id}/comm"))
                    .ok()
                    .map(|name| name.trim().to_owned())
                    .filter(|name| !name.is_empty())
            })
            .unwrap_or_else(|| format!("PID {process_id}"))
    }

    pub(super) fn enumerate_x11(
        desktop_origin: (i32, i32),
    ) -> Result<Vec<NativeWindow>, String> {
        unsafe {
            let display = XOpenDisplay(ptr::null());
            if display.is_null() {
                return Err("Could not connect to X11 to enumerate application windows.".into());
            }
            let root = XDefaultRootWindow(display);
            let Some(mut ids) = property_longs(
                display,
                root,
                "_NET_CLIENT_LIST_STACKING",
                4096,
            )
            .or_else(|| property_longs(display, root, "_NET_CLIENT_LIST", 4096)) else {
                XCloseDisplay(display);
                return Err("The X11 window manager does not expose the EWMH application window list.".into());
            };
            ids.reverse();
            let mut result = Vec::new();
            for id in ids {
                if id == 0 {
                    continue;
                }
                let mut title = title(display, id);

                let mut geometry_root = 0;
                let mut x = 0;
                let mut y = 0;
                let mut width = 0;
                let mut height = 0;
                let mut border = 0;
                let mut depth = 0;
                if XGetGeometry(
                    display,
                    id,
                    &mut geometry_root,
                    &mut x,
                    &mut y,
                    &mut width,
                    &mut height,
                    &mut border,
                    &mut depth,
                ) == 0 || width < 32 || height < 24 {
                    continue;
                }
                let mut root_x = 0;
                let mut root_y = 0;
                let mut child = 0;
                if XTranslateCoordinates(
                    display,
                    id,
                    root,
                    0,
                    0,
                    &mut root_x,
                    &mut root_y,
                    &mut child,
                ) == 0 {
                    continue;
                }
                let pid = process_id(display, id);
                let process = process_name(pid);
                if title.is_empty() {
                    title = format!("[Untitled window: {process}]");
                }
                let hidden_atom = atom(display, "_NET_WM_STATE_HIDDEN", false);
                let minimized = property_longs(display, id, "_NET_WM_STATE", 64)
                    .is_some_and(|states| states.contains(&hidden_atom));
                result.push(NativeWindow {
                    id: native_id(id as u64, pid),
                    title,
                    process,
                    pid,
                    x: root_x.saturating_add(desktop_origin.0),
                    y: root_y.saturating_add(desktop_origin.1),
                    width: width as i32,
                    height: height as i32,
                    minimized,
                });
            }
            XCloseDisplay(display);
            Ok(result)
        }
    }

    pub(super) fn focus_x11(target: &NativeWindow) -> Result<(), String> {
        let (handle, process_id) = super::parse_native_id(&target.id)?;
        if process_id != target.pid {
            return Err("The selected application window no longer matches its process.".into());
        }
        let window = c_ulong::try_from(handle)
            .map_err(|_| "Native X11 window ID is outside the supported range.")?;
        unsafe {
            let display = XOpenDisplay(ptr::null());
            if display.is_null() {
                return Err("Could not connect to X11 to focus the selected application.".into());
            }
            XMapRaised(display, window);
            XRaiseWindow(display, window);
            XSetInputFocus(display, window, 2, 0);
            XSync(display, 0);
            XCloseDisplay(display);
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn enumerate_x11(desktop_origin: (i32, i32)) -> Result<Vec<NativeWindow>, String> {
    platform::enumerate_x11(desktop_origin)
}

#[cfg(target_os = "linux")]
fn focus_x11(target: &NativeWindow) -> Result<(), String> {
    platform::focus_x11(target)
}

#[cfg(test)]
mod tests {
    use super::{native_id, parse_native_id};

    #[test]
    fn native_window_ids_bind_handle_to_process() {
        let id = native_id(0xabc, 42);
        assert_eq!(id, "0xabc/42");
        assert_eq!(parse_native_id(&id).unwrap(), (0xabc, 42));
        assert!(parse_native_id("0x0/42").is_err());
        assert!(parse_native_id("not-a-window").is_err());
    }
}
