use std::env;
use std::fs;
use std::path::PathBuf;

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity
    version="0.1.2.0"
    processorArchitecture="*"
    name="BrowserPick.Setup"
    type="win32"
  />
  <description>BrowserPick Installer</description>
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
      <dpiAware xmlns="urn:schemas-microsoft-com:SMI/2005/WindowsSettings">true/pm</dpiAware>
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

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../target/release/browserpick.exe");
    println!("cargo:rerun-if-changed=../build.rs");

    let payload = PathBuf::from("../target/release/browserpick.exe");
    if !payload.exists() {
        panic!(
            "Missing ../target/release/browserpick.exe. Run `cargo build --release` in the root directory first."
        );
    }

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // Reuse the exact icon bytes from the root crate's OUT_DIR or generate the matching ICO
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
        let ico_path = out_dir.join("setup.ico");
        let ico_bytes = generate_setup_ico();
        fs::write(&ico_path, ico_bytes).expect("failed to write setup icon");

        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico_path.to_str().expect("invalid icon path"));
        res.set_manifest(MANIFEST);
        res.set("ProductName", "BrowserPick Setup");
        res.set("FileDescription", "BrowserPick Windows Installer");
        res.set("CompanyName", "jaideep (@jaixmario)");
        res.set(
            "LegalCopyright",
            "Copyright (c) 2026 jaideep (https://github.com/jaixmario)",
        );
        res.compile().expect("failed to compile setup resources");
    }
}

fn clamp_u8(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

fn sd_rounded_box(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - bx + r;
    let qy = py.abs() - by + r;
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    outside + inside - r
}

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

fn render_icon_rgba(size: u32) -> Vec<[u8; 4]> {
    let mut pixels = vec![[0u8; 4]; (size * size) as usize];
    let s = size as f32;
    let aa = 1.35 / s;

    for y in 0..size {
        for x in 0..size {
            let nx = ((x as f32 + 0.5) / s) * 2.0 - 1.0;
            let ny = ((y as f32 + 0.5) / s) * 2.0 - 1.0;
            let box_d = sd_rounded_box(nx, ny, 0.86, 0.86, 0.36);
            let bg_cov = ((-box_d / aa) + 0.5).clamp(0.0, 1.0);
            if bg_cov <= 0.0 {
                continue;
            }

            // Emerald-indigo installer gradient
            let t = ((nx + ny + 1.72) / 3.44).clamp(0.0, 1.0);
            let mut r = 79.0 * (1.0 - t) + 16.0 * t;
            let mut g = 70.0 * (1.0 - t) + 185.0 * t;
            let mut b = 229.0 * (1.0 - t) + 129.0 * t;

            // Downward install arrow + tray
            let d_shaft = sd_segment(nx, ny, 0.0, -0.44, 0.0, 0.16) - 0.095;
            let d_left = sd_segment(nx, ny, 0.0, 0.22, -0.28, -0.06) - 0.09;
            let d_right = sd_segment(nx, ny, 0.0, 0.22, 0.28, -0.06) - 0.09;
            let d_tray_b = sd_segment(nx, ny, -0.42, 0.44, 0.42, 0.44) - 0.08;
            let d_tray_l = sd_segment(nx, ny, -0.42, 0.26, -0.42, 0.44) - 0.08;
            let d_tray_r = sd_segment(nx, ny, 0.42, 0.26, 0.42, 0.44) - 0.08;

            let d_glyph = d_shaft
                .min(d_left)
                .min(d_right)
                .min(d_tray_b)
                .min(d_tray_l)
                .min(d_tray_r);
            let glyph_cov = ((-d_glyph / aa) + 0.5).clamp(0.0, 1.0);

            r = r * (1.0 - glyph_cov) + 255.0 * glyph_cov;
            g = g * (1.0 - glyph_cov) + 255.0 * glyph_cov;
            b = b * (1.0 - glyph_cov) + 255.0 * glyph_cov;
            let a = bg_cov * 255.0;
            pixels[(y * size + x) as usize] = [clamp_u8(b), clamp_u8(g), clamp_u8(r), clamp_u8(a)];
        }
    }
    pixels
}

fn generate_setup_ico() -> Vec<u8> {
    let sizes = [16u32, 32, 48, 256];
    let mut images: Vec<(u32, Vec<u8>)> = Vec::with_capacity(sizes.len());

    for size in sizes {
        let pixels = render_icon_rgba(size);
        let and_stride = size.div_ceil(32) * 4;
        let xor_bytes = size * size * 4;
        let and_bytes = and_stride * size;
        let mut img = Vec::with_capacity((40 + xor_bytes + and_bytes) as usize);
        img.extend_from_slice(&40u32.to_le_bytes());
        img.extend_from_slice(&(size as i32).to_le_bytes());
        img.extend_from_slice(&((size * 2) as i32).to_le_bytes());
        img.extend_from_slice(&1u16.to_le_bytes());
        img.extend_from_slice(&32u16.to_le_bytes());
        img.extend_from_slice(&0u32.to_le_bytes());
        img.extend_from_slice(&xor_bytes.to_le_bytes());
        img.extend_from_slice(&0i32.to_le_bytes());
        img.extend_from_slice(&0i32.to_le_bytes());
        img.extend_from_slice(&0u32.to_le_bytes());
        img.extend_from_slice(&0u32.to_le_bytes());
        for y in (0..size).rev() {
            for x in 0..size {
                img.extend_from_slice(&pixels[(y * size + x) as usize]);
            }
        }
        for y in (0..size).rev() {
            let mut row = vec![0u8; and_stride as usize];
            for x in 0..size {
                if pixels[(y * size + x) as usize][3] == 0 {
                    row[(x / 8) as usize] |= 1 << (7 - (x % 8));
                }
            }
            img.extend_from_slice(&row);
        }
        images.push((size, img));
    }

    let count = images.len() as u16;
    let mut ico = Vec::new();
    ico.extend_from_slice(&0u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&count.to_le_bytes());
    let mut offset = 6u32 + (count as u32) * 16u32;
    for (size, data) in &images {
        let dim = if *size >= 256 { 0u8 } else { *size as u8 };
        ico.push(dim);
        ico.push(dim);
        ico.push(0);
        ico.push(0);
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&32u16.to_le_bytes());
        ico.extend_from_slice(&(data.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in images {
        ico.extend_from_slice(&data);
    }
    ico
}
