//! Kiểm chứng chất lượng nhận diện trên fixture thật của bản gốc:
//! hiệu chỉnh trên thế cờ xuất phát rồi nhận diện thế cờ khác cùng theme.

use duckchess::game::{board_fen_of_fen, STARTING_FEN};
use duckchess::vision::{crop_region, locate_board, Recognizer};

fn load(name: &str) -> Option<image::DynamicImage> {
    let bytes = std::fs::read(format!("tests/fixtures/{name}")).ok()?;
    image::load_from_memory(&bytes).ok()
}

fn board_crop(img: &image::DynamicImage) -> image::RgbImage {
    let region = locate_board(img).expect("phải tìm thấy bàn cờ");
    crop_region(img, &region)
}

#[test]
fn calibrated_recognition_recovers_start_position() {
    let Some(img) = load("new_theme_start.png") else {
        eprintln!("thiếu fixture, bỏ qua");
        return;
    };
    let crop = board_crop(&img);
    let mut rec = Recognizer::default();
    rec.calibrate(&crop, STARTING_FEN, true);
    assert!(rec.calibrated);
    assert!(rec.class_count() >= 13, "thiếu lớp: {}", rec.class_count());

    let out = rec.recognize(&crop);
    eprintln!(
        "start FEN: {} (conf {:.2}, {} lớp, {} mẫu)",
        out.board_fen,
        out.confidence,
        rec.class_count(),
        rec.sample_count()
    );
    assert_eq!(out.board_fen, board_fen_of_fen(STARTING_FEN));
    assert!(out.confidence > 0.9, "conf thấp: {}", out.confidence);
}

#[test]
fn calibrated_recognizer_generalizes_to_other_position() {
    let Some(start) = load("new_theme_start.png") else {
        eprintln!("thiếu fixture, bỏ qua");
        return;
    };
    let Some(pos) = load("new_theme_after_e4_d5.png") else {
        eprintln!("thiếu fixture, bỏ qua");
        return;
    };
    let mut rec = Recognizer::default();
    rec.calibrate(&board_crop(&start), STARTING_FEN, true);

    let out = rec.recognize(&board_crop(&pos));
    eprintln!("sau e4 d5: {} (conf {:.2})", out.board_fen, out.confidence);
    assert_eq!(
        out.board_fen,
        "rnbqkbnr/ppp1pppp/8/3p4/4P3/8/PPPP1PPP/RNBQKBNR"
    );
}

#[test]
fn calibrated_recognizer_handles_black_orientation() {
    let Some(start) = load("new_theme_start.png") else {
        eprintln!("thiếu fixture, bỏ qua");
        return;
    };
    let Some(pos) = load("black_view_after_nc3_d5_nf3.png") else {
        eprintln!("thiếu fixture, bỏ qua");
        return;
    };
    let mut rec = Recognizer::default();
    rec.calibrate(&board_crop(&start), STARTING_FEN, true);
    rec.orientation_white = false;

    let out = rec.recognize(&board_crop(&pos));
    eprintln!("black view: {} (conf {:.2})", out.board_fen, out.confidence);
    assert_eq!(
        out.board_fen,
        "rnbqkbnr/ppp1pppp/8/3p4/8/2N2N2/PPPPPPPP/R1BQKB1R"
    );
}

#[test]
fn calibration_data_roundtrips_through_disk() {
    let Some(start) = load("new_theme_start.png") else {
        eprintln!("thiếu fixture, bỏ qua");
        return;
    };
    let Some(pos) = load("new_theme_after_e4_d5.png") else {
        eprintln!("thiếu fixture, bỏ qua");
        return;
    };
    let mut rec = Recognizer::default();
    rec.calibrate(&board_crop(&start), STARTING_FEN, true);
    let path = std::env::temp_dir().join(format!("duckchess_calib_{}.json", std::process::id()));
    rec.save(&path).expect("ghi calibration");
    let loaded = Recognizer::load(&path);
    let _ = std::fs::remove_file(&path);
    assert!(loaded.calibrated);
    assert_eq!(loaded.class_count(), rec.class_count());
    let out = loaded.recognize(&board_crop(&pos));
    assert_eq!(
        out.board_fen,
        "rnbqkbnr/ppp1pppp/8/3p4/4P3/8/PPPP1PPP/RNBQKBNR"
    );
}

#[test]
fn calibrated_recognizer_handles_midgame_position() {
    let Some(start) = load("new_theme_start.png") else {
        eprintln!("thiếu fixture, bỏ qua");
        return;
    };
    let Some(pos) = load("long_game_after_d7_b6.png") else {
        eprintln!("thiếu fixture, bỏ qua");
        return;
    };
    let mut rec = Recognizer::default();
    rec.calibrate(&board_crop(&start), STARTING_FEN, true);
    let out = rec.recognize(&board_crop(&pos));
    eprintln!("midgame FEN: {} (conf {:.2})", out.board_fen, out.confidence);

    // Không khẳng định FEN chính xác (đây là ảnh thật, có highlight),
    // nhưng thế cờ phải hợp lệ: đúng 1 vua mỗi bên, tốt ≤ 8, tổng ≤ 32.
    let mut kings_white = 0;
    let mut kings_black = 0;
    let mut pawns_white = 0;
    let mut pawns_black = 0;
    let mut total = 0;
    for ch in out.labels {
        match ch {
            'K' => kings_white += 1,
            'k' => kings_black += 1,
            'P' => pawns_white += 1,
            'p' => pawns_black += 1,
            '.' => {}
            _ => {}
        }
        if ch != '.' {
            total += 1;
        }
    }
    assert_eq!(kings_white, 1, "vua trắng: {kings_white}");
    assert_eq!(kings_black, 1, "vua đen: {kings_black}");
    assert!(pawns_white <= 8 && pawns_black <= 8, "quá nhiều tốt");
    assert!(total <= 32, "quá nhiều quân: {total}");
}
