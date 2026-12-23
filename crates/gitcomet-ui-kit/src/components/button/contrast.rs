//! A translucent hover or pressed fill can wash out an otherwise readable label.
//! Resolve against all standard surfaces, since the parent doesn't pass its fill.
use super::ButtonStyle;
use crate::theme::{SurfaceColors, composite_over, mix_rgba, relative_luminance};
use gpui::{Rgba, rgb};
use std::cell::RefCell;

#[derive(Clone, Copy, PartialEq)]
struct Inputs {
    surfaces: SurfaceColors,
    text: Rgba,
    fills: [Rgba; 5],
}

type Entry = (Inputs, [Rgba; 5]);

thread_local! {
    // One entry per style. Compare the actual colors, including runtime overrides,
    // so changing a theme in place cannot leave a stale palette behind.
    static LAST: RefCell<[Option<Entry>; 6]> = const { RefCell::new([None; 6]) };
}

pub(super) fn labels(
    style: ButtonStyle,
    surfaces: SurfaceColors,
    text: Rgba,
    fills: [Rgba; 5],
) -> [Rgba; 5] {
    let key = Inputs {
        surfaces,
        text,
        fills,
    };
    LAST.with_borrow_mut(|cache| {
        let slot = &mut cache[style as usize % cache.len()];
        if let Some((prev, colors)) = slot
            && *prev == key
        {
            return *colors;
        }
        let backgrounds = [
            surfaces.canvas,
            surfaces.chrome,
            surfaces.panel,
            surfaces.raised,
            surfaces.input,
        ];
        let colors = fills.map(|fill| readable_text(text, backgrounds, fill));
        *slot = Some((key, colors));
        colors
    })
}

fn readable_text(text: Rgba, surfaces: [Rgba; 5], fill: Rgba) -> Rgba {
    // Keep the limit after converting the composed color to byte channels, too.
    fn levels(color: Rgba) -> [f32; 2] {
        let quantized = color.into_format::<u8, u8>().into_format();
        [
            relative_luminance(color) + 0.05,
            relative_luminance(quantized) + 0.05,
        ]
    }
    let backgrounds = surfaces.map(|bg| levels(composite_over(bg, fill)));
    let contrast = |color| {
        let [fg, fg8] = levels(color);
        let ratio = |a: f32, b: f32| a.max(b) / a.min(b);
        backgrounds
            .into_iter()
            .fold(f32::INFINITY, |min, [bg, bg8]| {
                min.min(ratio(fg, bg)).min(ratio(fg8, bg8))
            })
    };
    if contrast(text) >= 4.5 {
        return text;
    }

    let white = rgb(0xffffff);
    let black = rgb(0);
    let toward = if contrast(white) > contrast(black) {
        white
    } else {
        black
    };
    // A custom theme may intentionally mix dark and light surfaces. Avoid
    // replacing its text with a color that cannot satisfy the same constraint.
    if contrast(toward) < 4.5 {
        return text;
    }

    // Leave a small margin for color conversion while preserving the original hue.
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..8 {
        let mid = (lo + hi) / 2.0;
        if contrast(mix_rgba(text, toward, mid)) >= 4.55 {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    mix_rgba(text, toward, hi)
}
