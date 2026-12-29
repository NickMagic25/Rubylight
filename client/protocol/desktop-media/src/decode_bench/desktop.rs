//! Stream decoder order and output surfaces for Windows and Linux.
use super::*;
struct Desktop {
    decoder: media::VideoDecoder,
    size: (i32, i32),
    ten_bit: bool,
}
impl pace::Decoder for Desktop {
    fn send(&mut self, unit: &[u8], id: u64) -> Result<(), Failure> {
        if self.decoder.send(unit, id as i64) < 0 {
            Err(Failure::Decoder)
        } else {
            Ok(())
        }
    }
    fn receive(&mut self) -> Result<Option<(u64, Instant)>, Failure> {
        match self.decoder.receive() {
            media::Received::Frame(frame) => {
                let info = frame.info();
                if frame.corrupt()
                    || self.decoder.refused()
                    || (info.width, info.height) != self.size
                    || (info.ten_bit != 0) != self.ten_bit
                {
                    return Err(Failure::Decoder);
                }
                Ok(Some((info.pts as u64, Instant::now())))
            }
            media::Received::Error => Err(Failure::Decoder),
            media::Received::None => Ok(None),
        }
    }
}
pub(super) fn open(
    clip: &Clip,
    row: &mut ResultRow,
    hw: media::Hardware,
    backend: media::Hardware,
) -> Result<Box<dyn pace::Decoder>, Failure> {
    let s = &clip.spec;
    let codec = match s.codec {
        Codec::H264 => media::Codec::H264,
        Codec::Hevc => media::Codec::Hevc,
        Codec::Av1 => media::Codec::Av1,
    };
    let pictures = media::Pictures {
        width: s.width,
        height: s.height,
        ten_bit: s.hdr,
        waiting: 4,
        vaapi_node: media::vaapi_node(hw),
        ..Default::default()
    };
    let mut decoder = if backend == media::Hardware::None {
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(4)) as i32;
        media::VideoDecoder::open(codec, backend, threads, false)
    } else {
        media::VideoDecoder::open_any(codec, pictures, vec![backend], true, |_, _| {})
    }
    .map_err(|_| Failure::Decoder)?;
    decoder.export_dmabuf();
    row.hardware = Some(decoder.hardware != media::Hardware::None);
    row.decoder = Some(if row.hardware == Some(true) {
        format!("{} · {}", decoder.name, decoder.hardware.label())
    } else {
        decoder.name.clone()
    });
    Ok(Box::new(Desktop {
        decoder,
        size: (s.width as i32, s.height as i32),
        ten_bit: s.hdr,
    }))
}

#[cfg(target_os = "linux")]
pub(super) fn native(
    clip: &Clip,
    row: &mut ResultRow,
    device: Device,
) -> Option<Box<dyn pace::Decoder>> {
    use crate::{native_decode::Codec as Native, stream::pipeline::vaapi_direct::Standalone};
    if !device.dmabuf
        || clip.spec.hdr
        || !matches!(
            device.hardware,
            media::Hardware::Auto(..) | media::Hardware::Vaapi
        )
    {
        return None;
    }
    let node = media::vaapi_node(device.hardware).minor();
    let codec = match clip.spec.codec {
        Codec::H264 => Native::H264,
        Codec::Hevc => Native::Hevc,
        Codec::Av1 => Native::Av1,
    };
    let (decoder, name) = Standalone::benchmark(node, codec, device.native)?;
    row.hardware = Some(true);
    row.decoder = Some(name.into());
    struct Vaapi(Standalone, Option<(u64, Instant)>);
    impl pace::Decoder for Vaapi {
        fn send(&mut self, unit: &[u8], id: u64) -> Result<(), Failure> {
            if self.0.decode(unit).map_err(|_| Failure::Decoder)?.len() != 1 {
                return Err(Failure::Decoder);
            }
            self.1 = Some((id, Instant::now()));
            Ok(())
        }
        fn receive(&mut self) -> Result<Option<(u64, Instant)>, Failure> {
            Ok(self.1.take())
        }
    }
    Some(Box::new(Vaapi(decoder, None)))
}
