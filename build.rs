use std::env;
use std::fs;
use std::path::PathBuf;

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity
    version="0.1.0.0"
    processorArchitecture="*"
    name="BrowserPick.App"
    type="win32"
  />
  <description>BrowserPick - Native Browser Selector Middleware</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}" />
      <supportedOS Id="{1f676c76-80e1-4239-95bb-83d0f6d0da78}" />
      <supportedOS Id="{4a2f28e3-53b9-4441-ba9c-d69d4a4a6e38}" />
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
    </windowsSettings>
  </application>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity
        type="win32"
        name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0"
        processorArchitecture="*"
        publicKeyToken="6595b64144ccf1df"
        language="*"
      />
    </dependentAssembly>
  </dependency>
</assembly>
"#;

fn clamp_u8(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

/// Signed distance to a rounded box centered at (0, 0) with half-extents (bx, by) and corner radius r.
fn sd_rounded_box(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - bx + r;
    let qy = py.abs() - by + r;
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    outside + inside - r
}

/// Signed distance to a line segment from (ax, ay) to (bx, by).
fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let denom = (bax * bax + bay * bay).max(1e-6);
    let h = ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0);
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    (dx * dx + dy * dy).sqrt()
}

/// Renders an anti-aliased multi-branch browser routing glyph inside a rounded gradient badge.
fn render_icon_rgba(size: u32) -> Vec<[u8; 4]> {
    let mut pixels = vec![[0u8; 4]; (size * size) as usize];
    let s = size as f32;
    let aa = 1.35 / s; // anti-aliasing edge width in normalized [-1, 1] coords

    for y in 0..size {
        for x in 0..size {
            // Normalized coordinates in [-1.0, 1.0]
            let nx = ((x as f32 + 0.5) / s) * 2.0 - 1.0;
            let ny = ((y as f32 + 0.5) / s) * 2.0 - 1.0;

            // Outer rounded square background
            let box_d = sd_rounded_box(nx, ny, 0.86, 0.86, 0.36);
            let bg_cov = ((-box_d / aa) + 0.5).clamp(0.0, 1.0);
            if bg_cov <= 0.0 {
                continue;
            }

            // Diagonal vibrant indigo -> cyan-blue gradient
            let t = ((nx + ny + 1.72) / 3.44).clamp(0.0, 1.0);
            let mut r = 79.0 * (1.0 - t) + 14.0 * t;
            let mut g = 70.0 * (1.0 - t) + 165.0 * t;
            let mut b = 229.0 * (1.0 - t) + 233.0 * t;

            // Subtle top inner sheen
            let highlight = ((-ny + 0.3) * 0.12).clamp(0.0, 0.18);
            r += (255.0 - r) * highlight;
            g += (255.0 - g) * highlight;
            b += (255.0 - b) * highlight;

            // White routing fork icon (stem + two angled browser branches + dots)
            let d_stem = sd_segment(nx, ny, -0.44, 0.0, -0.04, 0.0);
            let d_top = sd_segment(nx, ny, -0.04, 0.0, 0.34, -0.34);
            let d_bot = sd_segment(nx, ny, -0.04, 0.0, 0.34, 0.34);
            let d_mid = sd_segment(nx, ny, -0.04, 0.0, 0.42, 0.0);

            let line_r = 0.085;
            let d_lines = d_stem.min(d_top).min(d_bot).min(d_mid) - line_r;

            let dot_r = 0.135;
            let d_dot_top = ((nx - 0.38).powi(2) + (ny + 0.36).powi(2)).sqrt() - dot_r;
            let d_dot_mid = ((nx - 0.46).powi(2) + ny.powi(2)).sqrt() - dot_r;
            let d_dot_bot = ((nx - 0.38).powi(2) + (ny - 0.36).powi(2)).sqrt() - dot_r;
            let d_dot_src = ((nx + 0.46).powi(2) + ny.powi(2)).sqrt() - 0.115;

            let d_glyph = d_lines
                .min(d_dot_top)
                .min(d_dot_mid)
                .min(d_dot_bot)
                .min(d_dot_src);
            let glyph_cov = ((-d_glyph / aa) + 0.5).clamp(0.0, 1.0);

            // Soft drop shadow under glyph
            let d_shadow = d_glyph + 0.015;
            let _ = d_shadow;

            r = r * (1.0 - glyph_cov) + 255.0 * glyph_cov;
            g = g * (1.0 - glyph_cov) + 255.0 * glyph_cov;
            b = b * (1.0 - glyph_cov) + 255.0 * glyph_cov;

            let a = bg_cov * 255.0;
            pixels[(y * size + x) as usize] = [clamp_u8(b), clamp_u8(g), clamp_u8(r), clamp_u8(a)];
        }
    }

    pixels
}

fn build_ico_bytes(sizes: &[u32]) -> Vec<u8> {
    let mut images: Vec<(u32, Vec<u8>)> = Vec::with_capacity(sizes.len());

    for &size in sizes {
        let pixels = render_icon_rgba(size);
        let and_stride = size.div_ceil(32) * 4;
        let xor_bytes = size * size * 4;
        let and_bytes = and_stride * size;
        let mut img = Vec::with_capacity((40 + xor_bytes + and_bytes) as usize);

        // BITMAPINFOHEADER (40 bytes)
        img.extend_from_slice(&40u32.to_le_bytes()); // biSize
        img.extend_from_slice(&(size as i32).to_le_bytes()); // biWidth
        img.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // biHeight (XOR + AND)
        img.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
        img.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
        img.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
        img.extend_from_slice(&xor_bytes.to_le_bytes()); // biSizeImage
        img.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
        img.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
        img.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
        img.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

        // Pixel data bottom-up (BGRA)
        for y in (0..size).rev() {
            for x in 0..size {
                img.extend_from_slice(&pixels[(y * size + x) as usize]);
            }
        }

        // AND mask bottom-up (1 bit per pixel, 1 = transparent)
        for y in (0..size).rev() {
            let mut row = vec![0u8; and_stride as usize];
            for x in 0..size {
                let alpha = pixels[(y * size + x) as usize][3];
                if alpha == 0 {
                    row[(x / 8) as usize] |= 1 << (7 - (x % 8));
                }
            }
            img.extend_from_slice(&row);
        }

        images.push((size, img));
    }

    let count = images.len() as u16;
    let mut ico = Vec::new();
    // ICONDIR
    ico.extend_from_slice(&0u16.to_le_bytes()); // reserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // type = icon
    ico.extend_from_slice(&count.to_le_bytes());

    let mut offset = 6u32 + (count as u32) * 16u32;
    for (size, data) in &images {
        let dim = if *size >= 256 { 0u8 } else { *size as u8 };
        ico.push(dim); // bWidth
        ico.push(dim); // bHeight
        ico.push(0); // bColorCount
        ico.push(0); // bReserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // wPlanes
        ico.extend_from_slice(&32u16.to_le_bytes()); // wBitCount
        ico.extend_from_slice(&(data.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }

    for (_, data) in images {
        ico.extend_from_slice(&data);
    }

    ico
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
        let ico_path = out_dir.join("browserpick.ico");
        let ico_bytes = build_ico_bytes(&[16, 32, 48, 256]);
        fs::write(&ico_path, ico_bytes).expect("failed to write generated icon");

        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico_path.to_str().expect("invalid ico path"));
        res.set_manifest(MANIFEST);
        res.set("ProductName", "BrowserPick");
        res.set("FileDescription", "Native Browser Selector Middleware");
        res.set("CompanyName", "jaideep (@jaixmario)");
        res.set(
            "LegalCopyright",
            "Copyright (c) 2026 jaideep (https://github.com/jaixmario)",
        );
        res.compile().expect("failed to compile Windows resources");
    }
}
