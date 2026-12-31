//! 指示标形状几何：聚焦形状（尖端始终指向光标）与基础形状。
//! 坐标归一化到 0..1 盒内，y 向下；渲染层与设置页预览共用同一份几何。

use crate::config::{CaretPosition, CaretShape};

/// 返回多边形顶点；圆形/方形/竖条返回 None（由渲染层用专用图元绘制）。
pub fn normalized_polygon(shape: CaretShape, position: CaretPosition) -> Option<Vec<(f32, f32)>> {
    let tip_up: Vec<(f32, f32)> = match shape {
        CaretShape::Triangle => vec![(0.5, 0.0), (1.0, 1.0), (0.0, 1.0)],
        CaretShape::Arrow => vec![
            (0.5, 0.0),
            (1.0, 0.42),
            (0.68, 0.42),
            (0.68, 1.0),
            (0.32, 1.0),
            (0.32, 0.42),
            (0.0, 0.42),
        ],
        CaretShape::Chevron => vec![
            (0.5, 0.0),
            (1.0, 1.0),
            (0.5, 0.70),
            (0.0, 1.0),
        ],
        CaretShape::Diamond => vec![(0.5, 0.0), (1.0, 0.5), (0.5, 1.0), (0.0, 0.5)],
        CaretShape::Pin => vec![
            (0.5, 0.0),
            (0.62, 0.22),
            (0.82, 0.38),
            (0.98, 0.60),
            (0.95, 0.82),
            (0.75, 0.98),
            (0.25, 0.98),
            (0.05, 0.82),
            (0.02, 0.60),
            (0.18, 0.38),
            (0.38, 0.22),
        ],
        CaretShape::Circle | CaretShape::Square | CaretShape::Bar => return None,
    };
    Some(match position {
        CaretPosition::Below => tip_up,
        CaretPosition::Above => tip_up.into_iter().map(|(x, y)| (x, 1.0 - y)).collect(),
    })
}

/// 竖条的宽度占比：比外框窄，更像插入光标。
pub fn bar_width(w: f32) -> f32 {
    (w * 0.42).max(2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_polygon_shapes_fit_unit_box() {
        for shape in [
            CaretShape::Triangle,
            CaretShape::Arrow,
            CaretShape::Chevron,
            CaretShape::Diamond,
            CaretShape::Pin,
        ] {
            for pos in [CaretPosition::Above, CaretPosition::Below] {
                let pts = normalized_polygon(shape, pos).expect("聚焦形状应有顶点");
                assert!(pts.len() >= 3);
                for (x, y) in pts {
                    assert!((0.0..=1.0).contains(&x), "{shape:?} x 越界");
                    assert!((0.0..=1.0).contains(&y), "{shape:?} y 越界");
                }
            }
        }
        for shape in [CaretShape::Circle, CaretShape::Square, CaretShape::Bar] {
            assert!(normalized_polygon(shape, CaretPosition::Below).is_none());
        }
    }

    #[test]
    fn focus_tips_point_towards_caret() {
        for shape in [
            CaretShape::Triangle,
            CaretShape::Arrow,
            CaretShape::Chevron,
            CaretShape::Pin,
        ] {
            let below = normalized_polygon(shape, CaretPosition::Below).unwrap();
            assert!(
                below.iter().any(|(x, y)| (*x - 0.5).abs() < 1e-3 && *y <= 0.01),
                "{shape:?} 下方显示时尖端应朝上"
            );
            let above = normalized_polygon(shape, CaretPosition::Above).unwrap();
            assert!(
                above.iter().any(|(x, y)| (*x - 0.5).abs() < 1e-3 && *y >= 0.99),
                "{shape:?} 上方显示时尖端应朝下"
            );
        }
    }
}
