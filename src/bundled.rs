use crate::Error;
use std::{io::Write, path::PathBuf};

pub struct Ffmpeg {
    _directory: tempfile::TempDir,
    pub path: PathBuf,
}
impl Ffmpeg {
    pub fn extract() -> Result<Self, Error> {
        let directory = tempfile::Builder::new()
            .prefix("rewindly-tools-")
            .tempdir()?;
        let path = directory.path().join("ffmpeg.exe");
        let mut output = std::io::BufWriter::new(std::fs::File::create(&path)?);
        let mut input =
            flate2::read::GzDecoder::new(&include_bytes!("../vendor/ffmpeg/ffmpeg.exe.gz")[..]);
        std::io::copy(&mut input, &mut output)?;
        output.flush()?;
        drop(output);
        std::fs::write(
            directory.path().join("FFmpeg-LICENSE.txt"),
            include_bytes!("../vendor/ffmpeg/LICENSE.txt"),
        )?;
        std::fs::write(
            directory.path().join("FFmpeg-README.txt"),
            include_bytes!("../vendor/ffmpeg/README.txt"),
        )?;
        Ok(Self {
            path,
            _directory: directory,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    #[test]
    fn embedded_tool_runs_without_path_and_is_removed_after_use() -> Result<(), Error> {
        let tool = Ffmpeg::extract()?;
        let path = tool.path.clone();
        let result = std::process::Command::new(&path)
            .arg("-version")
            .env("PATH", "")
            .creation_flags(0x08000000)
            .output()?;
        assert!(result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout).contains("ffmpeg version"));
        drop(tool);
        assert!(!path.exists());
        Ok(())
    }
}
