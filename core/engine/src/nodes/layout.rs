//! Auto-sizing grid geometry calculation from KDL layout specs.
use super::NodeFileSpec;
use crate::protocol::LayoutItemView;

fn layout_item_height_px(item: &LayoutItemView) -> f32 {
    match item {
        LayoutItemView::Row { children } => children
            .iter()
            .map(layout_item_height_px)
            .fold(28.0_f32, f32::max),
        LayoutItemView::Column { children } => {
            if children.is_empty() {
                0.0
            } else {
                children.iter().map(layout_item_height_px).sum::<f32>()
                    + (children.len().saturating_sub(1) as f32) * 5.0
            }
        }
        LayoutItemView::Section { collapsed, children, .. } => {
            if *collapsed {
                26.0
            } else {
                26.0 + children.iter().map(layout_item_height_px).sum::<f32>()
                    + (children.len() as f32) * 5.0
            }
        }
        LayoutItemView::Control { widget, lines, .. } => match widget.as_str() {
            "code" | "list" => (lines.unwrap_or(3) as f32) * 16.0 + 18.0,
            "switch" => 28.0,
            _ => 32.0,
        },
        LayoutItemView::Preview { lines } => (*lines as f32) * 16.0 + 14.0,
        LayoutItemView::Tap => 160.0,
        LayoutItemView::Label { .. } => 18.0,
        LayoutItemView::Divider => 8.0,
    }
}

fn layout_has_widget(items: &[LayoutItemView], want: &str) -> bool {
    items.iter().any(|it| match it {
        LayoutItemView::Row { children }
        | LayoutItemView::Column { children }
        | LayoutItemView::Section { children, .. } => layout_has_widget(children, want),
        LayoutItemView::Control { widget, .. } => widget == want,
        LayoutItemView::Tap => want == "tap",
        _ => false,
    })
}

fn round_even_up(n: i32) -> i32 {
    if n % 2 == 0 {
        n
    } else {
        n + 1
    }
}

/// Single-source auto-sizing for BOTH `CanvasView` and `PaletteView`:
/// Always returns EVEN grid-unit widths & heights (1 unit = 20px) so cards align 100% flush
/// on all 4 sides (left, right, top, AND bottom) against the 2-unit / 4-unit grid!
pub fn compute_default_grid_size(spec: &NodeFileSpec) -> (i32, i32) {
    let layout = &spec.ui.layout;
    let is_tap = spec.id == "tap" || layout_has_widget(layout, "tap");
    let has_code = layout_has_widget(layout, "code") || layout_has_widget(layout, "list");

    let raw_gw = spec
        .ui
        .gw
        .unwrap_or(if is_tap {
            22
        } else if has_code || matches!(spec.id.as_str(), "script" | "block") {
            18
        } else {
            16
        })
        .clamp(14, 48);
    let gw = round_even_up(raw_gw).clamp(14, 48);

    let raw_gh = if let Some(explicit_h) = spec.ui.gh {
        explicit_h.clamp(8, 42)
    } else if spec.id == "tap" {
        12
    } else {
        let layout_px: f32 = if layout.is_empty() {
            56.0
        } else {
            layout.iter().map(layout_item_height_px).sum::<f32>()
                + (layout.len().saturating_sub(1) as f32) * 5.0
        };
        let in_count = spec.ports.inputs.len()
            + spec.ui.controls.iter().filter(|c| c.port).count();
        let out_count = spec.ports.outputs.len();
        let max_ports = in_count.max(out_count).max(1) as f32;
        let port_px = max_ports * 28.0;
        let body_px = layout_px.max(port_px);
        let total_px = 76.0 + body_px;
        let units = (total_px / 20.0).ceil() as i32;
        let floor_h = if is_tap {
            12
        } else if has_code || matches!(spec.id.as_str(), "script" | "block") {
            10
        } else {
            8
        };
        units.max(floor_h).clamp(8, 32)
    };
    let gh = round_even_up(raw_gh).clamp(8, 42);
    (gw, gh)
}
