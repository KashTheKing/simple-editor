//! Pictures through ImageIO (what WIC does on Windows): jpg, png, heic, webp, tiff, psd, ... in-process.

use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFString, CFType, CFURL, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    kCGColorSpaceSRGB, CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo, CGInterpolationQuality,
};
use objc2_image_io::{
    kCGImagePropertyPixelHeight, kCGImagePropertyPixelWidth, kCGImageSourceCreateThumbnailFromImageAlways,
    kCGImageSourceThumbnailMaxPixelSize, CGImageSource,
};

/// The picture at `path` as straight sRGB RGBA, `h` px tall (aspect kept): (pixels, width, height).
/// None when ImageIO cannot read it. The stored orientation is not applied, as WIC doesn't either.
pub fn decode_scaled(path: &str, h: u32) -> Option<(Vec<u8>, u32, u32)> {
    let url = CFURL::from_file_path(path)?;
    // SAFETY: ImageIO / CoreGraphics calls with live objects and option values of the documented types;
    // the bitmap context draws into `px`, which outlives it and holds `w * 4` bytes a row.
    unsafe {
        let src = CGImageSource::with_url(&url, None)?;
        let props = src.properties_at_index(0, None)?;
        let props: &CFDictionary<CFString, CFType> = props.cast_unchecked();
        let size = |key: &CFString| props.get(key)?.downcast_ref::<CFNumber>()?.as_i64().filter(|v| *v > 0);
        let (w0, h0) = (size(kCGImagePropertyPixelWidth)?, size(kCGImagePropertyPixelHeight)?);
        let w = ((w0 as f64 * h as f64 / h0 as f64).round() as u32).max(1);
        // the decoder scales down itself (a JPEG at 1/8 costs a fraction of the full picture)
        let max = CFNumber::new_i64(w.max(h) as i64);
        let keys: [&CFString; 2] = [kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceThumbnailMaxPixelSize];
        let opts = CFDictionary::<CFString, CFType>::from_slices(&keys, &[CFBoolean::new(true), &max]);
        let img = src.thumbnail_at_index(0, Some(opts.as_opaque()))?;
        let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB))?;
        let mut px = vec![0u8; w as usize * h as usize * 4];
        let ctx = CGBitmapContextCreate(
            px.as_mut_ptr().cast(),
            w as usize,
            h as usize,
            8,
            w as usize * 4,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0,
        )?;
        CGContext::set_interpolation_quality(Some(&ctx), CGInterpolationQuality::High);
        let r = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: w as f64, height: h as f64 } };
        CGContext::draw_image(Some(&ctx), r, Some(&img));
        drop(ctx);
        // CoreGraphics only draws premultiplied; frames carry straight alpha
        for p in px.chunks_exact_mut(4).filter(|p| p[3] != 0 && p[3] != 255) {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
        Some((px, w, h))
    }
}
