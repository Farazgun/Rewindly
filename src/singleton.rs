use std::{io, ptr};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE},
    System::Threading::CreateMutexW,
};

pub struct Instance(HANDLE);
impl Instance {
    pub fn acquire() -> io::Result<Option<Self>> {
        unsafe {
            let handle = CreateMutexW(
                ptr::null(),
                0,
                windows_sys::w!(r"Local\Rewindly.SingleInstance.v1"),
            );
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(handle);
                return Ok(None);
            }
            Ok(Some(Self(handle)))
        }
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prevents_second_instance_and_releases_on_exit() -> io::Result<()> {
        let first = Instance::acquire()?.expect("Первый экземпляр");
        assert!(Instance::acquire()?.is_none());
        drop(first);
        assert!(Instance::acquire()?.is_some());
        Ok(())
    }
}
