use std::{
    fs::OpenOptions,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Некорректная таблица времени MP4",
    )
}
fn word(b: &[u8], at: usize) -> io::Result<u32> {
    Ok(u32::from_be_bytes(
        b.get(at..at + 4).ok_or_else(invalid)?.try_into().unwrap(),
    ))
}
fn length(b: &[u8]) -> io::Result<usize> {
    let n = word(b, 0)? as usize;
    if n < 8 || n > b.len() {
        return Err(invalid());
    }
    Ok(n)
}
fn header(b: &[u8], kind: &[u8; 4]) -> io::Result<usize> {
    let mut i = 8;
    while i < b.len() {
        let n = length(&b[i..])?;
        if &b[i + 4..i + 8] == kind {
            return Ok(i);
        }
        i += n;
    }
    Err(invalid())
}
// AAC ends on a whole packet. An MP4 edit lists the exact presentation interval
// while retaining the encoder's complete last packet in the media track.
pub(super) fn trim(path: &Path, ticks: u64) -> io::Result<()> {
    trim_window(path, ticks, 0)
}

pub(super) fn trim_window(path: &Path, ticks: u64, start: u64) -> io::Result<()> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let end = file.metadata()?.len();
    let mut pos = 0;
    while pos + 8 <= end {
        file.seek(SeekFrom::Start(pos))?;
        let mut prefix = [0; 8];
        file.read_exact(&mut prefix)?;
        let size = word(&prefix, 0)? as u64;
        if size < 8 || size > end - pos {
            return Err(invalid());
        }
        if &prefix[4..] != b"moov" {
            pos += size;
            continue;
        }
        let mut movie = vec![0; size as usize];
        movie[..8].copy_from_slice(&prefix);
        file.read_exact(&mut movie[8..])?;
        let mvhd = header(&movie, b"mvhd")?;
        let field = |data: &[u8], p: usize, offset: usize| -> io::Result<u32> {
            if data.get(p + 8) != Some(&0) {
                return Err(invalid());
            }
            word(data, p + offset)
        };
        let scale = field(&movie, mvhd, 20)?;
        let target = u32::try_from((ticks * u64::from(scale) + super::TICKS / 2) / super::TICKS)
            .map_err(|_| invalid())?;
        if field(&movie, mvhd, 24)? <= target && start == 0 {
            return Ok(());
        }
        movie[mvhd + 24..mvhd + 28].copy_from_slice(&target.to_be_bytes());
        let mut i = 8;
        while i < movie.len() {
            let mut n = length(&movie[i..])?;
            if &movie[i + 4..i + 8] == b"trak" {
                let track = &movie[i..i + n];
                let h = header(track, b"tkhd")?;
                if field(track, h, 28)? > target || start > 0 {
                    if header(track, b"edts").is_ok() {
                        return Err(invalid());
                    }
                    let mut edit = b"\0\0\0\x24edts\0\0\0\x1celst\0\0\0\0\0\0\0\x01".to_vec();
                    edit.extend(target.to_be_bytes());
                    let mdia = header(track, b"mdia")?;
                    let mdhd = mdia + header(&track[mdia..], b"mdhd")?;
                    let media_scale = field(track, mdhd, 20)?;
                    let media_start = u32::try_from(start * u64::from(media_scale) / super::TICKS)
                        .map_err(|_| invalid())?;
                    edit.extend(media_start.to_be_bytes());
                    edit.extend([0, 1, 0, 0]);
                    movie[i + h + 28..i + h + 32].copy_from_slice(&target.to_be_bytes());
                    let before_media = i + header(&movie[i..i + n], b"mdia")?;
                    movie.splice(before_media..before_media, edit);
                    n += 36;
                    movie[i..i + 4].copy_from_slice(&(n as u32).to_be_bytes());
                }
            }
            i += n;
        }
        let bytes = (movie.len() as u32).to_be_bytes();
        movie[..4].copy_from_slice(&bytes);
        if pos + size == end {
            file.seek(SeekFrom::Start(pos))?;
        } else {
            // Moving metadata to EOF preserves every media chunk offset.
            file.seek(SeekFrom::Start(pos + 4))?;
            file.write_all(b"free")?;
            file.seek(SeekFrom::End(0))?;
        }
        return file.write_all(&movie);
    }
    Err(invalid())
}
