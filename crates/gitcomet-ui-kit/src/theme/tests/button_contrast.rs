//! Exercise the actual GPUI hover and press styles, including translucent fills.
use super::{AppTheme, Rgba, bundled_theme_keys, composite_over, contrast_ratio, layer_over};
use crate::components::{Button, ButtonSlot, ButtonStyle};
use crate::test_support::{
    assert_color_close, color_close, painted_control_quads, refresh_and_draw, solid_color,
};
use crate::ui_scale::UiScale;
use gpui::prelude::*;
use gpui::{
    Context, Modifiers, MouseButton, TestAppContext, VisualTestContext, Window, canvas, div, point,
    px,
};
use palette::IntoColor;
use std::cell::Cell;
use std::rc::Rc;

const STYLES: [(&str, ButtonStyle); 6] = [
    ("confirm", ButtonStyle::Danger),
    ("cancel", ButtonStyle::Outlined),
    ("submit", ButtonStyle::Filled),
    ("solid", ButtonStyle::Solid),
    ("subtle", ButtonStyle::Subtle),
    ("transparent", ButtonStyle::Transparent),
];

struct Controls {
    theme: AppTheme,
    ink: Vec<Rc<Cell<Option<Rgba>>>>,
    decorate: fn(Button) -> Button,
}

impl Render for Controls {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(self.theme.colors.surface.raised)
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .p_2()
            .children(
                STYLES
                    .iter()
                    .zip(&self.ink)
                    .map(|(&(id, style), foreground)| {
                        let color = foreground.clone();
                        (self.decorate)(Button::new(id, "Review").style(style))
                            .start_slot(ButtonSlot::custom(move |_| {
                                // A one-pixel slot inherits the same text style as the caption.
                                canvas(
                                    |_, window, _| window.text_style().color,
                                    move |_, ink, _, _| color.set(Some(ink.into_color())),
                                )
                                .size(px(1.))
                            }))
                            .render(self.theme, UiScale::from_percent(100))
                    }),
            )
    }
}

fn painted_colors(
    cx: &mut VisualTestContext,
    id: &'static str,
    ink: &Cell<Option<Rgba>>,
) -> (Rgba, Rgba) {
    ink.set(None);
    refresh_and_draw(cx);
    let text = ink.get().expect("the button must paint");
    let mut fill = gpui::rgba(0);
    for (layer, _) in painted_control_quads(cx, id) {
        fill = layer_over(fill, solid_color(&layer).expect("solid button background"));
    }
    (text, fill)
}

type Decorator = fn(Button) -> Button;

#[gpui::test]
fn dialog_button_labels_stay_readable_through_a_click(cx: &mut TestAppContext) {
    let mut failures = Vec::new();
    for (key, _) in bundled_theme_keys() {
        let theme = AppTheme::from_key(&key).unwrap();
        let ink = STYLES.map(|_| Rc::new(Cell::new(None)));
        let (view, cx) = cx.add_window_view(|window, _| {
            window.activate();
            Controls {
                theme,
                ink: ink.to_vec(),
                decorate: |b| b,
            }
        });
        cx.simulate_resize(gpui::size(px(420.), px(420.)));
        let outside = point(px(390.), px(390.));
        cx.simulate_mouse_move(outside, None, Modifiers::default());
        refresh_and_draw(cx);
        let mut check = |cx: &mut VisualTestContext, id, ink: &Cell<Option<Rgba>>, state: &str| {
            let (text, fill) = painted_colors(cx, id, ink);
            let s = theme.colors.surface;
            for (name, surface) in [
                ("raised", s.raised),
                ("chrome", s.chrome),
                ("canvas", s.canvas),
                ("panel", s.panel),
                ("input", s.input),
            ] {
                let bg = composite_over(surface, fill);
                let ratio = contrast_ratio(composite_over(bg, text), bg);
                let srgb8 = |c: Rgba| c.into_format::<u8, u8>().into_format::<f32, f32>();
                let rounded = contrast_ratio(srgb8(composite_over(bg, text)), srgb8(bg));
                if ratio < 4.5 || rounded < 4.5 {
                    failures.push(format!(
                        "{key} {id} {state} on {name}: {ratio:.4} / {rounded:.4}"
                    ));
                }
            }
            fill
        };
        for ((id, _), color) in STYLES.into_iter().zip(&ink) {
            let center = cx.debug_bounds(id).unwrap().center();
            let rest = check(cx, id, color, "rest");
            cx.simulate_mouse_move(center, None, Modifiers::default());
            let hover = check(cx, id, color, "hover");
            cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
            let pressed = check(cx, id, color, "pressed");
            assert!(
                !color_close(rest, hover) && !color_close(hover, pressed),
                "{key} {id} missed a pointer transition"
            );
            cx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_move(outside, None, Modifiers::default());
        }
        let states: [(&str, Decorator); 3] = [
            ("selected", |b| b.selected(true)),
            ("open", |b| b.open(true)),
            ("busy", |b| b.busy(true)),
        ];
        for (state, decorate) in states {
            cx.update(|_, app| {
                view.update(app, |controls, cx| {
                    controls.decorate = decorate;
                    cx.notify();
                })
            });
            for ((id, _), color) in STYLES.into_iter().zip(&ink) {
                let fill = check(cx, id, color, state);
                let expected = if state == "selected" {
                    theme.colors.interaction.pressed_background
                } else {
                    crate::interaction::control_open_background(theme)
                };
                assert_color_close(Some(fill), Some(expected));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} below 4.5\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[gpui::test]
fn button_color_overrides_and_disabled_labels_survive_pointer_feedback(cx: &mut TestAppContext) {
    // This theme's default danger label needs adjustment even at rest.
    let theme = AppTheme::from_key("one_dark_pro").unwrap();
    let ink = Rc::new(Cell::new(None));
    let (view, cx) = cx.add_window_view(|window, _| {
        window.activate();
        Controls {
            theme,
            ink: vec![ink.clone()],
            decorate: |b| b,
        }
    });
    cx.simulate_resize(gpui::size(px(420.), px(420.)));
    let outside = point(px(390.), px(390.));
    let original = theme.colors.foreground.primary;
    let cases: [(Decorator, Rgba); 5] = [
        (|b| b.text_color(gpui::rgb(0x555555)), gpui::rgb(0x555555)),
        (|b| b.bg(gpui::rgb(0xbb4444)), original),
        (|b| b.hover_bg(gpui::rgb(0xcc5555)), original),
        (
            |b| b.selected(true).selected_bg(gpui::rgb(0xcc5555)),
            original,
        ),
        (|b| b.disabled(true), theme.disabled_color(original)),
    ];
    for (decorate, expected) in cases {
        cx.update(|_, app| {
            view.update(app, |controls, cx| {
                controls.decorate = decorate;
                cx.notify();
            })
        });
        cx.simulate_mouse_move(outside, None, Modifiers::default());
        let text = |cx: &mut VisualTestContext| {
            let (actual, _) = painted_colors(cx, "confirm", &ink);
            assert_color_close(Some(actual), Some(expected));
        };
        text(cx);
        let center = cx.debug_bounds("confirm").unwrap().center();
        cx.simulate_mouse_move(center, None, Modifiers::default());
        text(cx);
        cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
        text(cx);
        cx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
    }
}
