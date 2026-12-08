// Measures what one capture + convert + encode cycle actually costs, so the frame rate a
// session can reach on this machine is a measurement rather than a guess.
//
// cargo run --release --example capture-bench --features hwcodec -- --fps=60 --seconds=10

use base::message_proto::{video_frame, VideoFrame};
use docopt::Docopt;
use hbb_common::{
    bail,
    env_logger::{init_from_env, Env, DEFAULT_FILTER_ENV},
    log, ResultType,
};
use scrap::{
    codec::{base_bitrate, fps_scale, EncoderApi, EncoderCfg, Quality},
    hwcodec::{HwRamEncoder, HwRamEncoderConfig},
    Capturer, CodecFormat, Display, TraitCapturer, VpxEncoder, VpxEncoderConfig, VpxVideoCodecId,
};
use std::{
    io::Write,
    time::{Duration, Instant},
};

const USAGE: &'static str = "
Capture and encode benchmark.

Usage:
  capture-bench [--fps=FPS] [--seconds=SECONDS] [--codec=CODEC] [--pace=MODE]
  capture-bench (-h | --help)

Options:
  -h --help             Show this screen.
  --fps=FPS             Frames per second to pace capture at [default: 60].
  --seconds=SECONDS     How long to sample [default: 10].
  --codec=CODEC         vp9, h264 or h265 [default: h264].
  --pace=MODE           sleep: sleep whatever is left of the interval, as the video
                        service does. deadline: sleep against a fixed clock, so a
                        long cycle is owed back instead of being added [default: sleep].
";

#[derive(Debug, serde::Deserialize)]
struct Args {
    flag_fps: u32,
    flag_seconds: u64,
    flag_codec: String,
    flag_pace: String,
}

fn main() {
    init_from_env(Env::default().filter_or(DEFAULT_FILTER_ENV, "info"));
    let args: Args = Docopt::new(USAGE)
        .and_then(|d| d.deserialize())
        .unwrap_or_else(|e| e.exit());

    let mut displays = Display::all().unwrap();
    let mut index = 0;
    for i in 0..displays.len() {
        if displays[i].is_primary() {
            index = i;
            break;
        }
    }
    let display = displays.remove(index);
    let mut c = Capturer::new(display).unwrap();
    let (width, height) = (c.width(), c.height());
    let fps = args.flag_fps.max(1);
    let spf = Duration::from_secs_f64(1.0 / fps as f64);
    println!(
        "{width}x{height} at {fps} fps, {} MiB per BGRA frame, model budget {} kbps",
        width * height * 4 / (1024 * 1024),
        budget(&args.flag_codec, width, height, fps),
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

    let mut yuv = Vec::new();
    let mut mid_data = Vec::new();
    let mut stats = Stats::default();
    // `sleep` paces like the video service: wait the rest of the interval after a cycle that
    // fits, and let a cycle that overruns push the next one back. `deadline` waits against a fixed
    // clock instead, so the pipeline cost shows up as a shortfall in fps rather than in every
    // interval growing.
    let pace_sleep = args.flag_pace != "deadline";
    let deadline = Instant::now() + Duration::from_secs(args.flag_seconds);
    let mut next_at = Instant::now();

    while Instant::now() < deadline {
        let cycle = Instant::now();

        match c.frame(spf) {
            Ok(frame) => {
                let captured = Instant::now();
                let input = match frame.to(encoder.yuvfmt(), &mut yuv, &mut mid_data) {
                    Ok(input) => input,
                    Err(e) => {
                        stats.convert_errors += 1;
                        log::error!("convert: {e}");
                        continue;
                    }
                };
                let converted = Instant::now();
                let ms = cycle.elapsed().as_millis() as i64;
                let encoded = encoder.encode_to_message(input, ms);
                let finished = Instant::now();

                match encoded {
                    Ok(vf) => {
                        stats.frames += 1;
                        stats.bytes += frame_bytes(&vf);
                        stats.capture += captured - cycle;
                        stats.convert += converted - captured;
                        stats.encode += finished - converted;
                        stats.cycle += finished - cycle;
                    }
                    Err(e) => {
                        stats.encode_errors += 1;
                        log::error!("encode: {e}");
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                stats.identical += 1;
                stats.cycle += cycle.elapsed();
            }
            Err(e) => {
                stats.capture_errors += 1;
                log::error!("capture: {e}");
                stats.cycle += cycle.elapsed();
            }
        }

        // Keep the capture honest: without this the loop spins as fast as the display updates.
        if pace_sleep {
            let elapsed = cycle.elapsed();
            if elapsed < spf {
                std::thread::sleep(spf - elapsed);
            }
            next_at = Instant::now();
        } else {
            next_at += spf;
            let now = Instant::now();
            if next_at > now {
                // Sleeping the whole remainder overshoots by a few ms on macOS, which is the
                // difference between 60 and 47 fps; the last stretch is a spin instead.
                let rest = next_at - now;
                if rest > Duration::from_millis(6) {
                    std::thread::sleep(rest - Duration::from_millis(6));
                }
                while Instant::now() < next_at {
                    std::hint::spin_loop();
                }
            } else {
                // A cycle longer than the interval: skip the missed slots rather than trying to
                // catch up, and report the loss as fps.
                let behind = now - next_at;
                next_at += spf * (1 + (behind.as_nanos() / spf.as_nanos()) as u32);
            }
        }
        print!("\r{}/{}", stats.frames, args.flag_seconds * fps as u64);
        std::io::stdout().flush().ok();
    }
    println!();

    let measured = stats.frames as f64 / args.flag_seconds as f64;
    println!("reached {measured:.1} fps (asked for {fps})");
    println!(
        "identical frames {} / capture errors {} / convert errors {} / encode errors {}",
        stats.identical, stats.capture_errors, stats.convert_errors, stats.encode_errors
    );
    if stats.frames > 0 {
        let n = stats.frames as u32;
        println!(
            "per frame: capture {:?} / convert {:?} / encode {:?} / cycle {:?}",
            stats.capture / n,
            stats.convert / n,
            stats.encode / n,
            stats.cycle / n
        );
        println!(
            "delivered {:.2} Mbps over {} frames",
            stats.bytes as f64 * 8.0 / args.flag_seconds as f64 / 1_000_000.0,
            stats.frames
        );
    }
}

fn frame_bytes(vf: &VideoFrame) -> usize {
    fn sum(frames: &base::message_proto::EncodedVideoFrames) -> usize {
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

#[derive(Default)]
struct Stats {
    frames: u64,
    identical: u64,
    capture_errors: u64,
    convert_errors: u64,
    encode_errors: u64,
    bytes: usize,
    capture: Duration,
    convert: Duration,
    encode: Duration,
    cycle: Duration,
}

fn budget(codec: &str, width: usize, height: usize, fps: u32) -> u32 {
    let ratio = Quality::Balanced.ratio();
    match codec {
        "h264" => HwRamEncoder::calc_bitrate(width, height, ratio, true, fps),
        "h265" => HwRamEncoder::calc_bitrate(width, height, ratio, false, fps),
        _ => {
            let bitrate = base_bitrate(width as _, height as _) as f32;
            ((bitrate * ratio) * fps_scale(fps)) as u32
        }
    }
}

fn open_encoder(
    codec: &str,
    width: usize,
    height: usize,
    fps: u32,
) -> ResultType<Box<dyn EncoderApi>> {
    let ratio = Quality::Balanced.ratio();
    let format = match codec {
        "h264" => CodecFormat::H264,
        "h265" => CodecFormat::H265,
        _ => CodecFormat::VP9,
    };
    match format {
        CodecFormat::H264 | CodecFormat::H265 => {
            let Some(info) = HwRamEncoder::try_get(format) else {
                bail!("no {codec} encoder on this machine");
            };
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
        _ => Ok(Box::new(VpxEncoder::new(
            EncoderCfg::VPX(VpxEncoderConfig {
                width: width as _,
                height: height as _,
                quality: ratio,
                codec: VpxVideoCodecId::VP9,
                keyframe_interval: None,
                fps,
            }),
            false,
        )?)),
    }
}
