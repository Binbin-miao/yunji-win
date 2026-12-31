//! ProEQ 曲线控件（对照 Python `widgets.EQCurveWidget`）。

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui,
    pos2, vec2,
};

use super::theme::*;
use crate::protocol::eqdata::{log_freqs, EqData};
use crate::protocol::targets::TargetCurve;

const F_MIN: f64 = 20.0;
const F_MAX: f64 = 20000.0;
const DB_MIN: f64 = -12.0;
const DB_MAX: f64 = 12.0;
const CURVE_POINTS: usize = 200;

/// 对数频率轴映射（0..1）。
fn freq_to_t(f: f64) -> f32 {
    let f = f.clamp(F_MIN, F_MAX);
    ((f.log10() - F_MIN.log10()) / (F_MAX.log10() - F_MIN.log10())) as f32
}

/// dB → 纵向比例（0 = 顶部 +12 dB，1 = 底部 -12 dB）。
fn db_to_t(db: f64) -> f32 {
    let db = db.clamp(DB_MIN, DB_MAX);
    (1.0 - (db - DB_MIN) / (DB_MAX - DB_MIN)) as f32
}

/// 对数轴线性插值（边界取端点）。
pub fn interp(freqs: &[f64], vals: &[f64], f: f64) -> f64 {
    if freqs.is_empty() || vals.is_empty() || freqs.len() != vals.len() {
        return 0.0;
    }
    if f <= freqs[0] {
        return vals[0];
    }
    let last = freqs.len() - 1;
    if f >= freqs[last] {
        return vals[last];
    }
    let mut lo = 0usize;
    let mut hi = last;
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if freqs[mid] <= f {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let (f0, v0) = (freqs[lo], vals[lo]);
    let (f1, v1) = (freqs[hi], vals[hi]);
    if f1 <= f0 {
        return v0;
    }
    let t = (f.log10() - f0.log10()) / (f1.log10() - f0.log10());
    v0 + (v1 - v0) * t
}

/// 曲线控件状态（缓存采样点）。
pub struct EqCurve {
    pub data: Option<EqData>,
    pub target: Option<TargetCurve>,
    pub freqs: Vec<f64>,
    pub dbs: Vec<f64>,
    pub target_dbs: Vec<f64>,
    pub hover: Option<f64>,
}

impl Default for EqCurve {
    fn default() -> Self {
        Self::new()
    }
}

impl EqCurve {
    pub fn new() -> Self {
        Self {
            data: None,
            target: None,
            freqs: log_freqs(F_MIN, F_MAX, CURVE_POINTS),
            dbs: Vec::new(),
            target_dbs: Vec::new(),
            hover: None,
        }
    }

    /// 重算主曲线采样（`EqData::response_curve`）。
    pub fn set_data(&mut self, d: &EqData) {
        let resp = d.response_curve(&self.freqs);
        self.dbs = if resp.len() == self.freqs.len() {
            resp
        } else {
            vec![0.0; self.freqs.len()]
        };
        self.data = Some(d.clone());
    }

    /// 设置/清除目标曲线并重采样。
    pub fn set_target(&mut self, t: Option<TargetCurve>) {
        match &t {
            Some(curve) => {
                let s = curve.sample(&self.freqs);
                self.target_dbs = if s.len() == self.freqs.len() {
                    s
                } else {
                    Vec::new()
                };
            }
            None => self.target_dbs = Vec::new(),
        }
        self.target = t;
    }

    /// 绘制曲线（高 `height`，占满可用宽度），处理悬停读数。
    pub fn show(&mut self, ui: &mut Ui, height: f32) -> egui::Response {
        let w = ui.available_width();
        let (resp, painter) = ui.allocate_painter(vec2(w, height), Sense::hover());
        let rect = resp.rect;
        let painter = painter.with_clip_rect(rect);
        // 底色
        painter.rect_filled(rect, 0, C_CURVE_BG);

        let map_x = |f: f64| rect.left() + freq_to_t(f) * rect.width();
        let map_y = |db: f64| rect.top() + db_to_t(db) * rect.height();

        // 网格 + 标签
        let grid_stroke = Stroke::new(1.0_f32, C_CURVE_GRID);
        let label_font = FontId::proportional(12.0);
        for db in [-12.0f64, -6.0, 0.0, 6.0, 12.0] {
            let y = map_y(db);
            painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], grid_stroke);
            painter.text(
                pos2(rect.left() + 4.0, y - 3.0),
                Align2::LEFT_BOTTOM,
                format!("{} dB", db as i32),
                label_font.clone(),
                C_CURVE_LABEL,
            );
        }
        for f in [20.0f64, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0, 20000.0] {
            let x = map_x(f);
            painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], grid_stroke);
            let label = if f >= 1000.0 {
                format!("{}k", (f / 1000.0).round() as i32)
            } else {
                format!("{}", f.round() as i32)
            };
            let lx = x.clamp(rect.left() + 16.0, rect.right() - 16.0);
            painter.text(
                pos2(lx, rect.bottom() - 4.0),
                Align2::CENTER_BOTTOM,
                label,
                label_font.clone(),
                C_CURVE_LABEL,
            );
        }
        // 0 dB 轴线
        let y0 = map_y(0.0);
        painter.line_segment(
            [pos2(rect.left(), y0), pos2(rect.right(), y0)],
            Stroke::new(1.0_f32, C_CURVE_AXIS),
        );

        // 目标曲线（虚线）
        if self.target_dbs.len() == self.freqs.len() && !self.target_dbs.is_empty() {
            let pts: Vec<Pos2> = self
                .freqs
                .iter()
                .zip(self.target_dbs.iter())
                .map(|(f, db)| pos2(map_x(*f), map_y(*db)))
                .collect();
            painter.extend(Shape::dashed_line(
                &pts,
                Stroke::new(1.6_f32, C_TARGET_LINE),
                4.0,
                3.0,
            ));
        }

        // 主曲线
        if self.dbs.len() == self.freqs.len() && !self.dbs.is_empty() {
            let pts: Vec<Pos2> = self
                .freqs
                .iter()
                .zip(self.dbs.iter())
                .map(|(f, db)| pos2(map_x(*f), map_y(*db)))
                .collect();
            painter.add(Shape::line(pts, Stroke::new(2.5_f32, C_CURVE_LINE)));
        }

        // 频段标记（按增益值定位，沿用旧版）
        if let Some(d) = &self.data {
            for i in 0..8 {
                let px = map_x(d.fc_at(i) as f64);
                let py = map_y(d.gain_at(i));
                painter.circle(
                    pos2(px, py),
                    3.0,
                    C_CURVE_MARKER,
                    Stroke::new(1.0_f32, Color32::WHITE),
                );
            }
        }

        // 悬停
        let hover_pos = resp.hover_pos();
        self.hover = None;
        if let Some(hp) = hover_pos {
            if !self.dbs.is_empty() && self.dbs.len() == self.freqs.len() {
                let t = ((hp.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
                let f = 10.0f64.powf(F_MIN.log10() + t as f64 * (F_MAX.log10() - F_MIN.log10()));
                self.hover = Some(f);
                let x = map_x(f);
                // 竖直点线
                painter.extend(Shape::dashed_line(
                    &[pos2(x, rect.top()), pos2(x, rect.bottom())],
                    Stroke::new(1.0_f32, C_HOVER_LINE),
                    1.0,
                    3.0,
                ));
                let cur = interp(&self.freqs, &self.dbs, f);
                let y = map_y(cur);
                painter.circle_filled(pos2(x, y), 3.5, C_CURVE_LINE);
                let mut lines: Vec<String> = Vec::with_capacity(4);
                lines.push(format!("{f:.0} Hz"));
                lines.push(format!("EQ {cur:+.1} dB"));
                let has_target = self.target_dbs.len() == self.freqs.len() && !self.target_dbs.is_empty();
                if has_target {
                    let tv = interp(&self.freqs, &self.target_dbs, f);
                    lines.push(format!("目标 {tv:+.1} dB"));
                    lines.push(format!("偏差 {:+.1} dB", cur - tv));
                    painter.circle_filled(pos2(x, map_y(tv)), 3.0, C_TARGET_LINE);
                }
                // 读数气泡
                let font = FontId::proportional(12.0);
                let text_color = Color32::from_rgb(0x33, 0x33, 0x33);
                let line_h = 15.0f32;
                let mut tw = 0.0f32;
                for s in &lines {
                    let g = painter.layout_no_wrap(s.clone(), font.clone(), text_color);
                    tw = tw.max(g.size().x);
                }
                let bx_w = tw + 12.0;
                let th = line_h * lines.len() as f32 + 8.0;
                let mut bx = x + 10.0;
                if bx + bx_w > rect.right() {
                    bx = x - bx_w - 10.0;
                }
                bx = bx.max(rect.left() + 2.0);
                let by = (y - th / 2.0).clamp(rect.top() + 6.0, (rect.bottom() - th - 6.0).max(rect.top() + 6.0));
                let bubble = Rect::from_min_size(pos2(bx, by), vec2(bx_w, th));
                painter.rect_filled(
                    bubble,
                    CornerRadius::same(4),
                    Color32::from_rgba_unmultiplied(255, 255, 255, 235),
                );
                painter.rect_stroke(
                    bubble,
                    CornerRadius::same(4),
                    Stroke::new(1.0_f32, Color32::from_rgb(0xcc, 0xcc, 0xcc)),
                    StrokeKind::Inside,
                );
                for (i, s) in lines.iter().enumerate() {
                    painter.text(
                        pos2(bx + 6.0, by + 4.0 + line_h * i as f32),
                        Align2::LEFT_TOP,
                        s.clone(),
                        font.clone(),
                        text_color,
                    );
                }
            }
        } else {
            self.hover = None;
        }
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freq_axis_roundtrip() {
        assert!((freq_to_t(20.0) - 0.0).abs() < 1e-6);
        assert!((freq_to_t(20000.0) - 1.0).abs() < 1e-6);
        let t = freq_to_t(1000.0);
        let f = 10f64.powf(F_MIN.log10() + t as f64 * (F_MAX.log10() - F_MIN.log10()));
        assert!((f - 1000.0).abs() < 1e-3);
    }

    #[test]
    fn db_axis() {
        assert!((db_to_t(12.0) - 0.0).abs() < 1e-6);
        assert!((db_to_t(-12.0) - 1.0).abs() < 1e-6);
        assert!((db_to_t(0.0) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn interp_log_linear() {
        let freqs = vec![100.0, 1000.0, 10000.0];
        let vals = vec![0.0, 10.0, 20.0];
        assert_eq!(interp(&freqs, &vals, 50.0), 0.0);
        assert_eq!(interp(&freqs, &vals, 50000.0), 20.0);
        // 100 → 1000 的对数中点 = 316.2 Hz → 5.0
        let v = interp(&freqs, &vals, 316.227766);
        assert!((v - 5.0).abs() < 1e-3);
    }

    #[test]
    fn curve_samples_default() {
        let mut c = EqCurve::new();
        c.set_data(&EqData::default());
        assert_eq!(c.dbs.len(), CURVE_POINTS);
        assert!(c.dbs.iter().all(|v| v.abs() < 1e-9));
        c.set_target(None);
        assert!(c.target_dbs.is_empty());
    }
}
