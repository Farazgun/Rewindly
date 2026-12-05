use std::{
    fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use tempfile::TempPath;
use windows_sys::Win32::Storage::FileSystem::{
    MOVEFILE_COPY_ALLOWED, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

fn root() -> PathBuf {
    std::env::temp_dir().join("Rewindly")
}
fn session() -> PathBuf {
    root().join(std::process::id().to_string())
}

pub struct Session;
impl Session {
    pub fn start() -> io::Result<Self> {
        fs::create_dir_all(session())?;
        Ok(Self)
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        // TempPath guards remove individual files before the session ends.
        let _ = fs::remove_dir(session());
        let _ = fs::remove_dir(root());
        let _ = fs::remove_dir(std::env::temp_dir().join("rewindly_buffer"));
    }
}
pub fn mp4() -> io::Result<TempPath> {
    let dir = session();
    fs::create_dir_all(&dir)?;
    Ok(tempfile::Builder::new()
        .suffix(".mp4")
        .tempfile_in(dir)?
        .into_temp_path())
}
pub fn publish(temp: TempPath, dest: &Path) -> io::Result<()> {
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    // Windows also supports moving between the cache and a different output drive.
    if unsafe {
        MoveFileExW(
            wide(&temp).as_ptr(),
            wide(dest).as_ptr(),
            MOVEFILE_COPY_ALLOWED | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
