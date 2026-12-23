//! Checks a LAZ before the `laz` crate reads it. That crate takes sizes from the file
//! and allocates them before it reads (`las::Reader::from_path` already reads the chunk
//! table), and a failed allocation aborts the process: no `catch_unwind` can help.

use std::fs::File;
use std::io::{BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;

use laz::laszip::ChunkTable;
use laz::{LazItemType, LazVlr};

use crate::{ImportError, las_error};

fn damaged(what: &str) -> ImportError {
    ImportError::Las(format!("LAZ: {what}"))
}

fn u32_at(r: &mut impl Read) -> Result<u64, ImportError> {
    let mut b = [0; 4];
    r.read_exact(&mut b)?;
    Ok(u64::from(u32::from_le_bytes(b)))
}

/// Refuses a LAZ whose sizes do not add up. Says nothing about a plain LAS.
pub(crate) fn check(source: &Path) -> Result<(), ImportError> {
    match check_sizes(source) {
        Err(ImportError::Io(e)) if e.kind() == ErrorKind::UnexpectedEof => {
            Err(damaged("the file is cut short"))
        }
        other => other,
    }
}

fn check_sizes(source: &Path) -> Result<(), ImportError> {
    let mut r = BufReader::new(File::open(source)?);
    let header = las::Header::new(&mut r).map_err(las_error)?;
    if !header.point_format().is_compressed {
        return Ok(());
    }
    // Without the record the reader says so itself.
    let Some(vlr) = header.vlrs().iter().find(|v| las::laz::is_laszip_vlr(v)) else {
        return Ok(());
    };
    let laz = LazVlr::from_buffer(&vlr.data).map_err(|e| damaged(&e.to_string()))?;
    let compressor = u16::from_le_bytes([vlr.data[0], vlr.data[1]]);
    let record = u64::from(header.point_format().len());
    // Bounds what the decompressor allocates per extra byte; also a zero size.
    let sizes: u64 = laz.items().iter().map(|i| u64::from(i.size())).sum();
    if sizes != record {
        return Err(damaged("item sizes differ from the point record"));
    }
    let layered = laz.items().first().is_some_and(|i| i.version() >= 3);
    if layered != (compressor == 3) {
        return Err(damaged("compressor and item versions disagree"));
    }
    // 2 and 3 have a chunk table; the reader handles or refuses the others.
    if compressor != 2 && compressor != 3 {
        return Ok(());
    }

    let points = header.number_of_points();
    let start = r.stream_position()?;
    let len = r.seek(SeekFrom::End(0))?;
    let mut offset = [0; 8];
    r.seek(SeekFrom::Start(start))?;
    r.read_exact(&mut offset)?;
    let mut table_at = i64::from_le_bytes(offset);
    // A writer that could not go back puts the offset at the very end. The same rule as
    // `laz` itself (`ChunkTable::read_offset`), so both look at one table.
    if table_at <= start as i64 {
        r.seek(SeekFrom::End(-8))?;
        r.read_exact(&mut offset)?;
        table_at = i64::from_le_bytes(offset);
    }
    let data = start + 8;
    let table_at = u64::try_from(table_at).unwrap_or(0);
    if table_at < data || table_at.checked_add(8).is_none_or(|end| end > len) {
        return Err(damaged("no chunk table: the file is cut short or damaged"));
    }
    let span = table_at - data;
    r.seek(SeekFrom::Start(table_at + 4))?;
    // Every chunk holds at least one whole point; one more for an empty last entry.
    if u32_at(&mut r)? > span / record + 1 {
        return Err(damaged("the chunk table claims too many chunks"));
    }
    r.seek(SeekFrom::Start(start))?;
    let table = ChunkTable::read_from(&mut r, &laz).map_err(|e| damaged(&e.to_string()))?;
    let bytes = table
        .as_ref()
        .iter()
        .try_fold(0_u64, |sum, c| sum.checked_add(c.byte_count));
    if bytes != Some(span) {
        return Err(damaged("the chunk table does not match the point data"));
    }

    // Layered chunks (LAS 1.4) name the size of every layer, and the reader allocates
    // it: each must add up to the chunk's size.
    let mut layers = 0_u64;
    if layered {
        for item in laz.items() {
            layers += match item.item_type() {
                LazItemType::Point14 => 9,
                LazItemType::RGB14 | LazItemType::WavePacket14 => 1,
                LazItemType::RGBNIR14 => 2,
                LazItemType::Byte14(count) => u64::from(count),
                _ => return Err(damaged("unsupported point item")),
            };
        }
    }
    let variable = laz.uses_variable_size_chunks();
    let chunk_size = u64::from(laz.chunk_size());
    let mut held = 0_u64;
    let mut at = data;
    for chunk in table.as_ref() {
        let mut count = if variable {
            chunk.point_count
        } else {
            chunk_size
        };
        if layered && chunk.byte_count > 0 {
            let head = record + 4 + 4 * layers;
            if head > chunk.byte_count {
                return Err(damaged("chunk too small"));
            }
            r.seek(SeekFrom::Start(at + record))?;
            let stored = u32_at(&mut r)?;
            let mut total = head;
            for _ in 0..layers {
                total = total.saturating_add(u32_at(&mut r)?);
            }
            if total != chunk.byte_count {
                return Err(damaged("layer sizes do not add up to the chunk"));
            }
            count = count.min(stored);
        }
        if chunk.byte_count > 0 {
            held = held.saturating_add(count);
        }
        at += chunk.byte_count;
    }
    // Sequential chunks do not name their points, so a count that is only a little
    // too high within the last chunk cannot be seen here.
    if held < points {
        return Err(ImportError::Truncated {
            expected: points,
            got: held,
        });
    }
    Ok(())
}
