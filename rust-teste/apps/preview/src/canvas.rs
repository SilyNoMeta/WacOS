use super::project::byte_count;

pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub offset: (u32, u32),
}

pub fn blend_pixel(bottom: &mut [u8], top: &[u8]) {
    let remainder = 255 - u16::from(top[3]);
    for channel in 0..4 {
        let mixed = u16::from(top[channel]) + (u16::from(bottom[channel]) * remainder + 127) / 255;
        bottom[channel] = mixed.min(255) as u8;
    }
}

pub fn rotate_clockwise(pixels: &[u8], width: u32, height: u32) -> Vec<u8> {
    let (width, height) = (width as usize, height as usize);
    let mut turned = vec![0; pixels.len()];
    for y in 0..height {
        for x in 0..width {
            let source = (y * width + x) * 4;
            let target = (x * height + height - 1 - y) * 4;
            turned[target..target + 4].copy_from_slice(&pixels[source..source + 4]);
        }
    }
    turned
}

fn paste(dst: &mut Canvas, src: &[u8], width: u32, at: (u32, u32), blend: bool) {
    let stride = width as usize * 4;
    for (y, row) in src.chunks_exact(stride).enumerate() {
        let start = ((y + at.1 as usize) * dst.width as usize + at.0 as usize) * 4;
        let output = &mut dst.pixels[start..start + stride];
        if blend {
            for (bottom, top) in output.chunks_exact_mut(4).zip(row.chunks_exact(4)) {
                blend_pixel(bottom, top);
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
    image: Option<(&[u8], u32, u32)>,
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
    if let Some((image, width, height)) = image {
        let scale = (output_w as f64 / width as f64).max(output_h as f64 / height as f64);
        let left = (width as f64 - output_w as f64 / scale) / 2.0;
        let top = (height as f64 - output_h as f64 / scale) / 2.0;
        for y in 0..output_h {
            let sy = (top + (y as f64 + 0.5) / scale)
                .floor()
                .clamp(0.0, height as f64 - 1.0) as usize;
            for x in 0..output_w {
                let sx = (left + (x as f64 + 0.5) / scale)
                    .floor()
                    .clamp(0.0, width as f64 - 1.0) as usize;
                let src = (sy * width as usize + sx) * 4;
                let dst_at = (y as usize * output_w as usize + x as usize) * 4;
                blend_pixel(&mut dst.pixels[dst_at..dst_at + 4], &image[src..src + 4]);
            }
        }
    }
    paste(&mut dst, src, width, offset, true);
    Some(dst)
}

pub fn alpha_bounds(pixels: &[u8], width: u32, height: u32) -> Option<(u32, u32, u32, u32)> {
    let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
    for (y, row) in pixels.chunks_exact(width as usize * 4).enumerate() {
        let Some(first) = row.chunks_exact(4).position(|p| p[3] != 0) else {
            continue;
        };
        let last = row.chunks_exact(4).rposition(|p| p[3] != 0).unwrap();
        left = left.min(first as u32);
        right = right.max(last as u32 + 1);
        top = top.min(y as u32);
        bottom = bottom.max(y as u32 + 1);
    }
    (left < right && top < bottom).then_some((left, top, right, bottom))
}

pub fn auto_color(pixels: &[u8]) -> u32 {
    let mut groups = [(0u32, [0u32; 3]); 512];
    let step = (pixels.len() / 4 / 24_000).max(1);
    for pixel in pixels
        .chunks_exact(4)
        .step_by(step)
        .filter(|pixel| pixel[3] > 240)
    {
        let [b, g, r] = [pixel[0], pixel[1], pixel[2]];
        let extent = u32::from(b.max(g).max(r) - b.min(g).min(r));
        let weight = 1 + extent / 12;
        let index = usize::from(b / 32) + usize::from(g / 32) * 8 + usize::from(r / 32) * 64;
        let (count, sums) = &mut groups[index];
        *count += weight;
        for (sum, color) in sums.iter_mut().zip([r, g, b]) {
            *sum += u32::from(color) * weight;
        }
    }
    let Some((count, sums)) = groups
        .into_iter()
        .max_by_key(|(count, _)| *count)
        .filter(|(count, _)| *count > 0)
    else {
        return 0xECE8E0;
    };
    let [r, g, b] = sums.map(|sum| ((sum / count) * 3 + 255 * 2) / 5);
    r | (g << 8) | (b << 16)
}

pub fn crop_pixels(pixels: &[u8], width: u32, bounds: (u32, u32, u32, u32)) -> Vec<u8> {
    let (left, top, right, bottom) = bounds;
    let mut result = Vec::with_capacity(((right - left) * (bottom - top) * 4) as usize);
    for y in top..bottom {
        let from = (y * width + left) as usize * 4;
        let to = (y * width + right) as usize * 4;
        result.extend_from_slice(&pixels[from..to]);
    }
    result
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
        let background = background(&gray, 1, 1, 1, (4, 3), white, None).unwrap();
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
