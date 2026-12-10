//! 诊断：实况播放（AVFoundation）能否打开并出帧。`cargo run -p picasa-ui --example probe_live -- <mov>`
fn main() {
    let path = std::env::args().nth(1).unwrap_or_else(|| {
        "/tmp/live-lib/IMG_0001.mov".to_string()
    });
    println!("opening {path}");
    let p = picasa_ui::live_photo::LivePlayer::open(std::path::Path::new(&path));
    match p {
        None => println!("open -> None"),
        Some(pl) => {
            println!("opened, duration={} ms", pl.duration_ms());
            let mut got = 0;
            for _ in 0..120 {
                if let Some((w, h, _)) = pl.grab() {
                    println!("frame {w}x{h}");
                    got += 1;
                    if got >= 3 {
                        break;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            println!("frames={got}");
        }
    }
}
