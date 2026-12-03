//! Projet local autonome. Le bitmap source et les annotations restent séparés.
use super::{col, pt, Ann, T_CROP, T_OCR_AREA, T_QR_AREA};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;

const MAGIC: &[u8] = b"WACOS-IMAGE\x01";
const MAX_ANNOTATIONS: u32 = 4096;
const MAX_POINTS: u32 = 1_000_000;
const MAX_TEXT: u32 = 65_536;
pub const MAX_PIXELS: u64 = 64_000_000;

pub struct Project {
    pub width: u32,
    pub height: u32,
    pub dpi: (f64, f64),
    pub source: Vec<u8>,
    pub annotations: Vec<Ann>,
}

pub fn byte_count(width: u32, height: u32) -> Option<usize> {
    let count = u64::from(width) * u64::from(height);
    (count > 0 && count <= MAX_PIXELS && width <= 16_384 && height <= 16_384)
        .then_some(count as usize * 4)
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid WacOS image project")
}

fn read_number<const N: usize>(source: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    source.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn valid_tool(tool: i32) -> bool {
    (0..T_OCR_AREA).contains(&tool) && !matches!(tool, T_CROP | T_QR_AREA)
}

pub fn read(path: &Path) -> io::Result<Project> {
    let mut file = BufReader::new(std::fs::File::open(path)?);
    let mut magic = [0; MAGIC.len()];
    file.read_exact(&mut magic)?;
    if magic != MAGIC {
        return Err(invalid());
    }
    let width = u32::from_le_bytes(read_number(&mut file)?);
    let height = u32::from_le_bytes(read_number(&mut file)?);
    let len = byte_count(width, height).ok_or_else(invalid)?;
    let dpi = (
        f64::from_le_bytes(read_number(&mut file)?),
        f64::from_le_bytes(read_number(&mut file)?),
    );
    if !(1.0..=96_000.0).contains(&dpi.0) || !(1.0..=96_000.0).contains(&dpi.1) {
        return Err(invalid());
    }
    let count = u32::from_le_bytes(read_number(&mut file)?);
    if count > MAX_ANNOTATIONS || (len as u64) > file.get_ref().metadata()?.len() {
        return Err(invalid());
    }
    let mut source = vec![0; len];
    file.read_exact(&mut source)?;
    let mut annotations = Vec::with_capacity(count as usize);
    let mut remaining = MAX_POINTS;
    for _ in 0..count {
        let tool = i32::from_le_bytes(read_number(&mut file)?);
        if !valid_tool(tool) {
            return Err(invalid());
        }
        let mut color = [0; 4];
        file.read_exact(&mut color)?;
        let [r, g, b, a] = color.map(|channel| channel as f32 / 255.0);
        let point_count = u32::from_le_bytes(read_number(&mut file)?);
        let text_len = u32::from_le_bytes(read_number(&mut file)?);
        if point_count == 0 || point_count > remaining || text_len > MAX_TEXT {
            return Err(invalid());
        }
        remaining -= point_count;
        let mut pts = Vec::with_capacity(point_count as usize);
        for _ in 0..point_count {
            let x = f32::from_le_bytes(read_number(&mut file)?);
            let y = f32::from_le_bytes(read_number(&mut file)?);
            if !(-1_000_000.0..=1_000_000.0).contains(&x)
                || !(-1_000_000.0..=1_000_000.0).contains(&y)
            {
                return Err(invalid());
            }
            pts.push(pt(x, y));
        }
        let mut text = vec![0; text_len as usize];
        file.read_exact(&mut text)?;
        annotations.push(Ann {
            page: 0,
            tool,
            col: col(r, g, b, a),
            pts,
            text: String::from_utf8(text).map_err(|_| invalid())?,
        });
    }
    Ok(Project {
        width,
        height,
        dpi,
        source,
        annotations,
    })
}

pub fn write(
    path: &Path,
    width: u32,
    height: u32,
    dpi: (f64, f64),
    pixels: &[u8],
    annotations: &[Ann],
) -> io::Result<()> {
    if byte_count(width, height) != Some(pixels.len())
        || annotations.len() > MAX_ANNOTATIONS as usize
        || annotations.iter().map(|an| an.pts.len()).sum::<usize>() > MAX_POINTS as usize
    {
        return Err(invalid());
    }
    let stamp = std::time::UNIX_EPOCH
        .elapsed()
        .map_err(io::Error::other)?
        .as_nanos();
    let temporary = path.with_extension(format!("wacimg.{}-{stamp}.tmp", std::process::id()));
    let file = std::fs::File::create_new(&temporary)?;
    let outcome = (|| {
        let mut target = BufWriter::new(file);
        target.write_all(MAGIC)?;
        target.write_all(&width.to_le_bytes())?;
        target.write_all(&height.to_le_bytes())?;
        target.write_all(&dpi.0.to_le_bytes())?;
        target.write_all(&dpi.1.to_le_bytes())?;
        target.write_all(&(annotations.len() as u32).to_le_bytes())?;
        target.write_all(pixels)?;
        for an in annotations {
            if !valid_tool(an.tool) || an.pts.is_empty() || an.text.len() > MAX_TEXT as usize {
                return Err(invalid());
            }
            target.write_all(&an.tool.to_le_bytes())?;
            target.write_all(
                &[an.col.r, an.col.g, an.col.b, an.col.a]
                    .map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8),
            )?;
            target.write_all(&(an.pts.len() as u32).to_le_bytes())?;
            target.write_all(&(an.text.len() as u32).to_le_bytes())?;
            for point in &an.pts {
                target.write_all(&point.x.to_le_bytes())?;
                target.write_all(&point.y.to_le_bytes())?;
            }
            target.write_all(an.text.as_bytes())?;
        }
        target.flush()?;
        drop(target);
        std::fs::rename(&temporary, path)
    })();
    if outcome.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{T_MASK, T_TEXT};

    #[test]
    fn project_restores_annotations_and_the_original_pixels() {
        let dir = std::env::temp_dir();
        let unique = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let path = dir.join(format!("wacos-project-{unique}.wacimg"));
        let source = [37u8; 64];
        let annotations = [
            Ann {
                page: 0,
                tool: T_TEXT,
                col: col(0.0, 0.0, 0.0, 1.0),
                pts: vec![pt(1.0, 2.0)],
                text: "editable".into(),
            },
            Ann {
                page: 0,
                tool: T_MASK,
                col: col(0.0, 0.0, 0.0, 1.0),
                pts: vec![pt(0.0, 0.0), pt(3.0, 4.0)],
                text: String::new(),
            },
        ];
        write(&path, 4, 4, (144.0, 144.0), &source, &annotations).unwrap();
        let result = read(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(result.source, source);
        assert_eq!(result.dpi, (144.0, 144.0));
        assert_eq!(result.annotations[0].text, "editable");
        assert_eq!(result.annotations[1].pts[1], pt(3.0, 4.0));
    }
}
