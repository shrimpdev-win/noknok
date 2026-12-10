//! Add an ISO BMFF clean aperture to the AVC sample entry for odd-sized captures.
//! Only the muxer's small metadata box is held in memory.
use nk_types::AppResult;
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::atomic::AtomicBool,
};

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "MP4 메타데이터 오류")
}
fn u32_at(data: &[u8], i: usize) -> io::Result<u32> {
    Ok(u32::from_be_bytes(
        data.get(i..i + 4)
            .ok_or_else(invalid)?
            .try_into()
            .map_err(|_| invalid())?,
    ))
}

fn parse_box_header(bytes: &[u8]) -> io::Result<(usize, usize, [u8; 4])> {
    if bytes.len() < 8 {
        return Err(invalid());
    }
    let raw_size = u32_at(bytes, 0)?;
    let kind: [u8; 4] = bytes[4..8].try_into().map_err(|_| invalid())?;
    let (size, header_len) = match raw_size {
        0 => (bytes.len(), 8),
        1 => {
            if bytes.len() < 16 {
                return Err(invalid());
            }
            let ext = u64::from_be_bytes(bytes[8..16].try_into().map_err(|_| invalid())?);
            let size = usize::try_from(ext).map_err(|_| invalid())?;
            (size, 16)
        }
        s => (s as usize, 8),
    };
    if size < header_len || size > bytes.len() {
        return Err(invalid());
    }
    Ok((size, header_len, kind))
}

struct Edit {
    width: u32,
    height: u32,
    inserted: bool,
    saw_avc: bool,
    shift: u64,
    after: u64,
    before: u64,
    old_movie_size: u64,
    tail_shift: i64,
}
impl Edit {
    fn updating_offsets(&self) -> bool {
        self.shift > 0 || self.tail_shift != 0
    }

    fn adjust_offset(&self, value: u64) -> io::Result<u64> {
        if value >= self.after && value < self.before {
            value.checked_add(self.shift).ok_or_else(invalid)
        } else if value >= self.before.saturating_add(self.old_movie_size) {
            if self.tail_shift >= 0 {
                value
                    .checked_add(self.tail_shift as u64)
                    .ok_or_else(invalid)
            } else {
                value
                    .checked_sub(self.tail_shift.unsigned_abs())
                    .ok_or_else(invalid)
            }
        } else {
            Ok(value)
        }
    }

    fn boxes(&mut self, bytes: &[u8]) -> io::Result<Vec<u8>> {
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            let (size, header_len, kind) = parse_box_header(&bytes[i..])?;
            let payload = &bytes[i + header_len..i + size];
            let (out_kind, mut body) = match &kind {
                b"trak" | b"mdia" | b"minf" | b"stbl" => (kind, self.boxes(payload)?),
                b"stsd" => {
                    let mut p = payload.get(..8).ok_or_else(invalid)?.to_vec();
                    p.extend(self.boxes(&payload[8..])?);
                    (kind, p)
                }
                b"tkhd" if !self.updating_offsets() => {
                    let version = *payload.first().ok_or_else(invalid)?;
                    let w_off = match version {
                        0 => 76,
                        1 => 88,
                        _ => return Err(invalid()),
                    };
                    let mut p = payload.to_vec();
                    if p.len() >= w_off + 8
                        && self.width <= 0xffff
                        && self.height <= 0xffff
                        && u32_at(&p, w_off)? != 0
                        && u32_at(&p, w_off + 4)? != 0
                    {
                        p[w_off..w_off + 4].copy_from_slice(&(self.width << 16).to_be_bytes());
                        p[w_off + 4..w_off + 8].copy_from_slice(&(self.height << 16).to_be_bytes());
                    }
                    (kind, p)
                }
                b"avc1" | b"avc3" if !self.updating_offsets() => {
                    let mut p = payload.get(..78).ok_or_else(invalid)?.to_vec();
                    let ew = u16::from_be_bytes([p[24], p[25]]) as u32;
                    let eh = u16::from_be_bytes([p[26], p[27]]) as u32;
                    if self.width > ew || self.height > eh {
                        return Err(invalid());
                    }
                    self.saw_avc = true;
                    if self.width < ew || self.height < eh {
                        let mut rest = &payload[78..];
                        while !rest.is_empty() {
                            let (n, child_header_len, child_kind) = parse_box_header(rest)?;
                            if &child_kind != b"clap" {
                                let child_body = &rest[child_header_len..n];
                                p.extend_from_slice(
                                    &u32::try_from(child_body.len() + 8)
                                        .map_err(|_| invalid())?
                                        .to_be_bytes(),
                                );
                                p.extend_from_slice(&child_kind);
                                p.extend_from_slice(child_body);
                            }
                            rest = &rest[n..];
                        }
                        p.extend_from_slice(&40u32.to_be_bytes());
                        p.extend_from_slice(b"clap");
                        for x in [
                            self.width,
                            1,
                            self.height,
                            1,
                            self.width.wrapping_sub(ew),
                            2,
                            self.height.wrapping_sub(eh),
                            2,
                        ] {
                            p.extend_from_slice(&x.to_be_bytes());
                        }
                        self.inserted = true;
                        (kind, p)
                    } else {
                        (kind, payload.to_vec())
                    }
                }
                b"stco" if self.updating_offsets() => {
                    let count = u32_at(payload, 4)? as usize;
                    if count.checked_mul(4).and_then(|n| n.checked_add(8)) != Some(payload.len()) {
                        return Err(invalid());
                    }
                    let mut offsets = Vec::with_capacity(count);
                    let mut promote = false;
                    for &b in payload[8..].as_chunks::<4>().0 {
                        let value = u64::from(u32::from_be_bytes(b));
                        let moved = self.adjust_offset(value)?;
                        if moved > u64::from(u32::MAX) {
                            promote = true;
                        }
                        offsets.push(moved);
                    }
                    if promote {
                        let out_len = count
                            .checked_mul(8)
                            .and_then(|n| n.checked_add(8))
                            .ok_or_else(invalid)?;
                        let mut p = Vec::with_capacity(out_len);
                        p.extend_from_slice(&payload[..8]);
                        for v in offsets {
                            p.extend_from_slice(&v.to_be_bytes());
                        }
                        (*b"co64", p)
                    } else {
                        let mut p = Vec::with_capacity(payload.len());
                        p.extend_from_slice(&payload[..8]);
                        for v in offsets {
                            p.extend_from_slice(&(v as u32).to_be_bytes());
                        }
                        (*b"stco", p)
                    }
                }
                b"co64" if self.updating_offsets() => {
                    let count = u32_at(payload, 4)? as usize;
                    if count.checked_mul(8).and_then(|n| n.checked_add(8)) != Some(payload.len()) {
                        return Err(invalid());
                    }
                    let mut p = Vec::with_capacity(payload.len());
                    p.extend_from_slice(&payload[..8]);
                    for &b in payload[8..].as_chunks::<8>().0 {
                        let value = u64::from_be_bytes(b);
                        let moved = self.adjust_offset(value)?;
                        p.extend_from_slice(&moved.to_be_bytes());
                    }
                    (*b"co64", p)
                }
                _ => (kind, payload.to_vec()),
            };
            out.extend_from_slice(
                &u32::try_from(body.len() + 8)
                    .map_err(|_| invalid())?
                    .to_be_bytes(),
            );
            out.extend_from_slice(&out_kind);
            out.append(&mut body);
            i += size;
        }
        Ok(out)
    }
}

#[cfg(test)]
fn finish(path: &Path, width: u32, height: u32) -> AppResult<()> {
    finish_with_cancel(path, width, height, None)
}

pub fn finish_with_cancel(
    path: &Path,
    width: u32,
    height: u32,
    cancel: Option<&AtomicBool>,
) -> AppResult<()> {
    finish_with_progress(path, width, height, cancel, &|_| {})
}

pub fn finish_with_progress(
    path: &Path,
    width: u32,
    height: u32,
    cancel: Option<&AtomicBool>,
    progress: &dyn Fn(f32),
) -> AppResult<()> {
    crate::check_cancel(cancel)?;
    let mut f = File::open(path).map_err(crate::failure)?;
    let len = f.metadata().map_err(crate::failure)?.len();
    let mut pos = 0;
    let mut movie = None;
    let mut data = None;
    while pos + 8 <= len {
        crate::check_cancel(cancel)?;
        f.seek(SeekFrom::Start(pos)).map_err(crate::failure)?;
        let mut head = [0; 8];
        f.read_exact(&mut head).map_err(crate::failure)?;
        let raw_size = u32_at(&head, 0).map_err(crate::failure)?;
        let (size, min_size) = match raw_size {
            0 => (len - pos, 8),
            1 => {
                if len - pos < 16 {
                    return Err(crate::failure(invalid()));
                }
                let mut b = [0; 8];
                f.read_exact(&mut b).map_err(crate::failure)?;
                (u64::from_be_bytes(b), 16)
            }
            s => (u64::from(s), 8),
        };
        if size < min_size || size > len - pos {
            return Err(crate::failure(invalid()));
        }
        if &head[4..] == b"moov" {
            if size > 128 * 1024 * 1024 || movie.replace((pos, size, min_size)).is_some() {
                return Err(crate::failure(invalid()));
            }
        } else if &head[4..] == b"mdat" {
            data.get_or_insert(pos);
        }
        pos += size;
    }
    let (movie, size, moov_header_len) = movie.ok_or_else(|| crate::failure(invalid()))?;
    let data = data.ok_or_else(|| crate::failure(invalid()))?;
    if pos != len {
        return Err(crate::failure(invalid()));
    }
    let may_crop =
        !width.is_multiple_of(2) || !height.is_multiple_of(2) || width < 64 || height < 64;
    if movie < data && !may_crop {
        progress(1.0);
        return Ok(());
    }
    crate::check_cancel(cancel)?;
    f.seek(SeekFrom::Start(movie + moov_header_len))
        .map_err(crate::failure)?;
    let mut old = vec![0; (size - moov_header_len) as usize];
    f.read_exact(&mut old).map_err(crate::failure)?;
    let mut edit = Edit {
        width,
        height,
        inserted: false,
        saw_avc: false,
        shift: 0,
        after: data,
        before: movie,
        old_movie_size: size,
        tail_shift: 0,
    };
    let base_meta = if may_crop {
        let patched = edit.boxes(&old).map_err(crate::failure)?;
        let odd = !width.is_multiple_of(2) || !height.is_multiple_of(2);
        if !edit.saw_avc || (odd && !edit.inserted) {
            return Err(crate::failure(invalid()));
        }
        if movie < data && patched == old {
            progress(1.0);
            return Ok(());
        }
        patched
    } else {
        old
    };
    let target_shifts = |meta_len: usize| -> io::Result<(u64, i64)> {
        let new_len = (meta_len as u64).checked_add(8).ok_or_else(invalid)?;
        let tail_shift = i64::try_from(new_len)
            .map_err(|_| invalid())?
            .checked_sub(i64::try_from(size).map_err(|_| invalid())?)
            .ok_or_else(invalid)?;
        let shift = if movie < data { 0 } else { new_len };
        Ok((shift, tail_shift))
    };
    let mut meta = base_meta.clone();
    let (mut shift, mut tail_shift) = target_shifts(meta.len()).map_err(crate::failure)?;
    if shift > 0 || tail_shift != 0 {
        for _ in 0..4 {
            crate::check_cancel(cancel)?;
            edit.shift = shift;
            edit.tail_shift = tail_shift;
            meta = edit.boxes(&base_meta).map_err(crate::failure)?;
            let next = target_shifts(meta.len()).map_err(crate::failure)?;
            if next == (shift, tail_shift) {
                break;
            }
            (shift, tail_shift) = next;
        }
        if target_shifts(meta.len()).map_err(crate::failure)? != (shift, tail_shift) {
            return Err(crate::failure(invalid()));
        }
    }
    let new_len = meta
        .len()
        .checked_add(8)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| crate::failure(invalid()))?;
    let parent = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp = tempfile::Builder::new()
        .prefix(".noknok-ap-")
        .suffix(".mp4")
        .tempfile_in(parent)
        .map_err(crate::failure)?;
    let total_bytes = movie
        .min(data)
        .saturating_add(u64::from(new_len))
        .saturating_add(movie.saturating_sub(data))
        .saturating_add(len.saturating_sub(movie.saturating_add(size)))
        .max(1);
    let written = std::cell::Cell::new(0u64);
    let last_reported = std::cell::Cell::new(-1.0f32);
    let advance = |delta: u64| {
        let done = written.get().saturating_add(delta);
        written.set(done);
        let ratio = (done as f64 / total_bytes as f64).clamp(0.0, 1.0) as f32;
        if ratio - last_reported.get() >= 0.01 {
            last_reported.set(ratio);
            progress(ratio);
        }
    };
    let mut buf = vec![0u8; 64 * 1024];
    let mut copy = |out: &mut File, start: u64, end: u64| -> AppResult<()> {
        f.seek(SeekFrom::Start(start)).map_err(crate::failure)?;
        let mut remaining = end
            .checked_sub(start)
            .ok_or_else(|| crate::failure(invalid()))?;
        while remaining > 0 {
            crate::check_cancel(cancel)?;
            let to_read = remaining.min(buf.len() as u64) as usize;
            let n = match f.read(&mut buf[..to_read]) {
                Ok(0) => return Err(crate::failure(invalid())),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(crate::failure(e)),
            };
            out.write_all(&buf[..n]).map_err(crate::failure)?;
            remaining -= n as u64;
            advance(n as u64);
        }
        Ok(())
    };
    let out = tmp.as_file_mut();
    copy(out, 0, movie.min(data))?;
    out.write_all(&new_len.to_be_bytes())
        .map_err(crate::failure)?;
    out.write_all(b"moov").map_err(crate::failure)?;
    out.write_all(&meta).map_err(crate::failure)?;
    advance(u64::from(new_len));
    if data < movie {
        copy(out, data, movie)?;
    }
    copy(out, movie + size, len)?;
    out.flush().map_err(crate::failure)?;
    drop(f);
    crate::check_cancel(cancel)?;
    crate::persist_with_retry(tmp.into_temp_path(), path, true).map_err(|e| {
        log::warn!("aperture persist: {e}");
        crate::publish_error(&e.error)
    })?;
    if last_reported.get() < 1.0 {
        progress(1.0);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut b = ((8 + body.len()) as u32).to_be_bytes().to_vec();
        b.extend(kind);
        b.extend(body);
        b
    }
    #[test]
    fn faststart_preserves_chunk_positions() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("clip.mp4");
        let prefix = atom(b"ftyp", b"test");
        let data = atom(b"mdat", b"payload");
        let position = (prefix.len() + 8) as u32;
        let mut offsets = vec![0; 4];
        offsets.extend(1u32.to_be_bytes());
        offsets.extend(position.to_be_bytes());
        let table = atom(b"moov", &atom(b"stbl", &atom(b"stco", &offsets)));
        std::fs::write(
            &path,
            [prefix.as_slice(), data.as_slice(), table.as_slice()].concat(),
        )
        .unwrap();
        finish(&path, 800, 600).unwrap();
        let result = std::fs::read(path).unwrap();
        let idx = result.windows(4).position(|v| v == b"stco").unwrap();
        let chunk = u32_at(&result, idx + 12).unwrap() as usize;
        assert_eq!(&result[chunk..], b"payload");
        assert_eq!(&result[prefix.len() + 4..prefix.len() + 8], b"moov");
    }
    #[test]
    fn odd_aperture_keeps_the_upper_left_pixel() {
        let mut avc = vec![0; 78];
        avc[24..26].copy_from_slice(&642u16.to_be_bytes());
        avc[26..28].copy_from_slice(&362u16.to_be_bytes());
        let mut edit = Edit {
            width: 641,
            height: 361,
            shift: 0,
            after: 0,
            before: 0,
            old_movie_size: 0,
            tail_shift: 0,
            inserted: false,
            saw_avc: false,
        };
        let result = edit.boxes(&atom(b"avc1", &avc)).unwrap();
        let start = result.windows(4).position(|s| s == b"clap").unwrap() + 4;
        let values: Vec<_> = result[start..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&b| i32::from_be_bytes(b))
            .collect();
        assert_eq!(values, [641, 1, 361, 1, -1, 2, -1, 2]);
    }
    #[test]
    fn small_even_aperture_crops_and_updates_tkhd() {
        let mut avc = vec![0; 78];
        avc[24..26].copy_from_slice(&64u16.to_be_bytes());
        avc[26..28].copy_from_slice(&64u16.to_be_bytes());
        let mut tkhd = vec![0; 84];
        tkhd[76..80].copy_from_slice(&(64u32 << 16).to_be_bytes());
        tkhd[80..84].copy_from_slice(&(64u32 << 16).to_be_bytes());
        let trak = atom(
            b"trak",
            &[atom(b"tkhd", &tkhd), atom(b"avc1", &avc)].concat(),
        );
        let mut edit = Edit {
            width: 40,
            height: 30,
            shift: 0,
            after: 0,
            before: 0,
            old_movie_size: 0,
            tail_shift: 0,
            inserted: false,
            saw_avc: false,
        };
        let result = edit.boxes(&trak).unwrap();
        assert!(edit.inserted);
        assert!(edit.saw_avc);
        let clap_start = result.windows(4).position(|s| s == b"clap").unwrap() + 4;
        let values: Vec<_> = result[clap_start..clap_start + 32]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&b| i32::from_be_bytes(b))
            .collect();
        assert_eq!(values, [40, 1, 30, 1, -24, 2, -34, 2]);
        let tkhd_start = result.windows(4).position(|s| s == b"tkhd").unwrap() + 4;
        assert_eq!(u32_at(&result, tkhd_start + 76).unwrap(), 40 << 16);
        assert_eq!(u32_at(&result, tkhd_start + 80).unwrap(), 30 << 16);
    }
    #[test]
    fn stco_promotes_to_co64_on_u32_overflow() {
        let mut offsets = vec![0; 4];
        offsets.extend(1u32.to_be_bytes());
        offsets.extend((u32::MAX - 4).to_be_bytes());
        let stbl = atom(b"stbl", &atom(b"stco", &offsets));
        let mut edit = Edit {
            width: 800,
            height: 600,
            shift: 64,
            after: 0,
            before: u64::MAX,
            old_movie_size: 0,
            tail_shift: 0,
            inserted: false,
            saw_avc: false,
        };
        let result = edit.boxes(&stbl).unwrap();
        let idx = result.windows(4).position(|v| v == b"co64").unwrap();
        let promoted = u64::from_be_bytes(result[idx + 12..idx + 20].try_into().unwrap());
        assert_eq!(promoted, u64::from(u32::MAX - 4) + 64);
    }
    #[test]
    fn multiple_mdat_and_short_extended_box() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("multi.mp4");
        let prefix = atom(b"ftyp", b"test");
        let mdat1 = atom(b"mdat", b"part1");
        let mdat2 = atom(b"mdat", b"part2");
        let pos1 = (prefix.len() + 8) as u32;
        let pos2 = (prefix.len() + mdat1.len() + 8) as u32;
        let mut offsets = vec![0; 4];
        offsets.extend(2u32.to_be_bytes());
        offsets.extend(pos1.to_be_bytes());
        offsets.extend(pos2.to_be_bytes());
        let table = atom(b"moov", &atom(b"stbl", &atom(b"stco", &offsets)));
        std::fs::write(
            &path,
            [
                prefix.as_slice(),
                mdat1.as_slice(),
                mdat2.as_slice(),
                table.as_slice(),
            ]
            .concat(),
        )
        .unwrap();
        finish(&path, 800, 600).unwrap();
        let result = std::fs::read(&path).unwrap();
        let idx = result.windows(4).position(|v| v == b"stco").unwrap();
        let c1 = u32_at(&result, idx + 12).unwrap() as usize;
        let c2 = u32_at(&result, idx + 16).unwrap() as usize;
        assert_eq!(&result[c1..c1 + 5], b"part1");
        assert_eq!(&result[c2..c2 + 5], b"part2");

        // Truncated 64-bit extended size box must be rejected cleanly.
        let bad = d.path().join("bad.mp4");
        let mut bytes = 1u32.to_be_bytes().to_vec();
        bytes.extend_from_slice(b"mdat");
        bytes.extend_from_slice(&[0u8; 4]); // only 12 bytes, < 16
        std::fs::write(&bad, bytes).unwrap();
        assert!(finish(&bad, 800, 600).is_err());
    }

    fn atom64(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut b = 1u32.to_be_bytes().to_vec();
        b.extend(kind);
        b.extend(((16 + body.len()) as u64).to_be_bytes());
        b.extend(body);
        b
    }

    fn atom_to_eof(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut b = 0u32.to_be_bytes().to_vec();
        b.extend(kind);
        b.extend(body);
        b
    }

    #[test]
    fn mdat_before_and_after_moov_preserves_both_offsets() {
        let d = tempfile::tempdir().unwrap();
        let prefix = atom(b"ftyp", b"test");
        let mdat1 = atom(b"mdat", b"part1");
        let mdat2 = atom(b"mdat", b"part2");

        // Case 1: [ftyp][mdat1][moov][mdat2] with unchanged moov size (tail_shift == 0).
        let path1 = d.path().join("split_same.mp4");
        let pos1 = (prefix.len() + 8) as u32;
        let dummy_offsets = [vec![0; 4], 2u32.to_be_bytes().to_vec(), vec![0; 8]].concat();
        let moov_len = atom(b"moov", &atom(b"stbl", &atom(b"stco", &dummy_offsets))).len();
        let pos2 = (prefix.len() + mdat1.len() + moov_len + 8) as u32;
        let mut offsets = vec![0; 4];
        offsets.extend(2u32.to_be_bytes());
        offsets.extend(pos1.to_be_bytes());
        offsets.extend(pos2.to_be_bytes());
        let moov = atom(b"moov", &atom(b"stbl", &atom(b"stco", &offsets)));
        assert_eq!(moov.len(), moov_len);
        std::fs::write(
            &path1,
            [
                prefix.as_slice(),
                mdat1.as_slice(),
                moov.as_slice(),
                mdat2.as_slice(),
            ]
            .concat(),
        )
        .unwrap();
        finish(&path1, 800, 600).unwrap();
        let res1 = std::fs::read(&path1).unwrap();
        let idx1 = res1.windows(4).position(|v| v == b"stco").unwrap();
        let c1 = u32_at(&res1, idx1 + 12).unwrap() as usize;
        let c2 = u32_at(&res1, idx1 + 16).unwrap() as usize;
        assert_eq!(&res1[c1..c1 + 5], b"part1");
        assert_eq!(&res1[c2..c2 + 5], b"part2");
        assert_eq!(&res1[prefix.len() + 4..prefix.len() + 8], b"moov");

        // Case 2: [ftyp][mdat1][moov][mdat2] where clap grows moov (tail_shift > 0),
        // including an avc1 child box with size=0 (to end of container) before clap is appended.
        let path2 = d.path().join("split_grow.mp4");
        let mut avc = vec![0; 78];
        avc[24..26].copy_from_slice(&642u16.to_be_bytes());
        avc[26..28].copy_from_slice(&362u16.to_be_bytes());
        avc.extend_from_slice(&atom_to_eof(b"avcC", b"cfg"));
        let stsd_body = [vec![0; 4], 1u32.to_be_bytes().to_vec(), atom(b"avc1", &avc)].concat();
        let stsd = atom(b"stsd", &stsd_body);
        let dummy_moov = atom(
            b"moov",
            &atom(
                b"trak",
                &atom(
                    b"mdia",
                    &atom(
                        b"minf",
                        &atom(
                            b"stbl",
                            &[stsd.as_slice(), atom(b"stco", &dummy_offsets).as_slice()].concat(),
                        ),
                    ),
                ),
            ),
        );
        let pos2_grow = (prefix.len() + mdat1.len() + dummy_moov.len() + 8) as u32;
        let mut offsets2 = vec![0; 4];
        offsets2.extend(2u32.to_be_bytes());
        offsets2.extend(pos1.to_be_bytes());
        offsets2.extend(pos2_grow.to_be_bytes());
        let moov2 = atom(
            b"moov",
            &atom(
                b"trak",
                &atom(
                    b"mdia",
                    &atom(
                        b"minf",
                        &atom(
                            b"stbl",
                            &[stsd.as_slice(), atom(b"stco", &offsets2).as_slice()].concat(),
                        ),
                    ),
                ),
            ),
        );
        assert_eq!(moov2.len(), dummy_moov.len());
        std::fs::write(
            &path2,
            [
                prefix.as_slice(),
                mdat1.as_slice(),
                moov2.as_slice(),
                mdat2.as_slice(),
            ]
            .concat(),
        )
        .unwrap();
        finish(&path2, 641, 361).unwrap();
        let res2 = std::fs::read(&path2).unwrap();
        assert!(res2.windows(4).any(|v| v == b"clap"));
        let idx2 = res2.windows(4).position(|v| v == b"stco").unwrap();
        let g1 = u32_at(&res2, idx2 + 12).unwrap() as usize;
        let g2 = u32_at(&res2, idx2 + 16).unwrap() as usize;
        assert_eq!(&res2[g1..g1 + 5], b"part1");
        assert_eq!(&res2[g2..g2 + 5], b"part2");

        // Case 3: Top-level 64-bit moov + inner size=0 box shrinking moov (tail_shift < 0).
        let path3 = d.path().join("split_64bit_moov.mp4");
        let dummy_moov64 = atom64(
            b"moov",
            &atom_to_eof(b"stbl", &atom64(b"stco", &dummy_offsets)),
        );
        let pos2_64 = (prefix.len() + mdat1.len() + dummy_moov64.len() + 8) as u32;
        let mut offsets3 = vec![0; 4];
        offsets3.extend(2u32.to_be_bytes());
        offsets3.extend(pos1.to_be_bytes());
        offsets3.extend(pos2_64.to_be_bytes());
        let moov3 = atom64(b"moov", &atom_to_eof(b"stbl", &atom64(b"stco", &offsets3)));
        assert_eq!(moov3.len(), dummy_moov64.len());
        std::fs::write(
            &path3,
            [
                prefix.as_slice(),
                mdat1.as_slice(),
                moov3.as_slice(),
                mdat2.as_slice(),
            ]
            .concat(),
        )
        .unwrap();
        finish(&path3, 800, 600).unwrap();
        let res3 = std::fs::read(&path3).unwrap();
        let idx3 = res3.windows(4).position(|v| v == b"stco").unwrap();
        let s1 = u32_at(&res3, idx3 + 12).unwrap() as usize;
        let s2 = u32_at(&res3, idx3 + 16).unwrap() as usize;
        assert_eq!(&res3[s1..s1 + 5], b"part1");
        assert_eq!(&res3[s2..s2 + 5], b"part2");
    }

    #[test]
    fn finish_with_cancel_stops_before_modifying_file() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("cancel.mp4");
        let prefix = atom(b"ftyp", b"test");
        let data = atom(b"mdat", b"payload");
        let position = (prefix.len() + 8) as u32;
        let mut offsets = vec![0; 4];
        offsets.extend(1u32.to_be_bytes());
        offsets.extend(position.to_be_bytes());
        let table = atom(b"moov", &atom(b"stbl", &atom(b"stco", &offsets)));
        let original = [prefix.as_slice(), data.as_slice(), table.as_slice()].concat();
        std::fs::write(&path, &original).unwrap();
        let cancel = AtomicBool::new(true);
        let err = finish_with_cancel(&path, 800, 600, Some(&cancel)).unwrap_err();
        assert_eq!(err, crate::CANCELLED_ERROR);
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn finish_with_progress_reports_monotonic_copy_progress() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("large.mp4");
        let prefix = atom(b"ftyp", b"test");
        let payload = vec![0xABu8; 256 * 1024];
        let data = atom(b"mdat", &payload);
        let position = (prefix.len() + 8) as u32;
        let mut offsets = vec![0; 4];
        offsets.extend(1u32.to_be_bytes());
        offsets.extend(position.to_be_bytes());
        let table = atom(b"moov", &atom(b"stbl", &atom(b"stco", &offsets)));
        std::fs::write(
            &path,
            [prefix.as_slice(), data.as_slice(), table.as_slice()].concat(),
        )
        .unwrap();

        let points = std::cell::RefCell::new(Vec::new());
        finish_with_progress(&path, 800, 600, None, &|v| points.borrow_mut().push(v)).unwrap();
        let points = points.into_inner();
        assert!(
            points.len() >= 3,
            "expected incremental progress: {points:?}"
        );
        assert!(
            points.windows(2).all(|w| w[1] >= w[0]),
            "non-monotonic: {points:?}"
        );
        assert_eq!(points.last().copied(), Some(1.0));
    }
}
