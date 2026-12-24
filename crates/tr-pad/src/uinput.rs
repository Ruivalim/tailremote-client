//! Virtual Xbox 360 pads and mouse through /dev/uinput (Linux).

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;

use crate::daemon::Device;
use crate::mouse;
use crate::xpad::{self, Ev};

/// `_IOW('U', nr, size)` from <linux/uinput.h>.
const fn iow(nr: u64, size: usize) -> u64 {
    (1 << 30) | ((size as u64) << 16) | ((b'U' as u64) << 8) | nr
}
/// `_IO('U', nr)`.
const fn io(nr: u64) -> u64 {
    ((b'U' as u64) << 8) | nr
}

const UI_DEV_CREATE: u64 = io(1);
const UI_DEV_DESTROY: u64 = io(2);
const UI_DEV_SETUP: u64 = iow(3, size_of::<libc::uinput_setup>());
const UI_ABS_SETUP: u64 = iow(4, size_of::<libc::uinput_abs_setup>());
const UI_SET_EVBIT: u64 = iow(100, size_of::<libc::c_int>());
const UI_SET_KEYBIT: u64 = iow(101, size_of::<libc::c_int>());
const UI_SET_RELBIT: u64 = iow(102, size_of::<libc::c_int>());
const UI_SET_ABSBIT: u64 = iow(103, size_of::<libc::c_int>());

const BUS_VIRTUAL: u16 = 0x06;

pub struct Uinput {
    file: File,
}

fn check(r: libc::c_int, what: &str) -> io::Result<()> {
    if r < 0 {
        let e = io::Error::last_os_error();
        return Err(io::Error::new(e.kind(), format!("{what}: {e}")));
    }
    Ok(())
}

fn open() -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open("/dev/uinput")
        .map_err(|e| io::Error::new(e.kind(), format!("/dev/uinput: {e}")))
}

/// Name the device and make it appear.
///
/// # Safety
/// `fd` must be an open uinput descriptor with its event bits set.
unsafe fn create(fd: libc::c_int, name: &str, id: libc::input_id) -> io::Result<()> {
    // SAFETY: plain ioctls with the argument types the kernel expects.
    unsafe {
        let mut setup: libc::uinput_setup = std::mem::zeroed();
        setup.id = id;
        for (dst, src) in setup.name.iter_mut().zip(name.bytes().take(79)) {
            *dst = src as libc::c_char;
        }
        check(libc::ioctl(fd, UI_DEV_SETUP as _, &setup), "UI_DEV_SETUP")?;
        check(libc::ioctl(fd, UI_DEV_CREATE as _), "UI_DEV_CREATE")
    }
}

impl Uinput {
    pub fn mouse() -> io::Result<Self> {
        let file = open()?;
        let fd = file.as_raw_fd();
        // SAFETY: plain ioctls on our own fd with the argument types the
        // kernel expects for each request.
        unsafe {
            for ev in [xpad::EV_KEY, mouse::EV_REL, xpad::EV_SYN] {
                check(
                    libc::ioctl(fd, UI_SET_EVBIT as _, libc::c_int::from(ev)),
                    "UI_SET_EVBIT",
                )?;
            }
            for &(_, code) in mouse::KEYS {
                check(
                    libc::ioctl(fd, UI_SET_KEYBIT as _, libc::c_int::from(code)),
                    "UI_SET_KEYBIT",
                )?;
            }
            for &code in mouse::AXES {
                check(
                    libc::ioctl(fd, UI_SET_RELBIT as _, libc::c_int::from(code)),
                    "UI_SET_RELBIT",
                )?;
            }
            // No ids of a real product: nothing needs to recognise it.
            let id = libc::input_id {
                bustype: BUS_VIRTUAL,
                vendor: 0,
                product: 0,
                version: 1,
            };
            create(fd, "TailRemote mouse", id)?;
        }
        Ok(Self { file })
    }

    pub fn xbox360(index: u8) -> io::Result<Self> {
        let file = open()?;
        let fd = file.as_raw_fd();
        // SAFETY: plain ioctls on our own fd with the argument types the
        // kernel expects for each request.
        unsafe {
            for ev in [xpad::EV_KEY, xpad::EV_ABS, xpad::EV_SYN] {
                check(
                    libc::ioctl(fd, UI_SET_EVBIT as _, libc::c_int::from(ev)),
                    "UI_SET_EVBIT",
                )?;
            }
            for &(_, code) in xpad::KEYS {
                check(
                    libc::ioctl(fd, UI_SET_KEYBIT as _, libc::c_int::from(code)),
                    "UI_SET_KEYBIT",
                )?;
            }
            for &(code, min, max, fuzz, flat) in xpad::AXES {
                check(
                    libc::ioctl(fd, UI_SET_ABSBIT as _, libc::c_int::from(code)),
                    "UI_SET_ABSBIT",
                )?;
                let mut abs: libc::uinput_abs_setup = std::mem::zeroed();
                abs.code = code;
                abs.absinfo.minimum = min;
                abs.absinfo.maximum = max;
                abs.absinfo.fuzz = fuzz;
                abs.absinfo.flat = flat;
                check(libc::ioctl(fd, UI_ABS_SETUP as _, &abs), "UI_ABS_SETUP")?;
            }
            let id = libc::input_id {
                bustype: xpad::BUS_USB,
                vendor: xpad::VENDOR,
                product: xpad::PRODUCT,
                version: xpad::VERSION,
            };
            create(fd, &format!("TailRemote pad {index} (Xbox 360)"), id)?;
        }
        Ok(Self { file })
    }
}

impl Device for Uinput {
    fn emit(&mut self, events: &[Ev]) -> io::Result<()> {
        let mut buf = Vec::with_capacity(events.len() * size_of::<libc::input_event>());
        for &(type_, code, value) in events {
            // SAFETY: input_event is plain data; the kernel stamps the time.
            let mut ev: libc::input_event = unsafe { std::mem::zeroed() };
            ev.type_ = type_;
            ev.code = code;
            ev.value = value;
            // SAFETY: viewing a plain C struct as its bytes.
            let bytes = unsafe {
                std::slice::from_raw_parts(
                    (&ev as *const libc::input_event).cast::<u8>(),
                    size_of::<libc::input_event>(),
                )
            };
            buf.extend_from_slice(bytes);
        }
        self.file.write_all(&buf)
    }
}

impl Drop for Uinput {
    fn drop(&mut self) {
        // SAFETY: destroying the device we created on our own fd.
        unsafe {
            libc::ioctl(self.file.as_raw_fd(), UI_DEV_DESTROY as _);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ioctl_numbers_match_the_kernel_headers() {
        // Values from <linux/uinput.h> on 64-bit Linux.
        assert_eq!(UI_DEV_CREATE, 0x5501);
        assert_eq!(UI_DEV_DESTROY, 0x5502);
        assert_eq!(UI_DEV_SETUP, 0x405c_5503);
        assert_eq!(UI_ABS_SETUP, 0x401c_5504);
        assert_eq!(UI_SET_EVBIT, 0x4004_5564);
        assert_eq!(UI_SET_KEYBIT, 0x4004_5565);
        assert_eq!(UI_SET_RELBIT, 0x4004_5566);
        assert_eq!(UI_SET_ABSBIT, 0x4004_5567);
    }
}
