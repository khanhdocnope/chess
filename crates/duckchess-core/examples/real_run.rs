use std::sync::Arc;
use duckchess_core::chessx::*;
use duckchess_core::game::GameState;
use duckchess_core::imgops::Img;
use duckchess_core::live::{LiveEngine, LiveStatus};
use duckchess_core::locate::locate_board;
use duckchess_core::vision::*;

const E4E5: &str = "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR";
const D4: &str = "rnbqkbnr/pppp1ppp/8/4p3/3PP3/8/PPP2PPP/RNBQKBNR";
fn ld(n: &str, f: &str) -> Img { Img::load(std::path::Path::new(&format!("/tmp/real/{n}/{f}"))).unwrap() }
fn ok(b: bool) -> &'static str { if b { "OK" } else { "SAI" } }

fn new_live(tag: &str) -> LiveEngine {
    let p = std::env::temp_dir().join(format!("real-live-{tag}.json"));
    let _ = std::fs::remove_file(&p);
    LiveEngine::new(TemplateRecognizer::new(&p).unwrap(), Arc::new(GameState::new()), 2, 1.8, 0.65)
}

fn main() {
    for n in ["fantasy", "blue"] {
        println!("== {n}");
        // A) ảnh đã cắt đúng bàn
        let p = std::env::temp_dir().join(format!("real-a-{n}.json"));
        let _ = std::fs::remove_file(&p);
        let mut r = TemplateRecognizer::new(&p).unwrap();
        let start = ld(n, "start_white.png");
        let reg = locate_board(&start).unwrap();
        let cal = r.calibrate(&reg.crop(&start), STARTING_FEN, Orientation::White).is_ok();
        let rec = |f: &str| { let img = ld(n, f); let c = locate_board(&img).map(|r| r.crop(&img)).unwrap_or(img); r.recognize(&c).map(|x| (x.board_fen, x.confidence)).unwrap_or_default() };
        let (f1, c1) = rec("e4e5_white.png");
        let (f2, c2) = rec("d4_white.png");
        println!("  ảnh cắt:   hiệu chỉnh {}  | e4 e5 {} (tin cậy {:.2})  | +d4 {} (tin cậy {:.2})", ok(cal), ok(f1 == E4E5), c1, ok(f2 == D4), c2);
        // B) màn hình đầy, nền tối và sáng
        for page in ["dark", "light"] {
            let mut live = new_live(&format!("{n}-{page}"));
            let s0 = ld(n, &format!("screen_{page}_start.png"));
            let s1 = ld(n, &format!("screen_{page}_e4e5.png"));
            let s2 = ld(n, &format!("screen_{page}_d4.png"));
            let mut first = LiveStatus::Stabilizing;
            for _ in 0..4 { let s = live.step(&s0); if s.status == LiveStatus::AutoCalibrated { first = s.status; } }
            let mut adv1 = None;
            for _ in 0..4 { let s = live.step(&s1); if s.status == LiveStatus::Advanced { adv1 = Some(s.moves_uci.clone()); break; } }
            let mut adv2 = None;
            for _ in 0..4 { let s = live.step(&s2); if s.status == LiveStatus::Advanced { adv2 = Some(s.moves_uci.clone()); break; } }
            let fen_ok = live.game.snapshot().board_fen == D4;
            println!("  màn hình {page:<5}: tự hiệu chỉnh {} | 2 nước {:?} | +d4 {:?} | thế cuối {}", ok(first == LiveStatus::AutoCalibrated), adv1.unwrap_or_default(), adv2.unwrap_or_default(), ok(fen_ok));
        }
    }
    // C) đổi giao diện giữa chừng: fantasy → (ván mới) blue → blue đi 2 nước
    let mut live = new_live("switch");
    let (a0, a1) = (ld("fantasy", "screen_dark_start.png"), ld("fantasy", "screen_dark_e4e5.png"));
    let (b0, b1) = (ld("blue", "screen_dark_start.png"), ld("blue", "screen_dark_e4e5.png"));
    for _ in 0..4 { live.step(&a0); }
    for _ in 0..4 { live.step(&a1); }
    let mut sw = None;
    for _ in 0..5 { let s = live.step(&b0); if s.status == LiveStatus::NewGame || s.status == LiveStatus::AutoCalibrated { sw = Some(s.status); break; } }
    let mut adv = None;
    for _ in 0..5 { let s = live.step(&b1); if s.status == LiveStatus::Advanced { adv = Some(s.moves_uci); break; } }
    println!("== đổi giao diện giữa chừng: phát hiện ván mới {:?} | bám 2 nước ở giao diện mới {:?} | thế {}", sw, adv.clone().unwrap_or_default(), ok(live.game.snapshot().board_fen == E4E5));
}
