//! Hai giao diện thật do người dùng cung cấp (Chess.com: bộ quân giả tưởng nền xanh có vân nứt, và bộ xanh dương – trắng).
//! Thế sau nước đi được tạo bằng cách hoán đổi ô trong chính ảnh thật (giữ nguyên quân và nền).
use std::sync::Arc;
use duckchess_core::chessx::*;
use duckchess_core::game::GameState;
use duckchess_core::imgops::Img;
use duckchess_core::live::{LiveEngine, LiveStatus};
use duckchess_core::locate::locate_board;
use duckchess_core::vision::*;

const E4E5: &str = "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR";
const D4: &str = "rnbqkbnr/pppp1ppp/8/4p3/3PP3/8/PPP2PPP/RNBQKBNR";

fn ld(n: &str, f: &str) -> Img {
    Img::load(&std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/user_themes/{n}_{f}.jpg"))).unwrap()
}

fn on_page(img: &Img, bg: [u8; 3]) -> Img {
    let mut page = Img::new(1920, 1080);
    page.px.iter_mut().for_each(|p| *p = bg);
    for y in 0..img.h { for x in 0..img.w { page.px[(140 + y) * 1920 + 640 + x] = img.at(x, y); } }
    page
}

#[test]
fn user_themes_calibrate_recognize_and_track() {
    for name in ["fantasy", "blue"] {
        for bg in [[22, 24, 28], [240, 241, 243]] {
            let p = std::env::temp_dir().join(format!("ut-{name}-{}-{}.json", bg[0], std::process::id()));
            let _ = std::fs::remove_file(&p);
            let mut live = LiveEngine::new(TemplateRecognizer::new(&p).unwrap(), Arc::new(GameState::new()), 2, 1.8, 0.65);
            let screens: Vec<Img> = ["start", "e4e5", "d4"].iter().map(|f| on_page(&ld(name, f), bg)).collect();
            let mut calibrated = false;
            for _ in 0..4 { calibrated |= live.step(&screens[0]).status == LiveStatus::AutoCalibrated; }
            assert!(calibrated, "{name}: không tự hiệu chỉnh");
            let mut moves = vec![];
            for _ in 0..4 { let s = live.step(&screens[1]); if s.status == LiveStatus::Advanced { moves = s.moves_uci; break; } }
            assert_eq!(moves, vec!["e2e4", "e7e5"], "{name}");
            let mut moves = vec![];
            for _ in 0..4 { let s = live.step(&screens[2]); if s.status == LiveStatus::Advanced { moves = s.moves_uci; break; } }
            assert_eq!(moves, vec!["d2d4"], "{name}");
            assert_eq!(live.game.snapshot().board_fen, D4);
        }
    }
}

#[test]
fn user_themes_tight_crop_recognition() {
    for name in ["fantasy", "blue"] {
        let p = std::env::temp_dir().join(format!("ut-tight-{name}-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let mut r = TemplateRecognizer::new(&p).unwrap();
        let start = ld(name, "start");
        let reg = locate_board(&start).unwrap();
        r.calibrate(&reg.crop(&start), STARTING_FEN, Orientation::White).unwrap();
        for (f, want) in [("e4e5", E4E5), ("d4", D4)] {
            let img = ld(name, f);
            let got = r.recognize(&locate_board(&img).map(|x| x.crop(&img)).unwrap_or(img)).unwrap();
            assert_eq!(got.board_fen, want, "{name} {f}");
            assert!(got.confidence > 0.9, "{name} {f}: {}", got.confidence);
        }
    }
}

#[test]
fn switching_theme_mid_session_detects_new_game_and_keeps_tracking() {
    let p = std::env::temp_dir().join(format!("ut-switch-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&p);
    let mut live = LiveEngine::new(TemplateRecognizer::new(&p).unwrap(), Arc::new(GameState::new()), 2, 1.8, 0.65);
    let bg = [22, 24, 28];
    let (a0, a1) = (on_page(&ld("fantasy", "start"), bg), on_page(&ld("fantasy", "e4e5"), bg));
    let (b0, b1) = (on_page(&ld("blue", "start"), bg), on_page(&ld("blue", "e4e5"), bg));
    for _ in 0..4 { live.step(&a0); }
    for _ in 0..4 { live.step(&a1); }
    let mut new_game = false;
    for _ in 0..5 { if live.step(&b0).status == LiveStatus::NewGame { new_game = true; break; } }
    assert!(new_game);
    let mut moves = vec![];
    for _ in 0..5 { let s = live.step(&b1); if s.status == LiveStatus::Advanced { moves = s.moves_uci; break; } }
    assert_eq!(moves, vec!["e2e4", "e7e5"]);
}
