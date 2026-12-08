// Measures encoder throughput per frame at a chosen resolution, using synthetic frames so the
// numbers do not depend on what happens to be on screen.
//
// cargo run --release --example encode-bench --features hwcodec -- --width=3840 --height=2160 --fps=60

use docopt::Docopt;
use hbb_common::{
    bail,
    env_logger::{init_from_env, Env, DEFAULT_FILTER_ENV},
    ResultType,
};
use scrap::{
    codec::{base_bitrate, fps_scale, EncoderApi, EncoderCfg, Quality},
    hwcodec::{HwRamEncoder, HwRamEncoderConfig},
    CodecFormat, EncodeInput, VpxEncoder, VpxEncoderConfig, VpxVideoCodecId,
};
use std::{
    io::Write,
    time::{Duration, Instant},
};

const USAGE: &'static str = "
Synthetic encode benchmark.

Usage:
  encode-bench [--width=W] [--height=H] [--fps=FPS] [--codec=CODEC] [--frames=N]
  encode-bench (-h | --help)

Options:
  -h --help         Show this screen.
  --width=W         Frame width [default: 3840].
  --height=H        Frame height [default: 2160].
  --fps=FPS         Frame rate the bitrate model is asked for [default: 60].
  --codec=CODEC     vp9, vp8, h264 or h265 [default: h264].
  --frames=N        Frames to encode [default: 120].
";

#[derive(Debug, serde::Deserialize)]
struct Args {
    flag_width: usize,
    flag_height: usize,
    flag_fps: u32,
    flag_codec: String,
    flag_frames: usize,
}

fn main() {
    init_from_env(Env::default().filter_or(DEFAULT_FILTER_ENV, "error"));
    let args: Args = Docopt::new(USAGE)
        .and_then(|d| d.deserialize())
        .unwrap_or_else(|e| e.exit());

    let (width, height) = (args.flag_width, args.flag_height);
    let fps = args.flag_fps.max(1);
    let ratio = Quality::Balanced.ratio();

    println!(
        "{}x{} asking for {fps} fps, model budget {} kbps ({} at 30 fps)",
        width,
        height,
        budget(&args.flag_codec, width, height, fps),
        budget(&args.flag_codec, width, height, 30),
    );

    let mut encoder = match open_encoder(&args.flag_codec, width, height, fps) {
        Ok(encoder) => encoder,
        Err(e) => {
            println!("cannot open {}: {e}", args.flag_codec);
            return;
        }
    };
    println!(
        "encoder {}",
        if encoder.is_hardware() {
            "hardware"
        } else {
            "software"
        }
    );

    let mut yuv = i420(width, height);
    let mut stats = Stats::default();
    let start = Instant::now();

    for n in 0..args.flag_frames {
        // Move the pattern every frame so the encoder cannot skip it as unchanged.
        paint(&mut yuv, width, height, n as u8);
        let frame_start = Instant::now();
        match encoder.encode_to_message(EncodeInput::YUV(&yuv), (n as i64) * 1000 / fps as i64) {
            Ok(vf) => {
                let elapsed = frame_start.elapsed();
                stats.frames += 1;
                stats.bytes += frame_bytes(&vf);
                stats.encode += elapsed;
                stats.worst = stats.worst.max(elapsed);
            }
            Err(e) => {
                // A frame the encoder chose not to emit is still work it did.
                stats.encode += frame_start.elapsed();
                stats.errors += 1;
                if stats.errors == 1 {
                    println!("first encode error: {e}");
                }
            }
        }
        if n % 20 == 0 {
            print!("\r{n}/{}", args.flag_frames);
            let _ = std::io::stdout().flush();
        }
    }
    println!();

    let wall = start.elapsed();
    if stats.frames == 0 {
        println!("no frames were encoded");
        return;
    }
    let per_frame = stats.encode / stats.frames as u32;
    println!(
        "encoded {} frames in {wall:?}, {:?} per frame, worst {:?}",
        stats.frames, per_frame, stats.worst
    );
    println!(
        "sustainable {:0.1} fps (budget {:?} at {} fps)",
        1.0 / per_frame.as_secs_f64(),
        Duration::from_secs_f64(1.0 / fps as f64),
        fps
    );
    println!(
        "delivered {:.2} Mbps",
        stats.bytes as f64 * 8.0 / wall.as_secs_f64() / 1_000_000.0
    );
    println!("frames without output {}", stats.errors);
}

#[derive(Default)]
struct Stats {
    frames: usize,
    errors: usize,
    bytes: usize,
    encode: Duration,
    worst: Duration,
}

/// A moving gradient in I420, cheap to produce and never identical between frames.
fn i420(width: usize, height: usize) -> Vec<u8> {
    vec![0u8; width * height + 2 * (width.div_ceil(2) * height.div_ceil(2))]
}

fn paint(yuv: &mut [u8], width: usize, height: usize, phase: u8) {
    let luma = width * height;
    for y in 0..height {
        let row = y * width;
        for x in 0..width {
            yuv[row + x] = ((x + y + phase as usize) % 256) as u8;
        }
    }
    for (i, b) in yuv[luma..].iter_mut().enumerate() {
        *b = (i + phase as usize) as u8;
    }
}

fn frame_bytes(vf: &base::message_proto::VideoFrame) -> usize {
    use base::message_proto::{video_frame, EncodedVideoFrames};
    fn sum(frames: &EncodedVideoFrames) -> usize {
        frames.frames.iter().map(|f| f.data.len()).sum()
    }
    match &vf.union {
        Some(video_frame::Union::Vp8s(v)) => sum(v),
        Some(video_frame::Union::Vp9s(v)) => sum(v),
        Some(video_frame::Union::Av1s(v)) => sum(v),
        Some(video_frame::Union::H264s(v)) => sum(v),
        Some(video_frame::Union::H265s(v)) => sum(v),
        _ => 0,
    }
}

fn budget(codec: &str, width: usize, height: usize, fps: u32) -> u32 {
    let ratio = Quality::Balanced.ratio();
    match codec {
        "h264" => HwRamEncoder::calc_bitrate(width, height, ratio, true, fps),
        "h265" => HwRamEncoder::calc_bitrate(width, height, ratio, false, fps),
        _ => ((base_bitrate(width as _, height as _) as f32 * ratio) * fps_scale(fps)) as u32,
    }
}

fn open_encoder(
    codec: &str,
    width: usize,
    height: usize,
    fps: u32,
) -> ResultType<Box<dyn EncoderApi>> {
    let ratio = Quality::Balanced.ratio();
    match codec {
        "h264" | "h265" => {
            let format = if codec == "h264" {
                CodecFormat::H264
            } else {
                CodecFormat::H265
            };
            let Some(info) = HwRamEncoder::try_get(format) else {
                bail!("no {codec} encoder on this machine");
            };
            println!("hardware encoder {}", info.name);
            Ok(Box::new(HwRamEncoder::new(
                EncoderCfg::HWRAM(HwRamEncoderConfig {
                    name: info.name,
                    mc_name: info.mc_name,
                    width,
                    height,
                    quality: ratio,
                    keyframe_interval: None,
                    fps,
                }),
                false,
            )?))
        }
        "vp8" | "vp9" => Ok(Box::new(VpxEncoder::new(
            EncoderCfg::VPX(VpxEncoderConfig {
                width: width as _,
                height: height as _,
                quality: ratio,
                codec: if codec == "vp8" {
                    VpxVideoCodecId::VP8
                } else {
                    VpxVideoCodecId::VP9
                },
                keyframe_interval: None,
                fps,
            }),
            false,
        )?)),
        _ => bail!("unknown codec {codec}"),
    }
}
