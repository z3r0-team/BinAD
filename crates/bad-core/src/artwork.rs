use image::imageops::FilterType;
use image::ImageFormat;
use reqwest::Client;
use std::io::Cursor;

#[derive(Debug, Clone)]
pub struct ProcessedArtwork {
    pub jpeg_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub ambient_rgb: [u8; 3],
}

pub async fn fetch_artwork(client: &Client, url: &str) -> Option<ProcessedArtwork> {
    let resp = client
        .get(url)
        .header(
            reqwest::header::USER_AGENT,
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36",
        )
        .timeout(std::time::Duration::from_secs(12))
        .send()
        .await
        .ok()?;

    if !resp.status().is_success() {
        return None;
    }

    let raw = resp.bytes().await.ok()?;
    if raw.len() < 128 || raw.len() > 12_000_000 {
        return None;
    }

    tokio::task::spawn_blocking(move || process_artwork_bytes(&raw))
        .await
        .ok()?
}

fn process_artwork_bytes(raw: &[u8]) -> Option<ProcessedArtwork> {
    let img = image::load_from_memory(raw).ok()?;
    let ambient_rgb = extract_ambient_color(&img);

    // Preserve crisp high-res cover art up to 1000x1000 JPEG for ID3/OGG & Retina dock
    let resized = if img.width() > 1000 || img.height() > 1000 {
        img.resize(1000, 1000, FilterType::Triangle)
    } else {
        img
    };

    let rgb = resized.to_rgb8();
    let (w, h) = (rgb.width(), rgb.height());
    let mut cursor = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(rgb)
        .write_to(&mut cursor, ImageFormat::Jpeg)
        .ok()?;

    Some(ProcessedArtwork {
        jpeg_bytes: cursor.into_inner(),
        width: w,
        height: h,
        ambient_rgb,
    })
}

/// Extracts a pleasant, balanced dominant RGB color from artwork for subtle ambient card tinting.
fn extract_ambient_color(img: &image::DynamicImage) -> [u8; 3] {
    let small = img.resize_exact(24, 24, FilterType::Triangle).to_rgb8();
    let mut r_sum: f64 = 0.0;
    let mut g_sum: f64 = 0.0;
    let mut b_sum: f64 = 0.0;
    let mut weight_sum: f64 = 0.0;

    for pixel in small.pixels() {
        let [r, g, b] = pixel.0;
        let max_c = r.max(g).max(b) as f64;
        let min_c = r.min(g).min(b) as f64;
        let sat = if max_c > 0.0 {
            (max_c - min_c) / max_c
        } else {
            0.0
        };
        let lum = (0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64) / 255.0;

        // Favor moderately saturated, non-extreme pixels (avoids pure black/white letterboxing)
        if lum < 0.08 || lum > 0.94 {
            continue;
        }
        let weight = 0.35 + sat * 1.65;
        r_sum += r as f64 * weight;
        g_sum += g as f64 * weight;
        b_sum += b as f64 * weight;
        weight_sum += weight;
    }

    if weight_sum < 0.01 {
        return [0, 113, 227];
    }

    [
        (r_sum / weight_sum).round().clamp(0.0, 255.0) as u8,
        (g_sum / weight_sum).round().clamp(0.0, 255.0) as u8,
        (b_sum / weight_sum).round().clamp(0.0, 255.0) as u8,
    ]
}
