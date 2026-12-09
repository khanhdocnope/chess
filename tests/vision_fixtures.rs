//! Kiểm chứng định vị bàn cờ trên ảnh chụp thật (fixtures từ repo gốc).

use duckchess::vision::locate_board;

fn load(name: &str) -> Option<image::DynamicImage> {
    let path = format!("tests/fixtures/{name}");
    let bytes = std::fs::read(path).ok()?;
    image::load_from_memory(&bytes).ok()
}

#[test]
fn locates_real_board_on_lichess_screenshot() {
    let Some(img) = load("lichess_before.png") else {
        eprintln!("thiếu fixture, bỏ qua");
        return;
    };
    let region = locate_board(&img).expect("phải tìm thấy bàn cờ trong ảnh Lichess");
    eprintln!(
        "ảnh {}x{} → bàn cờ x={} y={} size={}",
        img.width(),
        img.height(),
        region.x,
        region.y,
        region.size
    );
    let cover = region.size as f32 / img.width().min(img.height()) as f32;
    assert!(cover > 0.6, "vùng bàn cờ quá nhỏ: {cover}");
}

#[test]
fn locates_green_theme_board() {
    let Some(img) = load("new_theme_start.png") else {
        eprintln!("thiếu fixture, bỏ qua");
        return;
    };
    let region = locate_board(&img).expect("phải tìm thấy bàn cờ");
    let cover = region.size as f32 / img.width().min(img.height()) as f32;
    eprintln!(
        "ảnh {}x{} → x={} y={} size={} (phủ {:.0}%)",
        img.width(),
        img.height(),
        region.x,
        region.y,
        region.size,
        cover * 100.0
    );
    assert!(cover > 0.85, "vùng bàn cờ quá nhỏ: {cover}");
}
