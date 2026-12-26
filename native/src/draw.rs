//! Direct2D 将预乘 BGRA 写入复用的 DIB；不截取桌面。
use crate::motion::{Pos, Rect, Size};
use std::{
    mem::{size_of, zeroed},
    ptr::null_mut,
};
use windows::{
    core::{w, Error, Result},
    Foundation::Numerics::Matrix3x2 as Matrix,
    Win32::{
        Foundation::RECT as Bounds,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::HDC as WindowDC,
        },
    },
};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, SIZE},
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::*,
};

pub struct Frame<'a> {
    pub idle_slot: Option<usize>,
    pub size: Size,
    pub rect: [f32; 4],
    pub face: f32,
    pub angle: f32,
    pub paws: [f32; 2],
    pub key: &'a str,
}
// 同一呼吸高度在周期内会重复出现。只缓存静止、无文字的透明画面，
// 按行跳过透明边缘，缓存总量有硬上限，换尺寸时整个释放。
// 每行保留透明边缘内侧的像素。最长的连续不透明区段无需存储 Alpha。
struct Span {
    at: u32,
    left: u16,
    solid: u16,
    right: u16,
}

struct CachedFrame {
    spans: Box<[Span]>,
    edges: Box<[u32]>,
    opaque: Box<[[u8; 3]]>,
    shared_tail: bool,
}
impl CachedFrame {
    fn capture(src: &[u32], width: usize, tail: &[u32]) -> Self {
        let shared_tail = src.ends_with(tail);
        let end = if shared_tail {
            src.len() - tail.len()
        } else {
            src.len()
        };
        let mut spans = Vec::with_capacity(end / width);
        let mut opaque_count = 0;
        let mut edge_count = 0;
        for (y, row) in src[..end].chunks_exact(width).enumerate() {
            let Some(first) = row.iter().position(|p| *p != 0) else {
                continue;
            };
            let end = row.iter().rposition(|p| *p != 0).unwrap() + 1;
            let (mut left, mut solid, mut run) = (0, 0, 0);
            for (i, &p) in row[first..end].iter().enumerate() {
                if p >> 24 == 255 {
                    run += 1;
                    if run > solid {
                        solid = run;
                        left = i + 1 - run;
                    }
                } else {
                    run = 0;
                }
            }
            let right = end - first - left - solid;
            edge_count += left + right;
            opaque_count += solid;
            spans.push(Span {
                at: (y * width + first) as u32,
                left: left as u16,
                solid: solid as u16,
                right: right as u16,
            });
        }
        let mut edges = Vec::with_capacity(edge_count);
        let mut opaque = Vec::with_capacity(opaque_count);
        for s in &spans {
            let start = s.at as usize;
            let a = start + s.left as usize;
            let b = a + s.solid as usize;
            edges.extend_from_slice(&src[start..a]);
            for &p in &src[a..b] {
                let [b, g, r, _] = p.to_le_bytes();
                opaque.push([b, g, r]);
            }
            edges.extend_from_slice(&src[b..b + s.right as usize]);
        }
        Self {
            spans: spans.into_boxed_slice(),
            edges: edges.into_boxed_slice(),
            opaque: opaque.into_boxed_slice(),
            shared_tail,
        }
    }
    fn bytes(&self) -> usize {
        self.spans.len() * size_of::<Span>() + self.edges.len() * 4 + self.opaque.len() * 3
    }
    fn restore(&self, dst: &mut [u32], tail: &[u32]) {
        let end = if self.shared_tail {
            dst.len() - tail.len()
        } else {
            dst.len()
        };
        dst[..end].fill(0);
        if self.shared_tail {
            dst[end..].copy_from_slice(tail);
        }
        let (mut edge, mut rgb) = (0, 0);
        for s in &self.spans {
            let start = s.at as usize;
            let a = start + s.left as usize;
            let b = a + s.solid as usize;
            let right = s.right as usize;
            dst[start..a].copy_from_slice(&self.edges[edge..edge + a - start]);
            edge += a - start;
            for (p, &[b, g, r]) in dst[a..b].iter_mut().zip(&self.opaque[rgb..rgb + b - a]) {
                *p = u32::from_le_bytes([b, g, r, 255]);
            }
            rgb += b - a;
            dst[b..b + right].copy_from_slice(&self.edges[edge..edge + right]);
            edge += right;
        }
    }
}
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    dimensions: Pos,
    pixels: *mut std::ffi::c_void,
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}
impl Surface {
    unsafe fn buffer(&mut self) -> &mut [u32] {
        GdiFlush();
        let (w, h) = self.dimensions;
        std::slice::from_raw_parts_mut(self.pixels.cast(), (w * h) as usize)
    }
    unsafe fn new(dimensions: Pos) -> Result<Self> {
        let (w, h) = dimensions;
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return Err(Error::from_win32());
        }
        let mut pixels = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
        if bitmap.is_null() {
            DeleteDC(dc);
            return Err(Error::from_win32());
        }
        let old = SelectObject(dc, bitmap);
        Ok(Self {
            dc,
            bitmap,
            old,
            dimensions,
            pixels,
        })
    }
    unsafe fn present(&self, hwnd: HWND, (x, y): Pos) -> Result<()> {
        let (cx, cy) = self.dimensions;
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        if UpdateLayeredWindow(
            hwnd,
            null_mut(),
            &POINT { x, y },
            &SIZE { cx, cy },
            self.dc,
            &POINT { x: 0, y: 0 },
            0,
            &blend,
            ULW_ALPHA,
        ) == 0
        {
            return Err(Error::from_win32());
        }
        Ok(())
    }
}

const PIXEL: D2D1_PIXEL_FORMAT = D2D1_PIXEL_FORMAT {
    format: DXGI_FORMAT_B8G8R8A8_UNORM,
    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
};
fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}
fn color(rgb: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 255) as f32 / 255.,
        g: ((rgb >> 8) & 255) as f32 / 255.,
        b: (rgb & 255) as f32 / 255.,
        a: 1.,
    }
}
fn transform(face: f32, width: f32, angle: f32, px: f32, py: f32) -> Matrix {
    let (s, c) = angle.sin_cos();
    Matrix {
        M11: face * c,
        M12: s,
        M21: -face * s,
        M22: c,
        M31: face * (px * (1. - c) + py * s) + if face < 0. { width } else { 0. },
        M32: py * (1. - c) - px * s,
    }
}

struct Layers {
    body: ID2D1Bitmap,
    head: ID2D1Bitmap,
    paws: [ID2D1Bitmap; 2],
}
impl Layers {
    unsafe fn load(rt: &ID2D1DCRenderTarget) -> Result<Self> {
        let mut reader = png::Decoder::new(&include_bytes!("../../cat_soft.png")[..])
            .read_info()
            .expect("cat_soft.png");
        let mut src = vec![0; reader.output_buffer_size()];
        let image = reader.next_frame(&mut src).expect("RGBA");
        assert_eq!(
            (image.width, image.height, image.color_type),
            (631, 600, png::ColorType::Rgba)
        );
        // 每层只分配实际裁切范围。遮罩边缘渐变避免转头和抬爪时出现接缝。
        let layer = |x0: usize, y0: usize, w: usize, h: usize, mask: fn(f32, f32) -> f32| {
            let mut data = Vec::with_capacity(w * h * 4);
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    let i = (y * 631 + x) * 4;
                    let a = src[i + 3] as f32 * mask((x - x0) as f32 + 0.5, (y - y0) as f32 + 0.5);
                    for k in [2, 1, 0] {
                        data.push((src[i + k] as f32 * a / 255.).round() as u8)
                    }
                    data.push(a.round() as u8);
                }
            }
            rt.CreateBitmap(
                D2D_SIZE_U {
                    width: w as u32,
                    height: h as u32,
                },
                Some(data.as_ptr().cast()),
                w as u32 * 4,
                &D2D1_BITMAP_PROPERTIES {
                    pixelFormat: PIXEL,
                    dpiX: 96.,
                    dpiY: 96.,
                },
            )
        };
        fn ramp(x: f32) -> f32 {
            x.clamp(0., 1.)
        }
        fn paw(x: f32, y: f32) -> f32 {
            ramp(y / 60.) * ramp(x / 11.) * ramp((120. - x) / 11.)
        }
        Ok(Self {
            body: layer(0, 0, 631, 600, |x, y| {
                1. - ramp((x - 278.) / 44.) * ramp((180. - y) / 36.)
            })?,
            head: layer(228, 0, 403, 228, |x, y| {
                ramp(x / 50.) * ramp((228. - y) / 48.)
            })?,
            paws: [
                layer(316, 444, 119, 156, paw)?,
                layer(435, 444, 108, 156, |x, y| {
                    paw(x, y) * ramp((108. - x) / 11.)
                })?,
            ],
        })
    }
}

const CACHE_LIMIT: usize = 2800 * 1024;
pub struct Painter {
    tail: Box<[u32]>,
    cache: [Option<CachedFrame>; 17],
    cache_face: f32,
    cache_full: bool,
    target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    layers: Option<Layers>,
    surface: Option<Surface>,
    write: Option<IDWriteFactory>,
}
impl Painter {
    fn cache_bytes(&self) -> usize {
        self.tail.len() * 4
            + self
                .cache
                .iter()
                .flatten()
                .map(CachedFrame::bytes)
                .sum::<usize>()
    }
    pub unsafe fn new() -> Result<Self> {
        let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: PIXEL,
            dpiX: 96.,
            dpiY: 96.,
            ..Default::default()
        })?;
        let brush = target.CreateSolidColorBrush(&color(0), None)?;
        Ok(Self {
            target,
            cache: Default::default(),
            tail: Box::default(),
            cache_face: 1.,
            cache_full: false,
            brush,
            layers: None,
            surface: None,
            write: None,
        })
    }
    unsafe fn prepare(&mut self, dim: Pos) -> Result<()> {
        if self.surface.as_ref().is_none_or(|s| s.dimensions != dim) {
            let s = Surface::new(dim)?;
            self.target.BindDC(
                WindowDC(s.dc),
                &Bounds {
                    left: 0,
                    top: 0,
                    right: dim.0,
                    bottom: dim.1,
                },
            )?;
            self.surface = Some(s);
            self.tail = Box::default();
            self.cache = Default::default();
            self.cache_full = false;
        }
        Ok(())
    }
    unsafe fn begin(&self) {
        self.target.BeginDraw();
        self.target.SetTransform(&transform(1., 0., 0., 0., 0.));
        self.target.Clear(None);
        self.target
            .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
    }
    unsafe fn rounded(&self, bounds: D2D_RECT_F, r: f32, fill: u32, stroke: Option<u32>) {
        let shape = D2D1_ROUNDED_RECT {
            rect: bounds,
            radiusX: r,
            radiusY: r,
        };
        self.brush.SetColor(&color(fill));
        self.target.FillRoundedRectangle(&shape, &self.brush);
        if let Some(line) = stroke {
            self.brush.SetColor(&color(line));
            self.target
                .DrawRoundedRectangle(&shape, &self.brush, 1., None);
        }
    }
    unsafe fn text(
        &mut self,
        text: &str,
        size: f32,
        max: f32,
        bold: bool,
    ) -> Result<(IDWriteTextLayout, f32, f32)> {
        if self.write.is_none() {
            self.write = Some(DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?)
        }
        let factory = self.write.as_ref().unwrap();
        let format = factory.CreateTextFormat(
            w!("Microsoft YaHei"),
            None,
            if bold {
                DWRITE_FONT_WEIGHT_BOLD
            } else {
                DWRITE_FONT_WEIGHT_NORMAL
            },
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("zh-cn"),
        )?;
        format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
        let content: Vec<_> = text.encode_utf16().collect();
        let layout = factory.CreateTextLayout(&content, &format, max, size * 12.)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut m)?;
        let width = (m.widthIncludingTrailingWhitespace.ceil() + 1.).min(max);
        layout.SetMaxWidth(width)?;
        layout.GetMetrics(&mut m)?;
        Ok((layout, width, m.height.ceil()))
    }
    unsafe fn label(&self, x: f32, y: f32, text: &IDWriteTextLayout) {
        self.brush.SetColor(&color(0x483427));
        self.target.DrawTextLayout(
            D2D_POINT_2F { x, y },
            text,
            &self.brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
        );
    }
    pub unsafe fn paint(&mut self, hwnd: HWND, pos: Pos, f: Frame<'_>) -> Result<()> {
        let dim = f.size.window();
        self.prepare(dim)?;
        if let Some(slot) = f.idle_slot {
            if self.cache_face != f.face {
                self.tail = Box::default();
                self.cache = Default::default();
                self.cache_face = f.face;
                self.cache_full = false;
            }
            if let Some(cached) = &self.cache[slot] {
                let s = self.surface.as_mut().unwrap();
                cached.restore(s.buffer(), &self.tail);
                return s.present(hwnd, pos);
            }
        }
        if self.layers.is_none() {
            self.layers = Some(Layers::load(&self.target)?)
        }
        let dpi = f.size.dpi;
        let [x, y, w, h] = f.rect;
        let width = dim.0 as f32;
        let key = if f.key.is_empty() {
            None
        } else {
            Some(self.text(
                f.key,
                (h * 0.13).clamp(11. * dpi, 24. * dpi),
                width - 12. * dpi,
                true,
            )?)
        };
        let art = self.layers.as_ref().unwrap();
        let (px, py) = (x + w * 0.66, y + h * 0.34);
        let mirror = transform(f.face, width, 0., 0., 0.);
        self.begin();
        let stamp = |bitmap: &ID2D1Bitmap, bounds: D2D_RECT_F| {
            self.target.DrawBitmap(
                bitmap,
                Some(&bounds),
                1.,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            )
        };
        self.target.SetTransform(&mirror);
        stamp(&art.body, rect(x, y, w, h));
        self.target
            .SetTransform(&transform(f.face, width, f.angle * f.face, px, py));
        stamp(
            &art.head,
            rect(x + w * 228. / 631., y, w * 403. / 631., h * 0.38),
        );
        self.target.SetTransform(&mirror);
        let kh = f.size.bottom as f32 * 1.35;
        if kh > 0. {
            let kw = f.size.w as f32 * 0.62;
            let kx = (width - kw) * 0.5;
            let ky = dim.1 as f32 - 2. * dpi - kh;
            self.rounded(rect(kx, ky, kw, kh), kh * 0.18, 0x464852, Some(0x2d2f38));
            let g = kh * 0.09;
            let bh = (kh - 4. * g) / 3.;
            for row in 0..3 {
                let n = 10 - row;
                let bw = (kw - g * (n + 1) as f32) / n as f32;
                for col in 0..n {
                    self.rounded(
                        rect(
                            kx + g + col as f32 * (bw + g),
                            ky + g + row as f32 * (bh + g),
                            bw,
                            bh,
                        ),
                        bh * 0.25,
                        0xa8abb8,
                        None,
                    )
                }
            }
        }
        for (i, (start, span)) in [(316., 119.), (435., 108.)].into_iter().enumerate() {
            stamp(
                &art.paws[i],
                rect(
                    x + w * start / 631.,
                    y + h * 0.74,
                    w * span / 631.,
                    h * 0.26 + kh * 0.45 * f.paws[i],
                ),
            );
        }
        if let Some((label, tw, th)) = key {
            self.target.SetTransform(&transform(1., 0., 0., 0., 0.));
            let center = if f.face < 0. { width - px } else { px };
            let left = (center - tw / 2. - 5. * dpi)
                .min(width - tw - 11. * dpi)
                .max(1.);
            let top = (y - th - 4. * dpi).max(1.);
            self.rounded(
                rect(left, top, tw + 10. * dpi, th + 2. * dpi),
                5. * dpi,
                0xfffcf5,
                Some(0x96775d),
            );
            self.label(left + 5. * dpi, top + dpi, &label);
        }
        self.target.EndDraw(None, None)?;
        if let Some(slot) = f.idle_slot.filter(|_| !self.cache_full) {
            let src = self.surface.as_mut().unwrap().buffer();
            let width = dim.0 as usize;
            if self.tail.is_empty() && f.size.bottom > 0 {
                // 键盘下半部通常不动。仅在逐像素匹配时共享，否则缓存完整行。
                self.tail = src[src.len() - width * f.size.bottom as usize..].into();
            }
            let cached = CachedFrame::capture(src, width, &self.tail);
            if self.cache_bytes() + cached.bytes() <= CACHE_LIMIT {
                self.cache[slot] = Some(cached);
            } else {
                self.cache_full = true;
            }
        }
        self.surface.as_ref().unwrap().present(hwnd, pos)
    }
    pub unsafe fn bubble(
        &mut self,
        hwnd: HWND,
        anchor: Pos,
        above: bool,
        screen: Rect,
        dpi: f32,
        text: &str,
    ) -> Result<()> {
        let (label, tw, th) = self.text(text, 15. * dpi, 260. * dpi, false)?;
        let w = (tw + 28. * dpi).ceil() as i32;
        let h = (th + 28. * dpi).ceil() as i32;
        let x = (anchor.0 - w / 2)
            .min(screen.right() - w - 4)
            .max(screen.x + 4);
        let y = (anchor.1 - if above { h } else { 0 })
            .min(screen.bottom() - h - 4)
            .max(screen.y + 4);
        self.prepare((w, h))?;
        self.begin();
        let dy = if above { 0. } else { 10. * dpi };
        let tx = ((anchor.0 - x) as f32).clamp(0.1 * w as f32, 0.9 * w as f32);
        let ty = if above {
            h as f32 - 11. * dpi
        } else {
            11. * dpi
        };
        self.target
            .SetTransform(&transform(1., 0., std::f32::consts::FRAC_PI_4, tx, ty));
        self.rounded(
            rect(tx - 7. * dpi, ty - 7. * dpi, 14. * dpi, 14. * dpi),
            dpi,
            0xfffcf5,
            Some(0xb49678),
        );
        self.target.SetTransform(&transform(1., 0., 0., 0., 0.));
        self.rounded(
            rect(0.5, dy + 0.5, w as f32 - 1., h as f32 - 10. * dpi - 1.),
            12. * dpi,
            0xfffcf5,
            Some(0xb49678),
        );
        self.label(14. * dpi, dy + 9. * dpi, &label);
        self.target.EndDraw(None, None)?;
        self.surface.as_ref().unwrap().present(hwnd, (x, y))?;
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        Ok(())
    }
    pub unsafe fn snapshot(&self, path: &str) -> std::io::Result<()> {
        let s = self.surface.as_ref().unwrap();
        let (w, h) = s.dimensions;
        GdiFlush();
        let mut bytes =
            std::slice::from_raw_parts(s.pixels.cast::<u8>(), (w * h * 4) as usize).to_vec();
        for p in bytes.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
            let a = p[3] as u32;
            for x in &mut p[..3] {
                *x = (*x as u32 * 255).checked_div(a).unwrap_or(0).min(255) as u8;
            }
        }
        let mut enc = png::Encoder::new(std::fs::File::create_new(path)?, w as u32, h as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()?.write_image_data(&bytes)?;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    pub fn check_idle_cycle(hwnd: HWND) {
        unsafe {
            let mut painter = Painter::new().unwrap();
            let size = Size::new(1., 1., true);
            for face in [1., -1.] {
                for i in 0..17 {
                    let breath = (i as f32 * std::f32::consts::PI / 16.).cos();
                    painter
                        .paint(
                            hwnd,
                            (0, 0),
                            Frame {
                                idle_slot: Some(i),
                                size,
                                rect: crate::motion::layout(size, face, breath, None, 0),
                                face,
                                angle: 0.,
                                paws: [0.; 2],
                                key: "",
                            },
                        )
                        .unwrap();
                    let bytes = painter.cache_bytes();
                    let src = painter.surface.as_mut().unwrap().buffer();
                    let mut copy = vec![0xffffffff; src.len()];
                    let frame = painter.cache[i]
                        .as_ref()
                        .unwrap_or_else(|| panic!("slot {i} missing after {bytes} bytes"));
                    frame.restore(&mut copy, &painter.tail);
                    assert!(copy == src, "slot {i} face {face}");
                }
                println!(
                    "face={face} slots={} bytes={}",
                    painter.cache.iter().flatten().count(),
                    painter.cache_bytes()
                );
                assert!(painter.cache_bytes() <= CACHE_LIMIT);
            }
        }
    }
    #[test]
    fn changed_keyboard_tail_is_not_reused() {
        let tail = [0xff000000; 4];
        let src = [0, 0xff00ffff, 0x88117721, 0xffabcd12, 1, 0, 0, 0];
        let mut dst = [0; 8];
        let cached = CachedFrame::capture(&src, 4, &tail);
        assert!(!cached.shared_tail);
        cached.restore(&mut dst, &tail);
        assert_eq!(src, dst);
    }
    #[test]
    fn cached_pixels_replace_entire_previous_frame() {
        let src = [0, 0, 0, 0, 0, 0x11223344, 0, 0xff998877, 0, 0, 0, 0];
        let mut dst = [0xffffffff; 12];
        CachedFrame::capture(&src, 4, &[]).restore(&mut dst, &[]);
        assert_eq!(dst, src);
    }
    #[test]
    fn fully_transparent_frame_clears_old_pixels() {
        let mut dst = [1; 16];
        CachedFrame::capture(&[0; 16], 4, &[]).restore(&mut dst, &[]);
        assert_eq!(dst, [0; 16]);
    }
}
