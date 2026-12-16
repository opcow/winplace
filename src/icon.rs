//! winplace's icon: a window with a blue title bar and a smaller window placed
//! inside it. Drawn in code, for the tray icon and (by build.rs) the exe's icon.

/// The icon at `size` x `size` pixels: BGRA rows from the top, straight alpha.
pub fn pixels(size: u32) -> Vec<u8> {
    let s = size as f32 / 16.0;
    // Rounded rectangle test, in 16-unit coordinates.
    let inside = |x: f32, y: f32, l: f32, t: f32, r: f32, b: f32, rad: f32| {
        let cx = x.clamp(l + rad, r - rad);
        let cy = y.clamp(t + rad, b - rad);
        x >= l && x <= r && y >= t && y <= b && (x - cx).powi(2) + (y - cy).powi(2) <= rad * rad
    };
    let color = |x: f32, y: f32| -> Option<[u8; 3]> {
        if inside(x, y, 4.0, 8.0, 10.0, 12.5, 0.8) {
            Some([0, 120, 212])
        } else if inside(x, y, 1.5, 2.5, 14.5, 13.5, 1.2) {
            Some(if y < 5.2 { [0, 120, 212] } else { [255, 255, 255] })
        } else if inside(x, y, 0.5, 1.5, 15.5, 14.5, 2.0) {
            Some([40, 40, 40])
        } else {
            None
        }
    };
    const N: u32 = 4; // samples per side, per pixel
    let mut px = vec![0u8; (size * size * 4) as usize];
    for py in 0..size {
        for pxi in 0..size {
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            for sy in 0..N {
                for sx in 0..N {
                    let x = (pxi as f32 + (sx as f32 + 0.5) / N as f32) / s;
                    let y = (py as f32 + (sy as f32 + 0.5) / N as f32) / s;
                    if let Some([cr, cg, cb]) = color(x, y) {
                        r += cr as u32;
                        g += cg as u32;
                        b += cb as u32;
                        n += 1;
                    }
                }
            }
            let i = ((py * size + pxi) * 4) as usize;
            if n > 0 {
                px[i] = (b / n) as u8;
                px[i + 1] = (g / n) as u8;
                px[i + 2] = (r / n) as u8;
                px[i + 3] = (n * 255 / (N * N)) as u8;
            }
        }
    }
    px
}

/// An .ico file holding the icon at each size.
#[allow(dead_code)] // used by build.rs
pub fn ico(sizes: &[u32]) -> Vec<u8> {
    let mut images = Vec::new();
    for &size in sizes {
        let px = pixels(size);
        let mask_row = size.div_ceil(32) * 4;
        let mut img = Vec::new();
        // BITMAPINFOHEADER; the height counts the color image and the mask.
        for v in [40u32, size, size * 2] {
            img.extend(v.to_le_bytes());
        }
        img.extend(1u16.to_le_bytes());
        img.extend(32u16.to_le_bytes());
        for _ in 0..6 {
            img.extend(0u32.to_le_bytes());
        }
        for row in (0..size).rev() {
            let start = (row * size * 4) as usize;
            img.extend(&px[start..start + (size * 4) as usize]);
        }
        img.extend(std::iter::repeat_n(0u8, (mask_row * size) as usize));
        images.push((size, img));
    }
    let mut out = Vec::new();
    out.extend(0u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend((images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, img) in &images {
        let dim = if *size >= 256 { 0 } else { *size as u8 };
        out.extend([dim, dim, 0, 0]);
        out.extend(1u16.to_le_bytes());
        out.extend(32u16.to_le_bytes());
        out.extend((img.len() as u32).to_le_bytes());
        out.extend(offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for (_, img) in images {
        out.extend(img);
    }
    out
}
