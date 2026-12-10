//! Kiểm thử mạng: tải Stockfish thật → chạy phân tích → xoá. Bỏ qua nếu đặt DUCKCHESS_SKIP_NET=1.
use duckchess_core::config::Settings;
use duckchess_core::engine::StockfishService;
use duckchess_core::stockfish_install as si;

#[test]
fn download_run_and_uninstall() {
    if std::env::var("DUCKCHESS_SKIP_NET").is_ok() { return; }
    let tmp = std::env::temp_dir().join(format!("duckchess-sf-{}", std::process::id()));
    std::env::set_var("HOME", &tmp);
    std::env::remove_var("LOCALAPPDATA");
    std::env::set_var("PATH", "/usr/bin:/bin"); // không thấy Stockfish hệ thống
    let settings = Settings::load();
    let svc = StockfishService::new(&settings);
    assert!(!svc.available(), "không được có Stockfish trước khi cài");
    let last = std::cell::Cell::new(0u64);
    let bin = si::install(15.0, &|p| if let si::Progress::Downloading { received, .. } = p { last.set(last.get().max(received)) }).expect("cài thành công");
    assert!(bin.is_file());
    svc.reload();
    assert!(svc.available());
    let a = svc.analyze_sync(duckchess_core::chessx::STARTING_FEN, Some(250), Some(2), None, None).unwrap();
    assert!(a.best_move.is_some());
    println!("đã chạy {:?}, depth {:?}", bin, a.depth);
    svc.close();
    assert!(si::uninstall().unwrap());
    svc.reload();
    assert!(!svc.available());
    assert!(!si::uninstall().unwrap());
    let _ = std::fs::remove_dir_all(tmp);
}
