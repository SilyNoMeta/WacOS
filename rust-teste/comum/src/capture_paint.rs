//! DirectWrite and Direct2D composition for window-backed Capture controls.
use std::cell::RefCell;
use std::collections::BTreeMap;

use crate::windows::Win32::Foundation::{COLORREF, RECT};
use crate::windows::Win32::Graphics::{
    Direct2D::Common::*, Direct2D::*, DirectWrite::*, Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
    Gdi::HDC,
};
use crate::{ell, pt, rf, rgb, rr, w};

#[derive(Default)]
struct Resources {
    factory: Option<ID2D1Factory>,
    write: Option<IDWriteFactory>,
    family: Option<&'static str>,
    fonts: BTreeMap<String, BTreeMap<(u32, i32), IDWriteTextFormat>>,
}

thread_local! {
    static RESOURCES: RefCell<Resources> = RefCell::new(Resources::default());
}

pub fn release_resources() {
    RESOURCES.with_borrow_mut(|resources| *resources = Resources::default());
}

pub struct Paint<'a> {
    pub width: f32,
    pub height: f32,
    factory: &'a ID2D1Factory,
    family: &'a str,
    display: Option<(&'a str, f32)>,
    target: &'a ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    fonts: &'a mut BTreeMap<String, BTreeMap<(u32, i32), IDWriteTextFormat>>,
    write: &'a IDWriteFactory,
}

pub const LEFT: DWRITE_TEXT_ALIGNMENT = DWRITE_TEXT_ALIGNMENT_LEADING;
pub const CENTER: DWRITE_TEXT_ALIGNMENT = DWRITE_TEXT_ALIGNMENT_CENTER;
pub const RIGHT: DWRITE_TEXT_ALIGNMENT = DWRITE_TEXT_ALIGNMENT_TRAILING;

pub fn draw(dc: HDC, area: RECT, scale: f32, render: impl FnOnce(&mut Paint<'_>)) {
    draw_with_fonts(dc, area, scale, "", None, render)
}

pub fn draw_with_fonts(
    dc: HDC,
    area: RECT,
    scale: f32,
    family: &str,
    display: Option<(&str, f32)>,
    render: impl FnOnce(&mut Paint<'_>),
) {
    if area.right <= area.left || area.bottom <= area.top {
        return;
    }
    RESOURCES.with_borrow_mut(|resources| unsafe {
        if resources.factory.is_none() {
            resources.factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok();
        }
        let Some(factory) = resources.factory.as_ref() else {
            return;
        };
        // The paint DC belongs to one native paint message. Release its target before that DC disappears.
        let Ok(target) = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            ..Default::default()
        }) else {
            return;
        };
        if resources.write.is_none() {
            resources.write = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok();
        }
        let Some(write) = resources.write.as_ref() else {
            return;
        };
        let family = if family.is_empty() {
            *resources.family.get_or_insert_with(|| crate::app2d::resolve_family(write))
        } else {
            family
        };
        if target.BindDC(dc, &area).is_err() {
            return;
        }
        let Ok(brush) = target.CreateSolidColorBrush(&rgb(0, 0, 0, 1.0), None) else {
            return;
        };
        target.SetDpi(scale * 96.0, scale * 96.0);
        target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        target.BeginDraw();
        let mut paint = Paint {
            width: (area.right - area.left) as f32 / scale,
            height: (area.bottom - area.top) as f32 / scale,
            factory,
            family,
            display,
            target: &target,
            brush,
            fonts: &mut resources.fonts,
            write,
        };
        render(&mut paint);
        let _ = target.EndDraw(None, None);
    });
}

fn color(ink: COLORREF) -> D2D1_COLOR_F {
    rgb(
        (ink.0 & 255) as i32,
        ((ink.0 >> 8) & 255) as i32,
        ((ink.0 >> 16) & 255) as i32,
        1.0,
    )
}

impl Paint<'_> {
    pub fn bitmap(&self, width: u32, height: u32, bgra: &[u8], source: D2D_RECT_F) {
        let Some(pitch) = width.checked_mul(4).filter(|pitch| *pitch > 0) else {
            return;
        };
        let required = (pitch as usize).checked_mul(height as usize);
        if height == 0 || !required.is_some_and(|size| size <= bgra.len()) {
            return;
        }
        unsafe {
            if let Ok(bitmap) = self.target.CreateBitmap(
                D2D_SIZE_U { width, height },
                Some(bgra.as_ptr().cast()),
                pitch,
                &D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                },
            ) {
                self.target.DrawBitmap(
                    &bitmap,
                    Some(&rf(0.0, 0.0, self.width, self.height)),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    Some(&source),
                );
            }
        }
    }

    pub fn clear(&self, ink: COLORREF) {
        unsafe {
            self.target.Clear(Some(&color(ink)));
        }
    }

    pub fn box_fill(&self, area: D2D_RECT_F, radius: f32, ink: COLORREF) {
        unsafe {
            self.brush.SetColor(&color(ink));
            self.target
                .FillRoundedRectangle(&rr(area, radius, radius), &self.brush);
        }
    }

    pub fn box_fill_gradient(&self, area: D2D_RECT_F, radius: f32, start: COLORREF, end: COLORREF) {
        if let Some(brush) = self.linear_gradient(
            (area.left, 0.0),
            (area.right, 0.0),
            color(start),
            color(end),
        ) {
            unsafe {
                self.target
                    .FillRoundedRectangle(&rr(area, radius, radius), &brush);
            }
        } else {
            self.box_fill(area, radius, start);
        }
    }

    pub fn frame(&self, area: D2D_RECT_F, radius: f32, ink: COLORREF, width: f32) {
        unsafe {
            self.brush.SetColor(&color(ink));
            self.target
                .DrawRoundedRectangle(&rr(area, radius, radius), &self.brush, width, None);
        }
    }

    pub fn ellipse(&self, x: f32, y: f32, radius: f32, ink: COLORREF, stroke: Option<f32>) {
        unsafe {
            self.brush.SetColor(&color(ink));
            let bounds = ell(pt(x, y), radius, radius);
            if let Some(width) = stroke {
                self.target.DrawEllipse(&bounds, &self.brush, width, None);
            } else {
                self.target.FillEllipse(&bounds, &self.brush);
            }
        }
    }

    pub fn line(&self, a: (f32, f32), b: (f32, f32), ink: COLORREF, width: f32) {
        unsafe {
            self.brush.SetColor(&color(ink));
            self.target
                .DrawLine(pt(a.0, a.1), pt(b.0, b.1), &self.brush, width, None);
        }
    }

    fn path(&self, points: &[(f32, f32)], closed: bool) -> Option<ID2D1PathGeometry> {
        let (&(x, y), remaining) = points.split_first()?;
        unsafe {
            let path = self.factory.CreatePathGeometry().ok()?;
            let sink = path.Open().ok()?;
            sink.BeginFigure(
                pt(x, y),
                if closed {
                    D2D1_FIGURE_BEGIN_FILLED
                } else {
                    D2D1_FIGURE_BEGIN_HOLLOW
                },
            );
            let remaining: Vec<_> = remaining.iter().map(|&(x, y)| pt(x, y)).collect();
            sink.AddLines(&remaining);
            sink.EndFigure(if closed {
                D2D1_FIGURE_END_CLOSED
            } else {
                D2D1_FIGURE_END_OPEN
            });
            sink.Close().ok()?;
            Some(path)
        }
    }

    pub fn outline(
        &self,
        points: &[(f32, f32)],
        closed: bool,
        ink: COLORREF,
        opacity: f32,
        width: f32,
    ) {
        let Some(path) = self.path(points, closed) else {
            return;
        };
        let mut ink = color(ink);
        ink.a = opacity;
        unsafe {
            self.brush.SetColor(&ink);
            self.target.DrawGeometry(&path, &self.brush, width, None);
        }
    }

    pub fn area_gradient(
        &self,
        points: &[(f32, f32)],
        vertical: (f32, f32),
        ink: COLORREF,
        opacity: (f32, f32),
    ) {
        let Some(path) = self.path(points, true) else {
            return;
        };
        let mut top = color(ink);
        top.a = opacity.0;
        let mut bottom = top;
        bottom.a = opacity.1;
        if let Some(brush) = self.linear_gradient((0.0, vertical.0), (0.0, vertical.1), top, bottom)
        {
            unsafe { self.target.FillGeometry(&path, &brush, None) };
        }
    }

    fn linear_gradient(
        &self,
        start: (f32, f32),
        end: (f32, f32),
        first: D2D1_COLOR_F,
        last: D2D1_COLOR_F,
    ) -> Option<ID2D1LinearGradientBrush> {
        unsafe {
            let stops = self
                .target
                .CreateGradientStopCollection(
                    &[
                        D2D1_GRADIENT_STOP {
                            position: 0.0,
                            color: first,
                        },
                        D2D1_GRADIENT_STOP {
                            position: 1.0,
                            color: last,
                        },
                    ],
                    D2D1_GAMMA_2_2,
                    D2D1_EXTEND_MODE_CLAMP,
                )
                .ok()?;
            self.target
                .CreateLinearGradientBrush(
                    &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: pt(start.0, start.1),
                        endPoint: pt(end.0, end.1),
                    },
                    None,
                    &stops,
                )
                .ok()
        }
    }

    fn font(
        &mut self,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        icon: bool,
    ) -> Option<IDWriteTextFormat> {
        let family = if icon {
            "Segoe MDL2 Assets"
        } else {
            self.display
                .filter(|&(_, min_size)| size >= min_size)
                .map_or(self.family, |(family, _)| family)
        };
        let key = (size.to_bits(), weight.0);
        if let Some(format) = self.fonts.get(family).and_then(|fonts| fonts.get(&key)) {
            return Some(format.clone());
        }
        let format = crate::cjk::format(
            self.write,
            family,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            size,
            crate::idioma::locale(),
        )?;
        unsafe {
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let ellipsis = self.write.CreateEllipsisTrimmingSign(&format).ok();
            let _ = format.SetTrimming(
                &DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                },
                ellipsis.as_ref(),
            );
        }
        self.fonts.entry(family.to_owned()).or_default().insert(key, format.clone());
        Some(format)
    }

    pub fn label_width(&mut self, label: &str, size: f32) -> f32 {
        self.label_width_with_weight(label, size, DWRITE_FONT_WEIGHT_NORMAL)
    }

    pub fn label_width_with_weight(
        &mut self,
        label: &str,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
    ) -> f32 {
        let Some(format) = self.font(size, weight, false) else {
            return 0.0;
        };
        unsafe {
            let Ok(layout) = self.write.CreateTextLayout(&w(label), &format, 4096.0, 60.0) else {
                return 0.0;
            };
            let mut metrics = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut metrics);
            metrics.widthIncludingTrailingWhitespace
        }
    }

    pub fn label(
        &mut self,
        label: &str,
        area: D2D_RECT_F,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        ink: COLORREF,
        alignment: DWRITE_TEXT_ALIGNMENT,
    ) {
        self.draw_text(label, area, size, weight, ink, alignment, false);
    }

    pub fn icon(&mut self, symbol: &str, area: D2D_RECT_F, size: f32, ink: COLORREF) {
        self.draw_text(
            symbol,
            area,
            size,
            DWRITE_FONT_WEIGHT_NORMAL,
            ink,
            CENTER,
            true,
        );
    }

    fn draw_text(
        &mut self,
        label: &str,
        area: D2D_RECT_F,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        ink: COLORREF,
        alignment: DWRITE_TEXT_ALIGNMENT,
        icon: bool,
    ) {
        let Some(format) = self.font(size, weight, icon) else {
            return;
        };
        unsafe {
            let _ = format.SetTextAlignment(alignment);
            self.brush.SetColor(&color(ink));
            self.target.DrawText(
                &w(label),
                &format,
                &area,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    pub fn target_icon(&self, target: usize, x: f32, y: f32, ink: COLORREF, scale: f32) {
        let line = |x1: f32, y1: f32, x2: f32, y2: f32| {
            self.line(
                (x + scale * x1, y + scale * y1),
                (x + scale * x2, y + scale * y2),
                ink,
                1.5 * scale,
            )
        };
        let outline = |x1: f32, y1: f32, x2: f32, y2: f32| {
            self.frame(
                rf(
                    x + scale * x1,
                    y + scale * y1,
                    x + scale * x2,
                    y + scale * y2,
                ),
                scale * 2.0,
                ink,
                1.5 * scale,
            )
        };
        match target {
            0 => {
                outline(-11.0, -9.0, 11.0, 6.0);
                line(0.0, 6.0, 0.0, 10.0);
                line(-5.0, 10.0, 5.0, 10.0);
            }
            1 => {
                line(-5.0, -10.0, 11.0, -10.0);
                line(11.0, -10.0, 11.0, 5.0);
                outline(-11.0, -6.0, 8.0, 10.0);
            }
            2 => {
                for edge in [-9.0, 9.0] {
                    for (a, b) in [(-9.0, -5.0), (-2.0, 2.0), (5.0, 9.0)] {
                        line(a, edge, b, edge);
                        line(edge, a, edge, b);
                    }
                }
            }
            _ => {
                self.ellipse(x, y, 8.0 * scale, ink, Some(1.5 * scale));
                line(0.0, -4.5, 0.0, 0.0);
                line(0.0, 0.0, 3.5, 2.5);
            }
        }
    }
}
