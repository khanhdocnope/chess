//! Đối chiếu với các ca kiểm thử dùng ảnh thật của bản Python (tests/test_recognizer.py).
use duckchess_core::chessx::*;
use duckchess_core::imgops::Img;
use duckchess_core::vision::*;
use std::path::PathBuf;

fn fx(name: &str) -> Img {
    Img::load(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)).unwrap()
}
fn tmp(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("duckchess-test-{name}-{}.json", std::process::id()))
}

#[test]
fn real_black_view_tracks_occupancy() {
    let start = fx("new_theme_start.png");
    let current = fx("black_view_after_nc3_d5_nf3.png");
    let expected = "rnbqkbnr/ppp1pppp/8/3p4/8/2N2N2/PPPPPPPP/R1BQKB1R";
    let mut r = TemplateRecognizer::new(&tmp("a")).unwrap();
    r.calibrate(&start, STARTING_FEN, Orientation::White).unwrap();
    r.set_orientation(Orientation::Black);
    let res = r.recognize(&current).unwrap();
    let occ = r.recognize_occupancy(&current).unwrap();
    let _ = r.recognize_piece_colors(&current).unwrap();
    assert_eq!(res.board_fen, expected);
    assert!(res.confidence > 0.9, "{}", res.confidence);
    assert_eq!(occ.occupied, parse_placement(expected).unwrap().occupied().0);
    assert!(occ.confidence > 0.9);
}

#[test]
fn c3_knight_regression_and_colors() {
    let start = fx("new_theme_start.png");
    let current = fx("regressions/c3-knight-misread-board.png");
    let expected = "rnbqkb1r/pp3ppp/2p2n2/3p2B1/3QP3/2N3P1/PPP2P1P/R3KBNR";
    let mut r = TemplateRecognizer::new(&tmp("b")).unwrap();
    r.calibrate(&start, STARTING_FEN, Orientation::White).unwrap();
    r.set_orientation(Orientation::Black);
    let res = r.recognize(&current).unwrap();
    let occ = r.recognize_occupancy(&current).unwrap();
    let colors = r.recognize_piece_colors(&current).unwrap();
    let eb = parse_placement(expected).unwrap();
    assert_eq!(res.board_fen, expected);
    assert!(res.confidence > 0.9);
    assert_eq!(occ.occupied, eb.occupied().0);
    assert_eq!(colors.white, eb.white().0);
    assert_eq!(colors.black, eb.black().0);
    assert!(colors.confidence > 0.9);
}

#[test]
fn calibration_round_trip_save_load() {
    let start = fx("new_theme_start.png");
    let path = tmp("c");
    let mut r = TemplateRecognizer::new(&path).unwrap();
    r.calibrate(&start, STARTING_FEN, Orientation::White).unwrap();
    assert!(path.exists());
    let loaded = TemplateRecognizer::new(&path).unwrap();
    assert_eq!(loaded.recognize(&start).unwrap().board_fen, "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR");
    let _ = std::fs::remove_file(path);
}

#[test]
fn rejects_wrong_fen_for_real_image() {
    let img = fx("new_theme_after_e4_d5.png");
    let mut r = TemplateRecognizer::new(&tmp("d")).unwrap();
    assert!(r.calibrate(&img, STARTING_FEN, Orientation::White).is_err());
    assert!(!r.calibrated());
}

use duckchess_core::highlight::*;
use duckchess_core::locate::*;

fn names(p: (shakmaty::Square, shakmaty::Square)) -> std::collections::BTreeSet<String> {
    [p.0.to_string(), p.1.to_string()].into_iter().collect()
}

#[test]
fn highlighted_squares_and_standard_start() {
    let current = fx("black_view_after_nc3_d5_nf3.png");
    let f = Frame::new(&current).unwrap();
    let h = infer_highlighted_squares(&f, Orientation::Black).unwrap();
    assert_eq!(names(h), ["b1".to_string(), "c3".to_string()].into_iter().collect());
    assert!(looks_like_standard_start(&fx("new_theme_start.png")));
    assert!(!looks_like_standard_start(&fx("new_theme_after_e4_d5.png")));
    assert!(!looks_like_standard_start(&fx("lichess_before.png")));
}

#[test]
fn locates_board_in_loose_region() {
    let board = fx("new_theme_after_e4_d5.png");
    let board = duckchess_core::imgops::resize_img(&board, 560, 560);
    let mut canvas = duckchess_core::imgops::Img::new(1013, 1013);
    for y in 0..1013 { for x in 0..1013 { canvas.px[y * 1013 + x] = [0, (x * 90 / 1013) as u8, 0]; } }
    for y in 0..560 { for x in 0..560 { canvas.px[(116 + y) * 1013 + 304 + x] = board.at(x, y); } }
    let region = locate_board(&canvas).expect("tìm thấy bàn cờ");
    assert!((region.left as i64 - 304).abs() <= 18, "{region:?}");
    assert!((region.top as i64 - 116).abs() <= 18, "{region:?}");
    assert!((region.size as i64 - 560).abs() <= 24, "{region:?}");
    assert!(board_pattern_score(&region.crop(&canvas)) > 2.0);
}

#[test]
fn locates_board_in_fullscreen_and_reads_it() {
    let start = fx("new_theme_start.png");
    let mut r = TemplateRecognizer::new(&tmp("loc")).unwrap();
    r.calibrate(&start, STARTING_FEN, Orientation::White).unwrap();
    let cases = [
        ("regressions/c3-knight-misread-fullscreen.png", Orientation::Black, "rnbqkb1r/pp3ppp/2p2n2/3p2B1/3QP3/2N3P1/PPP2P1P/R3KBNR"),
        ("regressions/white-view-color-orientation-drift.png", Orientation::White, "rnbqkbnr/ppp2ppp/3p4/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R"),
    ];
    for (file, ori, expected) in cases {
        let img = fx(file);
        let region = locate_board(&img).unwrap_or_else(|| panic!("không dò được bàn cờ trong {file}"));
        r.set_orientation(ori);
        let res = r.recognize(&region.crop(&img)).unwrap();
        assert_eq!(res.board_fen, expected, "{file}");
        assert!(res.confidence > 0.88, "{file}: {}", res.confidence);
    }
}

#[test]
fn locates_light_themed_boards_on_light_page() {
    // Bàn 640 px đặt tại (700,150) trên trang sáng. Trước khi có bước tinh chỉnh, vùng dò lệch đúng một hàng ô (~80 px).
    for name in ["blue", "brown_lichess", "purple", "green_chesscom"] {
        let img = fx(&format!("themes/{name}_screen_e4e5.png"));
        let r = locate_board(&img).unwrap_or_else(|| panic!("{name}: không dò được"));
        assert!((r.left as i64 - 700).abs() <= 6 && (r.top as i64 - 150).abs() <= 6 && (r.size as i64 - 640).abs() <= 8, "{name}: {r:?}");
    }
}
