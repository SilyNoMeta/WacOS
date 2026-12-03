use super::project::byte_count;

pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub offset: (u32, u32),
}

fn paste(dst: &mut Canvas, src: &[u8], width: u32, at: (u32, u32), blend: bool) {
    let stride = width as usize * 4;
    for (y, row) in src.chunks_exact(stride).enumerate() {
        let start = ((y + at.1 as usize) * dst.width as usize + at.0 as usize) * 4;
        let output = &mut dst.pixels[start..start + stride];
        if blend {
            for (bottom, top) in output.chunks_exact_mut(4).zip(row.chunks_exact(4)) {
                let remainder = 255 - u16::from(top[3]);
                for channel in 0..4 {
                    let mixed = u16::from(top[channel])
                        + (u16::from(bottom[channel]) * remainder + 127) / 255;
                    bottom[channel] = mixed.min(255) as u8;
                }
            }
        } else {
            output.copy_from_slice(row);
        }
    }
}

pub fn background(
    src: &[u8],
    width: u32,
    height: u32,
    padding: u32,
    aspect: (u32, u32),
    color: [u8; 4],
) -> Option<Canvas> {
    let (mut output_w, mut output_h) = (
        width.checked_add(2 * padding)?,
        height.checked_add(2 * padding)?,
    );
    let (aspect_w, aspect_h) = aspect;
    if aspect_w != 0 && aspect_h != 0 {
        if u64::from(output_w) * u64::from(aspect_h) < u64::from(output_h) * u64::from(aspect_w) {
            output_w = u32::try_from(
                (u64::from(output_h) * u64::from(aspect_w)).div_ceil(u64::from(aspect_h)),
            )
            .ok()?;
        } else {
            output_h = u32::try_from(
                (u64::from(output_w) * u64::from(aspect_h)).div_ceil(u64::from(aspect_w)),
            )
            .ok()?;
        }
    }
    let bytes = byte_count(output_w, output_h)?;
    let offset = ((output_w - width) / 2, (output_h - height) / 2);
    let mut dst = Canvas {
        width: output_w,
        height: output_h,
        pixels: vec![0; bytes],
        offset,
    };
    for pixel in dst.pixels.chunks_exact_mut(4) {
        pixel.copy_from_slice(&color);
    }
    paste(&mut dst, src, width, offset, true);
    Some(dst)
}

pub fn combine(
    first: (&[u8], u32, u32),
    second: (&[u8], u32, u32),
    vertical: bool,
) -> Option<Canvas> {
    let (p0, w0, h0) = first;
    let (p1, w1, h1) = second;
    let (width, height, offset, other) = if vertical {
        let width = w0.max(w1);
        (
            width,
            h0.checked_add(h1)?,
            ((width - w0) / 2, 0),
            ((width - w1) / 2, h0),
        )
    } else {
        let height = h0.max(h1);
        (
            w0.checked_add(w1)?,
            height,
            (0, (height - h0) / 2),
            (w0, (height - h1) / 2),
        )
    };
    let bytes = byte_count(width, height)?;
    let mut dst = Canvas {
        width,
        height,
        pixels: vec![0; bytes],
        offset,
    };
    paste(&mut dst, p0, w0, offset, false);
    paste(&mut dst, p1, w1, other, false);
    Some(dst)
}

pub fn flip(pixels: &mut [u8], width: u32, height: u32, vertical: bool) {
    let width = width as usize;
    let height = height as usize;
    if vertical {
        let stride = width * 4;
        for row in 0..height / 2 {
            let from = row * stride;
            let to = (height - 1 - row) * stride;
            let (top, bottom) = pixels.split_at_mut(to);
            top[from..from + stride].swap_with_slice(&mut bottom[..stride]);
        }
    } else {
        for row in pixels.chunks_exact_mut(width * 4) {
            for x in 0..width / 2 {
                let from = x * 4;
                let to = (width - 1 - x) * 4;
                let (left, right) = row.split_at_mut(to);
                left[from..from + 4].swap_with_slice(&mut right[..4]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composition_centers_images_and_retains_background_alpha() {
        let gray = [64, 64, 64, 128];
        let white = [255; 4];
        let composed = combine((&gray, 1, 1), (&white, 1, 1), false).unwrap();
        assert_eq!((composed.width, composed.height), (2, 1));
        assert_eq!(composed.pixels, [gray, white].concat());
        let background = background(&gray, 1, 1, 1, (4, 3), white).unwrap();
        assert_eq!(
            (background.width, background.height, background.offset),
            (4, 3, (1, 1))
        );
        assert_eq!(background.pixels[20..24], [191, 191, 191, 255]);
        let mut pixels = composed.pixels;
        flip(&mut pixels, 2, 1, false);
        assert_eq!(pixels, [white, gray].concat());
    }
}
