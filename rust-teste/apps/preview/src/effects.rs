use super::{canvas, project::Layer, rf, RectF};

pub struct Patch {
    pub bounds: RectF,
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

pub fn highlight_width(source: &[u8], width: u32, height: u32, x: i32, y: i32) -> f32 {
    let (width, height) = (width as i32, height as i32);
    if source.is_empty() || width < 24 || height < 12 {
        return 16.0;
    }
    let left = (x - 34).clamp(0, width - 2);
    let right = (x + 48).clamp(left + 1, width - 1);
    let top = (y - 24).clamp(0, height - 1);
    let bottom = (y + 24).clamp(top, height - 1);
    let intensity = |x: i32, y: i32| {
        let p = &source[((y * width + x) * 4) as usize..];
        (i32::from(p[0]) + 2 * i32::from(p[1]) + i32::from(p[2])) / 4
    };
    let textlike = |yy| {
        let edges = (left..right)
            .filter(|&xx| (intensity(xx, yy) - intensity(xx + 1, yy)).abs() > 35)
            .count();
        (2..=((right - left) as usize / 2)).contains(&edges)
    };
    let nearest = (top..=bottom)
        .filter(|&row| textlike(row))
        .min_by_key(|row| (row - y).abs());
    if let Some(center) = nearest.filter(|&row| (row - y).abs() <= 7) {
        let min = (top..=center)
            .rev()
            .take_while(|&row| textlike(row))
            .last()
            .unwrap_or(center);
        let max = (center..=bottom)
            .take_while(|&row| textlike(row))
            .last()
            .unwrap_or(center);
        if (3..=32).contains(&(max - min)) {
            return (max - min + 5).clamp(8, 40) as f32;
        }
    }
    16.0
}

pub fn patch(
    source: &[u8],
    width: u32,
    height: u32,
    selection: RectF,
    blur: bool,
    layers: &[Layer],
) -> Option<Patch> {
    let len = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if source.len() != len {
        return None;
    }
    let left = selection.left.floor().clamp(0.0, width as f32) as u32;
    let top = selection.top.floor().clamp(0.0, height as f32) as u32;
    let right = selection.right.ceil().clamp(0.0, width as f32) as u32;
    let bottom = selection.bottom.ceil().clamp(0.0, height as f32) as u32;
    if left >= right || top >= bottom {
        return None;
    }
    let bounds = rf(left as f32, top as f32, right as f32, bottom as f32);
    let extent = (right - left, bottom - top);
    let step = (if blur { 5 } else { 14 }).max(extent.0.max(extent.1).div_ceil(480));
    let cols = extent.0.div_ceil(step);
    let rows = extent.1.div_ceil(step);
    let mut pixels = Vec::with_capacity((cols * rows * 4) as usize);

    for row in 0..rows {
        for col in 0..cols {
            let x0 = left + col * extent.0 / cols;
            let x1 = left + (col + 1) * extent.0 / cols;
            let y0 = top + row * extent.1 / rows;
            let y1 = top + (row + 1) * extent.1 / rows;
            let mut sum = [0u64; 3];
            let count = u64::from(x1 - x0) * u64::from(y1 - y0);
            for y in y0..y1 {
                for x in x0..x1 {
                    let at = (y as usize * width as usize + x as usize) * 4;
                    let mut bgra: [u8; 4] = source[at..at + 4].try_into().unwrap();
                    for pixel in layers.iter().filter_map(|layer| layer.at(x, y)) {
                        canvas::blend_pixel(&mut bgra, &pixel);
                    }
                    // Input is premultiplied. Composite over white to make the
                    // effect itself opaque, including on translucent images.
                    for channel in 0..3 {
                        sum[channel] += u64::from(bgra[channel].saturating_add(255 - bgra[3]));
                    }
                }
            }
            pixels.extend(sum.map(|value| (value / count) as u8));
            pixels.push(255);
        }
    }

    if blur {
        let grid = pixels.clone();
        let stride = cols as usize * 4;
        for row in 0..rows {
            let y0 = row.saturating_sub(2);
            let y1 = (row + 3).min(rows);
            for col in 0..cols {
                let x0 = col.saturating_sub(2);
                let x1 = (col + 3).min(cols);
                let mut sum = [0u32; 3];
                let count = (x1 - x0) * (y1 - y0);
                for y in y0..y1 {
                    let from = y as usize * stride + x0 as usize * 4;
                    let to = y as usize * stride + x1 as usize * 4;
                    for bgra in grid[from..to].chunks_exact(4) {
                        for channel in 0..3 {
                            sum[channel] += u32::from(bgra[channel]);
                        }
                    }
                }
                let index = row as usize * stride + col as usize * 4;
                pixels[index..index + 3].copy_from_slice(&sum.map(|value| (value / count) as u8));
            }
        }
    }
    Some(Patch {
        bounds,
        width: cols,
        height: rows,
        bgra: pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_selected_pixels_contribute_to_opaque_effects() {
        let mut pixels = vec![0; 32 * 24 * 4];
        for y in 0..24 {
            for x in 0..32 {
                let pixel = if (8..24).contains(&x) && (6..18).contains(&y) {
                    [0, 0, 127, 127]
                } else {
                    [255, 0, 0, 255]
                };
                let k = (y * 32 + x) * 4;
                pixels[k..k + 4].copy_from_slice(&pixel);
            }
        }
        let bounds = rf(8.0, 6.0, 24.0, 18.0);
        for blur in [false, true] {
            let output = patch(&pixels, 32, 24, bounds, blur, &[]).unwrap();
            assert!(output
                .bgra
                .chunks_exact(4)
                .all(|p| p == [128, 128, 255, 255]));
        }
        assert!(patch(&pixels, 32, 24, rf(26.0, 16.0, 23.0, 18.0), false, &[]).is_none());
    }
}
