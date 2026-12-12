//! SWF video characters and external streams.

use super::*;
mod component;
pub(super) use component::Component;
pub use component::is_stopped_flv_playback_shell;

pub(super) fn preflight_component(
    project: &Project,
    symbol: &Symbol,
    options: &SwfPublishOptions,
    report: &mut FlaCompatibilityReport,
    location: &str,
) {
    if component::player(project, symbol, options).is_some() {
        component::preflight(project, report, location);
    }
}

/// DefineVideoStream uses unsigned *pixel* extents. Keep fractional dimensions
/// and collapsed axes in the placement matrix, including under rotation/skew.
fn extent(pixels: f64) -> u16 {
    pixels.ceil().max(1.0) as u16
}

pub(super) fn dimensions(width: f64, height: f64) -> Result<(u16, u16), String> {
    if [width, height]
        .iter()
        .any(|value| !(0.0..=f64::from(u16::MAX)).contains(value))
    {
        return Err(format!(
            "Video dimensions {width} × {height} exceed the SWF pixel range 0..=65535."
        ));
    }
    Ok((extent(width), extent(height)))
}

pub(super) fn placement_matrix(element: &Element) -> [f64; 6] {
    let mut transform = element.transform;
    if let ElementKind::Video { width, height } = element.kind {
        transform.scale_x *= width / f64::from(extent(width));
        transform.scale_y *= height / f64::from(extent(height));
    }
    transform_matrix(transform)
}

/// Unbound video uses the empty character emitted by Flash for attachVideo.
/// A codec and VideoFrame tags belong exclusively to an embedded stream.
pub(super) fn define_viewport(out: &mut SwfBitWriter, id: u16, width: u16, height: u16) {
    let mut tag = SwfBitWriter::new();
    tag.u16(id);
    tag.u16(0); // NumFrames
    tag.u16(width);
    tag.u16(height);
    tag.u8(0); // packet deblocking, no smoothing
    tag.u8(0); // no codec until NetStream is attached
    out.write_tag(60, &tag.buf);
}

#[cfg(test)]
mod tests;
