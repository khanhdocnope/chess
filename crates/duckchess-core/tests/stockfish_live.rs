//! Kiểm thử tích hợp với Stockfish thật (bỏ qua nếu không có Stockfish trong PATH).
use duckchess_core::config::Settings;
use duckchess_core::engine::StockfishService;

#[test]
fn analyzes_start_position() {
    let settings = Settings::load();
    let svc = StockfishService::new(&settings);
    if !svc.available() {
        eprintln!("bỏ qua: không có Stockfish");
        return;
    }
    let a = svc.analyze_sync(duckchess_core::chessx::STARTING_FEN, Some(300), Some(3), None, None).unwrap();
    assert_eq!(a.lines.len(), 3);
    assert!(a.best_move.is_some());
    assert!(a.depth.unwrap_or(0) >= 5);
    println!("best={:?} san={:?} depth={:?} eval={:?}", a.best_move, a.san, a.depth, a.evaluation);
    // Hủy giữa chừng
    let cancel = std::sync::atomic::AtomicBool::new(true);
    assert!(svc.analyze_sync(duckchess_core::chessx::STARTING_FEN, Some(300), Some(1), Some(&cancel), None).is_err());
    // Elo giới hạn
    let b = svc.analyze_sync("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1", Some(150), Some(1), None, Some(1350)).unwrap();
    assert!(b.best_move.is_some());
    svc.close();
}
