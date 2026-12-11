//! Chạy nhận diện trên một thư mục theme: `cargo run --release --example theme_check -- /tmp/themes`
use std::path::PathBuf;
use std::sync::Arc;
use duckchess_core::chessx::*;
use duckchess_core::game::GameState;
use duckchess_core::imgops::Img;
use duckchess_core::live::{LiveEngine, LiveStatus};
use duckchess_core::vision::{Orientation, TemplateRecognizer};

const E4E5: &str = "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR";
const RUY: &str = "r1bqk2r/1pppbppp/p1n2n2/4p3/B3P3/5N2/PPPP1PPP/RNBQ1RK1";

fn main() {
    let root = PathBuf::from(std::env::args().nth(1).expect("thư mục theme"));
    let mut dirs: Vec<_> = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    println!("{:<18} {:>9} {:>8} {:>9} {:>8} {:>10} {:>10}", "theme", "calibrate", "e4e5", "ruy-trắng", "ruy-đen", "màn hình", "theo dõi");
    let mut totals = [0usize; 6];
    for d in &dirs {
        let name = d.file_name().unwrap().to_string_lossy().to_string();
        let ld = |f: &str| Img::load(&d.join(f)).unwrap();
        let tmp = std::env::temp_dir().join(format!("themecheck-{name}.json"));
        let _ = std::fs::remove_file(&tmp);
        let mut r = TemplateRecognizer::new(&tmp).unwrap();
        let cal = r.calibrate(&ld("start_white.png"), STARTING_FEN, Orientation::White).map(|_| ()).is_ok();
        let ok = |b: bool| if b { "OK" } else { "SAI" };
        let rec = |r: &TemplateRecognizer, f: &str, want: &str| -> (bool, f64) {
            match r.recognize(&ld(f)) { Ok(x) => (x.board_fen == want, x.confidence), Err(_) => (false, 0.0) }
        };
        let (e4, c1) = if cal { rec(&r, "e4e5_white.png", E4E5) } else { (false, 0.0) };
        let (rw, c2) = if cal { rec(&r, "ruy_white.png", RUY) } else { (false, 0.0) };
        r.set_orientation(Orientation::Black);
        let (rb, c3) = if cal { rec(&r, "ruy_black.png", RUY) } else { (false, 0.0) };
        // màn hình đầy: dò bàn cờ → nhận diện
        let mut scr_ok = false;
        if cal {
            r.set_orientation(Orientation::White);
            let screen = ld("screen_e4e5.png");
            if let Some(reg) = duckchess_core::locate::locate_board(&screen) {
                scr_ok = r.recognize(&reg.crop(&screen)).map(|x| x.board_fen == E4E5).unwrap_or(false);
            }
        }
        // theo dõi trực tiếp từ ảnh màn hình: tự hiệu chỉnh ở thế khai cuộc rồi bám 2 nước
        let tmp2 = std::env::temp_dir().join(format!("themecheck-live-{name}.json"));
        let _ = std::fs::remove_file(&tmp2);
        let mut live = LiveEngine::new(TemplateRecognizer::new(&tmp2).unwrap(), Arc::new(GameState::new()), 2, 1.8, 0.65);
        let (s0, s1) = (ld("screen_start.png"), ld("screen_e4e5.png"));
        let mut tracked = false;
        for _ in 0..4 { live.step(&s0); }
        for _ in 0..4 { if live.step(&s1).status == LiveStatus::Advanced { tracked = true; break; } }
        tracked &= live.game.snapshot().board_fen == E4E5;
        println!("{:<18} {:>9} {:>8} {:>9} {:>8} {:>10} {:>10}   conf {:.2}/{:.2}/{:.2}", name, ok(cal), ok(e4), ok(rw), ok(rb), ok(scr_ok), ok(tracked), c1, c2, c3);
        for (i, b) in [cal, e4, rw, rb, scr_ok, tracked].iter().enumerate() { if *b { totals[i] += 1; } }
    }
    println!("{:<18} {:>9} {:>8} {:>9} {:>8} {:>10} {:>10}", "TỔNG (đạt/tổng)", format!("{}/{}", totals[0], dirs.len()), format!("{}/{}", totals[1], dirs.len()), format!("{}/{}", totals[2], dirs.len()), format!("{}/{}", totals[3], dirs.len()), format!("{}/{}", totals[4], dirs.len()), format!("{}/{}", totals[5], dirs.len()));
}
