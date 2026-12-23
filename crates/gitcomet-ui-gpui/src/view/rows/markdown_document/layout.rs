//! Heights and offsets for a flowing Markdown column. Only off-screen diagrams
//! can change their estimate between frames at the same width.

use super::*;
use std::sync::Weak;

#[derive(Clone)]
pub(super) enum Source {
    Document(Weak<MarkdownPreviewDocument>),
    Inline(Weak<MarkdownPreviewDiff>),
    Split(Weak<MarkdownPreviewDiff>),
}

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Document(a), Self::Document(b)) => a.ptr_eq(b),
            (Self::Inline(a), Self::Inline(b)) | (Self::Split(a), Self::Split(b)) => a.ptr_eq(b),
            _ => false,
        }
    }
}

/// A weak reference prevents address reuse without keeping a closed file alive.
/// A projected document has its own identity when a disclosure is toggled.
#[derive(Clone, PartialEq)]
pub(super) struct LayoutKey {
    source: Source,
    appearance: crate::appearance::Appearance,
    scale: u32,
    font: SharedString,
    flush_left: bool,
    tab_width: usize,
    split_ratio: Option<f32>,
}

impl LayoutKey {
    pub(super) fn new(
        context: &MarkdownDocumentContext,
        source: Source,
        tab_width: usize,
        split_ratio: Option<f32>,
    ) -> Self {
        Self {
            source,
            appearance: context.theme.metrics,
            scale: context.ui_scale_percent,
            font: context.editor_font_family.clone(),
            flush_left: context.flush_left,
            tab_width,
            split_ratio,
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Height {
    size: Pixels,
    measured: bool,
}

#[derive(Default)]
pub(super) struct ColumnIndex {
    key: Option<LayoutKey>,
    heights: Vec<Height>,
    // Accumulate in f64 so a long run of fractional heights does not move
    // the anchor or shorten the bottom spacer after a zoom.
    offsets: Vec<f64>,
    dynamic: Vec<usize>,
    dirty_from: usize,
    needs_estimates: bool,
}

impl ColumnIndex {
    pub(super) fn key(&self) -> Option<&LayoutKey> {
        self.key.as_ref()
    }

    pub(super) fn has_source(&self, key: &LayoutKey, count: usize) -> bool {
        self.heights.len() == count
            && self
                .key
                .as_ref()
                .is_some_and(|old| old.source == key.source)
    }

    pub(super) fn reset_if_needed(&mut self, key: LayoutKey, count: usize) -> bool {
        if self.key.as_ref() == Some(&key) && self.heights.len() == count {
            return false;
        }
        *self = Self {
            key: Some(key),
            heights: vec![Height::default(); count],
            offsets: vec![0.; count + 1],
            needs_estimates: true,
            ..Self::default()
        };
        true
    }

    pub(super) fn reflow(&mut self) {
        self.heights.fill(Height::default());
        self.needs_estimates = true;
        self.dirty_from = 0;
    }

    pub(super) fn measured(&self, ix: usize) -> bool {
        self.heights[ix].measured
    }

    pub(super) fn record(&mut self, ix: usize, size: Pixels) -> bool {
        let Some(slot) = self.heights.get_mut(ix) else {
            return false;
        };
        if slot.measured && (size - slot.size).abs() <= px(0.5) {
            return false;
        }
        if slot.size != size {
            self.dirty_from = self.dirty_from.min(ix);
        }
        *slot = Height {
            size,
            measured: true,
        };
        true
    }

    /// Rebuild the offsets once per batch of measurements. No estimates, sums,
    /// or full-size allocations are needed on an unchanged frame.
    pub(super) fn refresh(&mut self, estimate: impl Fn(usize) -> (Pixels, bool)) {
        if self.needs_estimates {
            self.dynamic.clear();
            for (ix, height) in self.heights.iter_mut().enumerate() {
                if !height.measured {
                    let (size, dynamic) = estimate(ix);
                    height.size = size;
                    if dynamic {
                        self.dynamic.push(ix);
                    }
                }
            }
            self.needs_estimates = false;
        } else {
            self.dynamic.retain(|&ix| {
                let height = &mut self.heights[ix];
                if height.measured {
                    return false;
                }
                let (size, _) = estimate(ix);
                if size != height.size {
                    self.dirty_from = self.dirty_from.min(ix);
                    height.size = size;
                }
                true
            });
        }
        for ix in self.dirty_from..self.heights.len() {
            self.offsets[ix + 1] = self.offsets[ix] + f64::from(f32::from(self.heights[ix].size));
        }
        self.dirty_from = self.heights.len();
    }

    pub(super) fn offset(&self, ix: usize) -> Pixels {
        px(self.offsets[ix] as f32)
    }

    pub(super) fn remaining(&self, ix: usize) -> Pixels {
        px((self.offsets[self.heights.len()] - self.offsets[ix]) as f32)
    }

    /// The item containing y, skipping any run of zero-height items.
    pub(super) fn item_at(&self, y: Pixels) -> usize {
        self.offsets[1..].partition_point(|bottom| px(*bottom as f32) <= y)
    }

    pub(super) fn end_before(&self, y: Pixels) -> usize {
        self.offsets[..self.heights.len()].partition_point(|top| px(*top as f32) < y)
    }
}
