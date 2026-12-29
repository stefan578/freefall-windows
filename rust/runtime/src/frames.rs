//! Provider-specific image preparation, bounded before pixel decoding.
use std::borrow::Cow;
use std::io::Cursor;

use image::{ImageReader, imageops::FilterType};

fn resized(bytes: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| "cannot identify screen image")?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|_| "cannot decode screen image")?
        .to_rgb8();
    let image = image::imageops::resize(&image, width, height, FilterType::Triangle);
    let mut output = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, 80)
        .encode_image(&image)
        .map_err(|_| "cannot encode screen image")?;
    Ok(output)
}

pub(crate) fn fit(bytes: &[u8], maximum: u32) -> Result<Cow<'_, [u8]>, String> {
    let Some((width, height)) = crate::providers::dimensions(bytes) else {
        return Err("invalid screen image dimensions".into());
    };
    if width.max(height) <= maximum {
        return Ok(Cow::Borrowed(bytes));
    }
    let scale = maximum as f64 / width.max(height) as f64;
    Ok(Cow::Owned(resized(
        bytes,
        (width as f64 * scale).round_ties_even().max(1.0) as u32,
        (height as f64 * scale).round_ties_even().max(1.0) as u32,
    )?))
}

pub(crate) fn gemini<'a>(bytes: &'a [u8], model: &str) -> Cow<'a, [u8]> {
    let model = model.trim().to_ascii_lowercase();
    let model = model.rsplit('/').next().unwrap_or(&model);
    let version = crate::providers::model_version(model);
    if model != "gemini-flash-lite-latest" && !matches!(version, (3, 5) | (3, 6)) {
        return Cow::Borrowed(bytes);
    }
    let Some((width, height)) = crate::providers::dimensions(bytes) else {
        return Cow::Borrowed(bytes);
    };
    let ratio = width as f64 / height as f64;
    if width < 640 || !(1.535..=1.575).contains(&ratio) {
        return Cow::Borrowed(bytes);
    }
    let target = ((width as f64 / (1280.0 / 840.0) / 8.0).round_ties_even() as u32 * 8)
        .max((width as f64 / 1.530) as u32 + 1);
    resized(bytes, width, target)
        .map(Cow::Owned)
        .unwrap_or(Cow::Borrowed(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn affected_grid_and_live_bounds_preserve_coordinate_extent() {
        let image = image::RgbImage::new(1280, 832);
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80)
            .encode_image(&image)
            .unwrap();
        assert_eq!(
            crate::providers::dimensions(&gemini(&jpeg, "gemini-3.5-flash")),
            Some((1280, 840))
        );
        assert!(matches!(gemini(&jpeg, "gemini-4-flash"), Cow::Borrowed(_)));
        assert_eq!(
            crate::providers::dimensions(&fit(&jpeg, 640).unwrap()),
            Some((640, 416))
        );
    }
}
