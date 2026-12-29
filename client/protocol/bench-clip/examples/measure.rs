//! Generate one raw loop on stdout for independent decoding and process RSS tests.
use nightjar_bench_clip::*;
use std::{
    io::{self, Write},
    time::Instant,
};
fn main() {
    let args: Vec<_> = std::env::args().collect();
    let spec = ClipSpec {
        codec: match args[1].as_str() {
            "h264" => Codec::H264,
            "hevc" => Codec::Hevc,
            "av1" => Codec::Av1,
            _ => panic!("expected h264, hevc or av1"),
        },
        width: args[2].parse().unwrap(),
        height: args[3].parse().unwrap(),
        fps_milli: args[4].parse().unwrap(),
        bitrate_kbps: args[5].parse().unwrap(),
        hdr: args[6] == "hdr",
    };
    let start = Instant::now();
    let clip = generate(&spec, &false.into(), &mut |_| {}).unwrap();
    eprintln!(
        "{spec:?} {} kbps {:?} {:?}",
        clip.actual_kbps,
        start.elapsed(),
        clip.access_units.iter().map(Vec::len).collect::<Vec<_>>()
    );
    let mut out = io::stdout().lock();
    for frame in clip.access_units {
        out.write_all(&frame).unwrap();
    }
}
