// Measures what BGRA to I420 costs through the same libyuv entry point the capture path uses.
// Synthetic input, so the number is the conversion itself and does not need screen recording
// permission to produce.
//
// cargo run --release --example convert-bench -- --width=3840 --height=2160 --frames=60

use docopt::Docopt;
use hbb_common::{
    env_logger::{init_from_env, Env, DEFAULT_FILTER_ENV},
    ResultType,
};
use std::time::{Duration, Instant};

const USAGE: &'static str = "
Synthetic BGRA to I420 conversion benchmark.

Usage:
  convert-bench [--width=W] [--height=H] [--frames=N]
  convert-bench (-h | --help)

Options:
  -h --help     Show this screen.
  --width=W     Frame width [default: 3840].
  --height=H    Frame height [default: 2160].
  --frames=N    Frames to convert [default: 60].
";

#[derive(Debug, serde::Deserialize)]
struct Args {
    flag_width: usize,
    flag_height: usize,
    flag_frames: usize,
}

fn main() {
    init_from_env(Env::default().filter_or(DEFAULT_FILTER_ENV, "error"));
    let args: Args = Docopt::new(USAGE)
        .and_then(|d| d.deserialize())
        .unwrap_or_else(|e| e.exit());

    let width = args.flag_width;
    let height = args.flag_height;
    let frame = bgra(width, height);
    println!(
        "{width}x{height} BGRA, {} MiB per frame, {} MiB out",
        frame.len() / (1024 * 1024),
        yuv_len(width, height) / (1024 * 1024)
    );

    if let Err(e) = run(&frame, width, height, args.flag_frames) {
        println!("{e}");
    }
}

fn run(frame: &[u8], width: usize, height: usize, frames: usize) -> ResultType<()> {
    let src_stride = width * 4;
    let mut yuv = vec![0u8; yuv_len(width, height)];
    let (y_len, cw, ch) = plane_lengths(width, height);
    let chroma_stride = cw;

    let convert = |yuv: &mut [u8]| {
        let (y, rest) = yuv.split_at_mut(y_len);
        let (u, v) = rest.split_at_mut(cw * ch);
        // SAFETY: y, u and v are separate mutable slices covering exactly the plane sizes libyuv
        // writes: y_len = width * height, and cw * ch for each chroma plane.
        unsafe {
            scrap::ARGBToI420(
                frame.as_ptr(),
                src_stride as _,
                y.as_mut_ptr(),
                width as _,
                u.as_mut_ptr(),
                chroma_stride as _,
                v.as_mut_ptr(),
                chroma_stride as _,
                width as _,
                height as _,
            );
        }
    };

    // One warm-up pass so the page faults are not part of the average.
    convert(&mut yuv);

    let mut total = Duration::ZERO;
    let mut worst = Duration::ZERO;
    for _ in 0..frames {
        let start = Instant::now();
        convert(&mut yuv);
        let elapsed = start.elapsed();
        total += elapsed;
        worst = worst.max(elapsed);
    }

    let per_frame = total / frames as u32;
    println!(
        "{:?} per frame, worst {:?}, sustainable {:0.1} fps",
        per_frame,
        worst,
        1.0 / per_frame.as_secs_f64()
    );

    // would_block_if_equal compares the whole frame then copies it, both per frame.
    let mut previous = frame.to_vec();
    let mut compare_total = Duration::ZERO;
    for _ in 0..frames {
        let start = Instant::now();
        if frame != &previous[..] {
            previous.copy_from_slice(frame);
        }
        compare_total += start.elapsed();
    }
    let compare = compare_total / frames as u32;
    println!(
        "equal-check + copy {:?} per frame, sustainable {:0.1} fps",
        compare,
        1.0 / compare.as_secs_f64()
    );
    println!(
        "capture thread total {:?} per frame -> {:0.1} fps",
        per_frame + compare,
        1.0 / (per_frame + compare).as_secs_f64()
    );
    Ok(())
}

fn plane_lengths(width: usize, height: usize) -> (usize, usize, usize) {
    let cw = width.div_ceil(2);
    let ch = height.div_ceil(2);
    (width * height, cw, ch)
}

fn yuv_len(width: usize, height: usize) -> usize {
    let (y, cw, ch) = plane_lengths(width, height);
    y + 2 * cw * ch
}

fn bgra(width: usize, height: usize) -> Vec<u8> {
    let mut data = vec![0u8; width * height * 4];
    for y in 0..height {
        for x in 0..width {
            let i = (y * width + x) * 4;
            data[i] = (x + y) as u8;
            data[i + 1] = (x * 3 + y) as u8;
            data[i + 2] = (x + y * 5) as u8;
            data[i + 3] = 255;
        }
    }
    data
}
