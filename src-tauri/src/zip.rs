//! Streaming ZIP writer: "stored" (no compression), data-descriptor mode, no ZIP64.
//! Callers must check `zip_fits` first.
use std::io;
use std::path::PathBuf;

use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub mtime_ms: u64,
}

const LIMIT: u64 = 0xffff_ffff - 1024 * 1024;

pub fn zip_fits(entries: &[Entry]) -> bool {
    let total: u64 = entries.iter().map(|e| e.size).sum();
    let overhead: u64 = entries.iter().map(|e| 200 + 2 * e.name.len() as u64).sum();
    entries.len() < 65000 && total + overhead < LIMIT
}

/// Days since 1970-01-01 -> (year, month, day), civil calendar.
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn dos_time(ms: u64) -> (u16, u16) {
    let secs = (ms / 1000) as i64;
    let (y, m, d) = civil(secs.div_euclid(86_400));
    let t = secs.rem_euclid(86_400);
    let (hh, mm, ss) = ((t / 3600) as u16, ((t % 3600) / 60) as u16, (t % 60) as u16);
    let year = (y.clamp(1980, 2107) - 1980) as u16;
    ((hh << 11) | (mm << 5) | (ss >> 1), (year << 9) | ((m as u16) << 5) | d as u16)
}

struct Central {
    name: Vec<u8>,
    crc: u32,
    size: u32,
    time: u16,
    date: u16,
    offset: u32,
}

pub async fn write_zip<W: AsyncWrite + Unpin>(entries: Vec<Entry>, mut out: W) -> io::Result<()> {
    let mut central: Vec<Central> = Vec::new();
    let mut offset: u64 = 0;

    for e in &entries {
        let name = e.name.replace('\\', "/").into_bytes();
        let (time, date) = dos_time(e.mtime_ms);
        let header_offset = offset as u32;

        let mut lh = Vec::with_capacity(30 + name.len());
        lh.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        lh.extend_from_slice(&20u16.to_le_bytes());
        lh.extend_from_slice(&0x0808u16.to_le_bytes()); // descriptor + utf-8
        lh.extend_from_slice(&0u16.to_le_bytes()); // stored
        lh.extend_from_slice(&time.to_le_bytes());
        lh.extend_from_slice(&date.to_le_bytes());
        lh.extend_from_slice(&[0u8; 12]); // crc, sizes (in descriptor)
        lh.extend_from_slice(&(name.len() as u16).to_le_bytes());
        lh.extend_from_slice(&0u16.to_le_bytes());
        lh.extend_from_slice(&name);
        out.write_all(&lh).await?;
        offset += lh.len() as u64;

        let mut f = File::open(&e.path).await?;
        let mut hasher = crc32fast::Hasher::new();
        let mut size: u64 = 0;
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            let n = f.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n]).await?;
            size += n as u64;
        }
        offset += size;
        let crc = hasher.finalize();

        let mut dd = Vec::with_capacity(16);
        dd.extend_from_slice(&0x0807_4b50u32.to_le_bytes());
        dd.extend_from_slice(&crc.to_le_bytes());
        dd.extend_from_slice(&(size as u32).to_le_bytes());
        dd.extend_from_slice(&(size as u32).to_le_bytes());
        out.write_all(&dd).await?;
        offset += dd.len() as u64;

        central.push(Central { name, crc, size: size as u32, time, date, offset: header_offset });
    }

    let cd_start = offset as u32;
    let mut cd_size: u64 = 0;
    for c in &central {
        let mut ch = Vec::with_capacity(46 + c.name.len());
        ch.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        ch.extend_from_slice(&20u16.to_le_bytes());
        ch.extend_from_slice(&20u16.to_le_bytes());
        ch.extend_from_slice(&0x0808u16.to_le_bytes());
        ch.extend_from_slice(&0u16.to_le_bytes());
        ch.extend_from_slice(&c.time.to_le_bytes());
        ch.extend_from_slice(&c.date.to_le_bytes());
        ch.extend_from_slice(&c.crc.to_le_bytes());
        ch.extend_from_slice(&c.size.to_le_bytes());
        ch.extend_from_slice(&c.size.to_le_bytes());
        ch.extend_from_slice(&(c.name.len() as u16).to_le_bytes());
        ch.extend_from_slice(&[0u8; 12]); // extra, comment, disk, internal and external attrs
        ch.extend_from_slice(&c.offset.to_le_bytes());
        ch.extend_from_slice(&c.name);
        out.write_all(&ch).await?;
        cd_size += ch.len() as u64;
    }

    let mut end = Vec::with_capacity(22);
    end.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    end.extend_from_slice(&[0u8; 4]);
    end.extend_from_slice(&(central.len() as u16).to_le_bytes());
    end.extend_from_slice(&(central.len() as u16).to_le_bytes());
    end.extend_from_slice(&(cd_size as u32).to_le_bytes());
    end.extend_from_slice(&cd_start.to_le_bytes());
    end.extend_from_slice(&0u16.to_le_bytes());
    out.write_all(&end).await?;
    out.shutdown().await
}
