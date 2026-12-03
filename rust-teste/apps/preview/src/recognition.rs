use comum::windows::core::Result;
use comum::windows::Storage::Streams::DataWriter;
use comum::windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;

#[derive(Clone, Copy)]
pub enum Kind {
    Text,
    Qr,
}

pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

pub fn read_capture(mut source: impl std::io::Read) -> std::io::Result<Image> {
    let mut size = [0; 8];
    source.read_exact(&mut size)?;
    let width = u32::from_le_bytes(size[..4].try_into().unwrap());
    let height = u32::from_le_bytes(size[4..].try_into().unwrap());
    let len = super::project::byte_count(width, height)
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidData))?;
    let mut pixels = vec![0; len];
    source.read_exact(&mut pixels)?;
    Ok(Image {
        width,
        height,
        pixels,
    })
}

impl Image {
    fn reduce(self, limit: u32) -> Self {
        let longest = self.width.max(self.height);
        if longest <= limit || limit == 0 {
            return self;
        }
        let scaled = |size| (u64::from(size) * u64::from(limit) / u64::from(longest)).max(1) as u32;
        let width = scaled(self.width);
        let height = scaled(self.height);
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            let from_y = (u64::from(y) * u64::from(self.height) / u64::from(height)) as usize;
            for x in 0..width {
                let from_x = (u64::from(x) * u64::from(self.width) / u64::from(width)) as usize;
                let start = (from_y * self.width as usize + from_x) * 4;
                pixels.extend_from_slice(&self.pixels[start..start + 4]);
            }
        }
        Self {
            width,
            height,
            pixels,
        }
    }
}

fn recognize_text(image: Image) -> Result<String> {
    let apartment = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let _ = apartment;
    let recognized = (|| {
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
        let image = image.reduce(OcrEngine::MaxImageDimension()?);
        let writer = DataWriter::new()?;
        writer.WriteBytes(&image.pixels)?;
        let buffer = writer.DetachBuffer()?;
        let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &buffer,
            BitmapPixelFormat::Bgra8,
            image.width as i32,
            image.height as i32,
            BitmapAlphaMode::Ignore,
        )?;
        let result = engine.RecognizeAsync(&bitmap)?.get()?;
        let lines = result.Lines()?;
        let text = (0..lines.Size()?)
            .filter_map(|index| lines.GetAt(index).ok()?.Text().ok())
            .map(|line| line.to_string_lossy())
            .collect::<Vec<_>>()
            .join("\r\n");
        Ok(text)
    })();
    unsafe { CoUninitialize() };
    recognized
}

fn scan_qr(image: Image) -> String {
    let image = image.reduce(4096);
    let gray: Vec<_> = image
        .pixels
        .chunks_exact(4)
        .map(|p| ((u32::from(p[2]) * 77 + u32::from(p[1]) * 150 + u32::from(p[0]) * 29) >> 8) as u8)
        .collect();
    let mut decoder = quircs::Quirc::default();
    let decoded = decoder
        .identify(image.width as usize, image.height as usize, &gray)
        .filter_map(|code| code.ok()?.decode().ok())
        .filter(|data| !data.payload.is_empty())
        .map(|data| match String::from_utf8(data.payload) {
            Ok(text) => text,
            Err(error) => error
                .as_bytes()
                .iter()
                .map(|byte| format!("{byte:02X}"))
                .collect::<Vec<_>>()
                .join(" "),
        })
        .collect::<Vec<_>>();
    decoded.join("\r\n")
}

pub fn evaluate(kind: Kind, image: Image) -> Result<String> {
    match kind {
        Kind::Text => recognize_text(image),
        Kind::Qr => Ok(scan_qr(image)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_decoder_only_returns_the_payload() {
        // Version 1 QR encoding WacOS-QR-Test, expanded to include the quiet zone.
        let modules = [
            "#######..#.##.#######",
            "#.....#..###..#.....#",
            "#.###.#.##.##.#.###.#",
            "#.###.#..#.#..#.###.#",
            "#.###.#...#.#.#.###.#",
            "#.....#.....#.#.....#",
            "#######.#.#.#.#######",
            "........##.##........",
            "###.########.##...#..",
            "#..#....#..#.#...#.##",
            ".#.#######..#..######",
            "..#.#...#..#.#......#",
            "#..#.##....##...#..##",
            "........#...#.#..#...",
            "#######.##.#######.##",
            "#.....#.#.#.#........",
            "#.###.#.#.#.####..##.",
            "#.###.#.....#..##.##.",
            "#.###.#.#.###.#.##..#",
            "#.....#.##......#..#.",
            "#######.#####...#####",
        ];
        let scale = 5;
        let size = 29 * scale;
        let mut pixels = vec![255; size * size * 4];
        for (row, line) in modules.iter().enumerate() {
            assert_eq!(line.len(), 21);
            for (col, value) in line.bytes().enumerate().filter(|(_, c)| *c == b'#') {
                assert_eq!(value, b'#');
                for y in (row + 4) * scale..(row + 5) * scale {
                    for x in (col + 4) * scale..(col + 5) * scale {
                        pixels[(y * size + x) * 4..(y * size + x) * 4 + 3].fill(0);
                    }
                }
            }
        }
        let image = Image {
            width: size as u32,
            height: size as u32,
            pixels,
        };
        assert_eq!(evaluate(Kind::Qr, image).unwrap(), "WacOS-QR-Test");
    }

    #[test]
    #[ignore = "requires an installed Windows OCR engine with English recognition"]
    fn native_ocr_reads_synthetic_text() {
        let definitions = [
            [17u8, 17, 17, 31, 17, 17, 17], // H
            [31, 16, 16, 30, 16, 16, 31],   // E
            [16, 16, 16, 16, 16, 16, 31],   // L
            [16, 16, 16, 16, 16, 16, 31],   // L
            [14, 17, 17, 17, 17, 17, 14],   // O
        ];
        let (width, height) = (400usize, 120usize);
        let mut pixels = vec![255; width * height * 4];
        for (column, glyph) in definitions.iter().enumerate() {
            for (row, bits) in glyph.iter().enumerate() {
                for bit in (0..5).filter(|x| bits & (1 << (4 - x)) != 0) {
                    let top = 25 + row * 9;
                    let left = 25 + column * 60 + bit * 9;
                    for y in top..top + 9 {
                        for x in left..left + 9 {
                            pixels[(y * width + x) * 4..(y * width + x) * 4 + 3].fill(0);
                        }
                    }
                }
            }
        }
        let image = Image {
            width: width as u32,
            height: height as u32,
            pixels,
        };
        assert!(evaluate(Kind::Text, image)
            .unwrap()
            .to_uppercase()
            .contains("HELLO"));
    }
}
