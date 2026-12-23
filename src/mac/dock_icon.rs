//! The Dock icon of a build that runs outside its bundle (`cargo run`, a worktree). The bundle's comes from its
//! `.icns`. Drawn, not stored: the Windows icon is a bare white "e" at 256 px, which macOS would leave
//! floating; here it sits on the dark rounded tile other Mac apps have, sharp at any size.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{
    NSApplication, NSBezierPath, NSBitmapImageRep, NSColor, NSDeviceRGBColorSpace, NSFont, NSFontAttributeName, NSForegroundColorAttributeName,
    NSGradient, NSGraphicsContext, NSImage, NSStringDrawing,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

/// The icon at `side` pixels (Apple's grid: a tile of 824 in 1024, corners of 185).
pub fn image(side: usize) -> Option<Retained<NSBitmapImageRep>> {
    // SAFETY: no planes given, so AppKit allocates them for these dimensions
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(), std::ptr::null_mut(), side as isize, side as isize, 8, 4, true, false, NSDeviceRGBColorSpace, 0, 0,
        )
    }?;
    let gc = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&gc));
    let k = side as f64 / 1024.0;
    let tile = NSRect::new(NSPoint::new(100.0 * k, 100.0 * k), NSSize::new(824.0 * k, 824.0 * k));
    let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(tile, 185.0 * k, 185.0 * k);
    let c = |v: f64| NSColor::colorWithSRGBRed_green_blue_alpha(v, v, v * 1.08, 1.0);
    if let Some(g) = NSGradient::initWithStartingColor_endingColor(NSGradient::alloc(), &c(0.10), &c(0.24)) {
        g.drawInBezierPath_angle(&path, 90.0);
    }
    // the "e" of app.ico: Arial, a little over half the tile
    let font = NSFont::fontWithName_size(&NSString::from_str("Arial"), 620.0 * k).unwrap_or_else(|| NSFont::systemFontOfSize(620.0 * k));
    let white: Retained<AnyObject> = NSColor::whiteColor().into();
    let font: Retained<AnyObject> = font.into();
    // SAFETY: constant keys with values of the types they document
    let attrs = unsafe { NSDictionary::from_retained_objects(&[NSFontAttributeName, NSForegroundColorAttributeName], &[font, white]) };
    let e = NSString::from_str("e");
    // SAFETY: as above; a current context is set
    unsafe {
        let size = e.sizeWithAttributes(Some(&attrs));
        // the letter's own middle, not its line's: x-height 0.519 em over a baseline 0.212 em up
        let y = 512.0 * k - (0.212 + 0.519 / 2.0) * 620.0 * k;
        e.drawAtPoint_withAttributes(NSPoint::new((side as f64 - size.width) / 2.0, y), Some(&attrs));
    }
    NSGraphicsContext::restoreGraphicsState_class();
    Some(rep)
}

/// Set it, unless the app runs from its bundle or has no Dock icon at all (a background run).
pub fn set_unbundled(mtm: MainThreadMarker) {
    let bundled = std::env::current_exe().is_ok_and(|e| super::app::bundle_of(&e).is_some());
    if bundled || crate::winpos::background() {
        return;
    }
    let Some(rep) = image(1024) else { return };
    let img = NSImage::initWithSize(NSImage::alloc(), NSSize::new(512.0, 512.0));
    img.addRepresentation(&rep);
    // SAFETY: a live image, on the main thread
    unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&img)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tile with a white letter in its middle and clear corners. `SE_ICON_OUT=<file.png>` keeps the picture.
    #[test]
    fn the_icon_is_a_tile_with_the_letter() {
        let rep = image(256).unwrap();
        let (data, row) = (rep.bitmapData(), rep.bytesPerRow() as usize);
        // SAFETY: the rep's own pixels, 256 rows of `row` bytes
        let px = |x: usize, y: usize| unsafe { std::slice::from_raw_parts(data.add(y * row + x * 4), 4) }.to_vec();
        assert_eq!(px(3, 3)[3], 0, "clear outside the tile");
        assert_eq!(px(128, 40)[3], 255);
        assert!(px(128, 40)[0] < 90, "a dark tile");
        let white: Vec<(usize, usize)> = (0..256).flat_map(|y| (0..256).map(move |x| (x, y))).filter(|&(x, y)| px(x, y)[0] > 200).collect();
        let (l, r) = (white.iter().map(|p| p.0).min().unwrap(), white.iter().map(|p| p.0).max().unwrap());
        let (t, b) = (white.iter().map(|p| p.1).min().unwrap(), white.iter().map(|p| p.1).max().unwrap());
        assert!((l + r).abs_diff(256) <= 6 && (t + b).abs_diff(256) <= 6, "centred: {l}..{r} x {t}..{b}");
        if let Some(out) = std::env::var_os("SE_ICON_OUT") {
            let rep = image(1024).unwrap();
            // SAFETY: no properties
            let png = unsafe { rep.representationUsingType_properties(objc2_app_kit::NSBitmapImageFileType::PNG, &NSDictionary::new()) }.unwrap();
            std::fs::write(out, png.to_vec()).unwrap();
        }
    }
}
