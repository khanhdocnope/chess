//! Mô phỏng vòng theo dõi trực tiếp bằng chuỗi ảnh thật (không cần màn hình).
use std::sync::Arc;
use duckchess_core::game::GameState;
use duckchess_core::imgops::Img;
use duckchess_core::live::*;
use duckchess_core::vision::TemplateRecognizer;

fn fx(n: &str) -> Img { Img::load(&std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(n)).unwrap() }

fn engine(tag: &str) -> LiveEngine {
    let path = std::env::temp_dir().join(format!("duckchess-live-{tag}-{}.json", std::process::id()));
    LiveEngine::new(TemplateRecognizer::new(&path).unwrap(), Arc::new(GameState::new()), 2, 1.8, 0.65)
}

#[test]
fn auto_calibrates_then_follows_moves_then_detects_new_game() {
    let mut e = engine("a");
    let start = fx("new_theme_start.png");
    assert_eq!(e.step(&start).status, LiveStatus::Stabilizing);
    assert_eq!(e.step(&start).status, LiveStatus::AutoCalibrated);

    let after = fx("new_theme_after_e4_d5.png");
    assert_eq!(e.step(&after).status, LiveStatus::Stabilizing);
    let s = e.step(&after);
    assert_eq!(s.status, LiveStatus::Advanced, "{:?}", s.detail);
    assert_eq!(s.moves_uci, vec!["e2e4", "d7d5"]);
    assert_eq!(e.step(&after).status, LiveStatus::Duplicate);

    // Ván mới: quay lại thế khai cuộc.
    e.step(&start);
    let s = e.step(&start);
    assert_eq!(s.status, LiveStatus::NewGame, "{:?}", s.detail);
    assert_eq!(e.game.snapshot().board_fen, "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR");
}

#[test]
fn finds_board_in_fullscreen_screenshot() {
    let mut e = engine("b");
    let start = fx("new_theme_start.png");
    e.step(&start);
    e.step(&start);
    let full = fx("regressions/white-view-color-orientation-drift.png");
    let mut last = e.step(&full);
    for _ in 0..4 { last = e.step(&full); }
    assert!(last.region.is_some(), "phải dò được bàn cờ trong ảnh toàn màn hình: {last:?}");
}

#[test]
fn reports_no_board_for_blank_screen() {
    let mut e = engine("c");
    let blank = Img::new(800, 600);
    assert_eq!(e.step(&blank).status, LiveStatus::NoBoard);
}

#[test]
fn ignores_excluded_window_with_decoy_board() {
    use duckchess_core::live::ExclRect;
    // Màn hình giả: "cửa sổ app" (bàn cờ mồi, ở bên trái) + ván thật (bên phải, đã đi e4 d5).
    let decoy = duckchess_core::imgops::resize_img(&fx("new_theme_start.png"), 420, 420);
    let real = duckchess_core::imgops::resize_img(&fx("new_theme_after_e4_d5.png"), 420, 420);
    let mut screen = Img::new(1400, 600);
    for p in screen.px.iter_mut() { *p = [30, 34, 40]; }
    for y in 0..420 { for x in 0..420 {
        screen.px[(90 + y) * 1400 + 60 + x] = decoy.at(x, y);
        screen.px[(90 + y) * 1400 + 800 + x] = real.at(x, y);
    } }
    let mut e = engine("excl");
    // Hiệu chỉnh từ thế khai cuộc nhìn thấy trong ảnh mồi → chỉ để có recognizer đã học giao diện.
    let start = fx("new_theme_start.png");
    e.step(&start); e.step(&start);
    e.reset_tracking();
    *e.exclusions.lock().unwrap() = vec![ExclRect { x: 30, y: 60, w: 480, h: 480 }];
    let mut last = e.step(&screen);
    for _ in 0..4 { last = e.step(&screen); }
    let (left, _, size) = last.region.expect("phải tìm thấy bàn cờ thật");
    assert!(left > 700, "đang nhìn nhầm bàn cờ mồi: left={left}");
    assert!((size as i64 - 420).abs() < 30);
    let pv = e.preview.lock().unwrap().clone().expect("có ảnh xem trước");
    assert_eq!(pv.excluded.len(), 1);
}
