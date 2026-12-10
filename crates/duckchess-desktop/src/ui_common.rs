//! Widget dùng chung cho 3 tab: khung mục có tiêu đề, pill trạng thái và hàng gợi ý.
//! Giữ một nhịp trình bày thống nhất để các tab không bị mỗi nơi một kiểu.

use eframe::egui::{self, Color32, RichText, Ui};

/// Vàng hổ phách — màu nhấn cho hành động chính và lựa chọn.
pub const ACCENT: Color32 = Color32::from_rgb(0xD9, 0xA4, 0x41);
/// Xanh lá dịu — gợi ý tốt nhất / trạng thái tốt.
pub const GOOD: Color32 = Color32::from_rgb(0x7F, 0xB0, 0x69);
/// Xanh lam nhạt — nước thiên tài.
pub const BRILLIANT: Color32 = Color32::from_rgb(0x5E, 0xC8, 0xD8);
/// Đỏ dịu — trạng thái cần xử lý (chưa hiệu chỉnh, lỗi).
pub const WARN: Color32 = Color32::from_rgb(0xE0, 0x7A, 0x5F);
/// Chữ phụ mờ.
pub const MUTED: Color32 = Color32::from_rgb(0xA7, 0x9B, 0x8A);

/// Một mục có tiêu đề đậm nhỏ + đường kẻ phân cách, nội dung do `add` vẽ.
pub fn section<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let resp = ui.vertical(|ui| {
        ui.add_space(4.0);
        ui.label(RichText::new(title).strong().size(13.0));
        ui.separator();
        add(ui)
    });
    resp.inner
}

#[derive(Clone, Copy)]
pub enum PillTone {
    Good,
    Warn,
    Muted,
}

/// Nhãn trạng thái một dòng, màu theo mức độ.
pub fn pill(ui: &mut Ui, text: &str, tone: PillTone) {
    let col = match tone {
        PillTone::Good => GOOD,
        PillTone::Warn => WARN,
        PillTone::Muted => MUTED,
    };
    ui.label(RichText::new(text).strong().color(col));
}

/// Một hàng gợi ý: nhãn phân loại (màu) + nước đi (đậm) + lý do (mờ).
pub fn suggestion_row(ui: &mut Ui, tag: &str, main: &str, detail: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(tag).color(color).strong());
        ui.label(RichText::new(main).strong());
        if !detail.is_empty() {
            ui.label(RichText::new(detail).weak());
        }
    });
}
