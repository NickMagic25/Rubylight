//! Direct VideoToolbox output sink, with the same sample conversion as live playback.
use super::*;
use crate::stream::macos_vt::{
    VtAcceleration, VtCodec, native::VtSession, select_pixel_format, vt_actual_format_matches,
};
use std::sync::mpsc::{Receiver, channel};

pub(super) struct Apple {
    session: VtSession,
    ready: Receiver<Result<(u64, Instant), Failure>>,
}
impl pace::Decoder for Apple {
    fn send(&mut self, unit: &[u8], id: u64) -> Result<(), Failure> {
        if matches!(self.session.decode(unit, id), Ok(true)) {
            Ok(())
        } else {
            Err(Failure::Decoder)
        }
    }
    fn receive(&mut self) -> Result<Option<(u64, Instant)>, Failure> {
        if self.session.take_last_error().is_some() || self.session.dropped_frames() != 0 {
            return Err(Failure::Decoder);
        }
        self.ready.try_recv().ok().transpose()
    }
}
pub(super) fn open(
    clip: &Clip,
    row: &mut ResultRow,
    _: media::Hardware,
) -> Result<Box<dyn pace::Decoder>, Failure> {
    let spec = &clip.spec;
    let codec = match spec.codec {
        Codec::H264 => VtCodec::H264,
        Codec::Hevc => VtCodec::Hevc,
        Codec::Av1 => VtCodec::Av1,
    };
    let size = (spec.width as i32, spec.height as i32);
    let format = select_pixel_format(spec.hdr, false, false);
    let (tx, ready) = channel();
    let session = VtSession::from_keyframe_with_sink(
        codec,
        size.0,
        size.1,
        &clip.access_units[0],
        format,
        true,
        Some(Box::new(move |id, buffer| {
            let at = Instant::now();
            let valid = (buffer.clean_size().unwrap_or_else(|| buffer.size()) == size)
                && vt_actual_format_matches(format, buffer.color_info().pixel_format);
            let _ = tx.send(valid.then_some((id, at)).ok_or(Failure::Decoder));
        })),
    )
    .map_err(|_| Failure::Decoder)?;
    row.hardware = match session.acceleration() {
        VtAcceleration::Hardware => Some(true),
        VtAcceleration::Software => Some(false),
        VtAcceleration::Unknown => None,
    };
    row.decoder = Some("VideoToolbox".into());
    Ok(Box::new(Apple { session, ready }))
}
