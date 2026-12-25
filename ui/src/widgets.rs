//! Building blocks shared by pages: panel, stat, meter, graph.

use crate::logic::HISTORY;
use crate::theme::heat;
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;

// Screen readers and agent-desktop only see elements with an id and a role.

/// Muted small text.
pub fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// Label left, value right.
pub fn row(left: impl IntoElement, right: impl IntoElement) -> Div {
    div()
        .flex()
        .justify_between()
        .items_center()
        .gap_3()
        .child(left)
        .child(right)
}

/// A bordered card that fills its grid cell. `name` is unique on the page.
pub fn panel(name: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let name = name.into();
    div()
        .id(name.clone())
        .role(Role::Group)
        .aria_label(name)
        .flex()
        .flex_col()
        .flex_1()
        .gap_3()
        .min_w_0()
        .p_4()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius_lg)
}

pub fn stat(label: &'static str, value: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let value = value.into();
    div()
        .id(label)
        .role(Role::Label)
        // UIA reads a label's value, not its name.
        .aria_value(format!("{label}: {value}"))
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .child(muted(label, cx))
        .child(
            div()
                .text_size(px(22.))
                .font_weight(FontWeight::MEDIUM)
                .child(value),
        )
}

pub fn bar(value: f32, color: Hsla, cx: &App) -> Div {
    div()
        .h(px(6.))
        .w_full()
        .rounded_full()
        .overflow_hidden()
        .bg(cx.theme().muted)
        .child(
            div()
                .h_full()
                .w(relative(value.clamp(0., 100.) / 100.))
                .bg(color),
        )
}

pub fn meter(label: &'static str, value: f32, right: String, cx: &App) -> Stateful<Div> {
    div()
        .id(label)
        .role(Role::Meter)
        .aria_label(format!("{label}: {right}"))
        .aria_numeric_value(value.into())
        .aria_min_numeric_value(0.)
        .aria_max_numeric_value(100.)
        .flex()
        .flex_col()
        .gap_1()
        .child(row(label, div().child(right)).text_xs())
        .child(bar(value, heat(value, 60., 85.), cx))
}

/// History line with a soft fill, newest sample at the right edge. `flip` hangs it from the top.
pub fn graph(data: Vec<f32>, max: f32, flip: bool, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            if data.len() < 2 {
                return;
            }
            let start = HISTORY - data.len();
            let at = |i: usize| {
                let x = (start + i) as f32 / (HISTORY - 1) as f32;
                let f = (data[i] / max).clamp(0., 1.) * 0.96;
                let y = if flip { f } else { 1. - f };
                point(b.left() + b.size.width * x, b.top() + b.size.height * y)
            };
            let base = if flip { b.top() } else { b.bottom() };
            let mut fill = PathBuilder::fill();
            let mut line = PathBuilder::stroke(px(1.5));
            fill.move_to(point(at(0).x, base));
            line.move_to(at(0));
            for i in 0..data.len() {
                fill.line_to(at(i));
                line.line_to(at(i));
            }
            fill.line_to(point(at(data.len() - 1).x, base));
            fill.close();
            if let Ok(path) = fill.build() {
                window.paint_path(path, color.opacity(0.16));
            }
            if let Ok(path) = line.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size_full()
}

/// A titled plot with its scale and time axis.
pub fn chart(
    title: &'static str,
    scale: String,
    plot: impl IntoElement,
    cx: &App,
) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("chart-{title}")))
        .role(Role::Image)
        .aria_label(format!("{title}, last 2 minutes, scale {scale}"))
        .flex()
        .flex_col()
        .flex_1()
        .gap_1()
        .child(row(muted(title, cx), muted(scale, cx)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(96.))
                .border_1()
                .border_color(cx.theme().muted)
                .child(plot),
        )
        .child(row(muted("2 minutes ago", cx), muted("now", cx)))
}
