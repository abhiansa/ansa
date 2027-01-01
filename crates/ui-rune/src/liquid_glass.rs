//! Liquid Glass surface styling adapted from the rust-glass material system
//! (<https://github.com/MasterKPG/rust-glass>, MIT OR Apache-2.0).
//!
//! `rust-glass` is an immediate-mode wgpu framework, so its glass shader cannot
//! be dropped into Rune directly. This module ports the parts that define its
//! look to Rune's own paint primitives and the platform window material:
//!
//! * the window itself keeps a live platform glass backdrop (macOS Liquid
//!   Glass, Windows Acrylic, compositor blur) with a lit rim around its edge,
//! * regular glass controls with a bright top rim, dark lower edge and a soft
//!   contact shadow that swell slightly under a press,
//! * thick glass menus that blur and saturate the content behind them and draw
//!   a lit rim around their outline.
//!
//! Materials mirror rust-glass's `REGULAR` (controls and bars) and `THICK`
//! (menus, sheets and windows) presets.

use rune::{BackdropBlur, Color, El, Shadow};

use crate::theme::{CLEAR, Theme, rgb};

/// Rim highlight colours for the window surface itself, matching the lit top
/// edge of the glass materials. Returns `(top, bottom)`.
pub(crate) fn window_rim(t: &Theme, glass: bool) -> (Color, Color) {
    if glass {
        if t.dark {
            (Color::WHITE.alpha(0.30), Color::WHITE.alpha(0.05))
        } else {
            (Color::WHITE.alpha(0.80), Color::BLACK.alpha(0.08))
        }
    } else if t.dark {
        (Color::WHITE.alpha(0.10), Color::WHITE.alpha(0.03))
    } else {
        (Color::WHITE.alpha(0.70), Color::BLACK.alpha(0.06))
    }
}

/// Styles a button with the rust-glass regular (or tinted primary) material:
/// a capsule-friendly translucent fill, a lit top rim fading into a dark lower
/// edge, an inner top highlight, a contact shadow, and a slight press swell.
///
/// Callers set the key, sizing, radius (use half the height for a capsule),
/// cursor, press handler and children.
pub(crate) fn button(el: El, t: &Theme, primary: bool) -> El {
    let hover = if primary {
        if t.dark {
            Color::BLACK.alpha(0.06)
        } else {
            Color::WHITE.alpha(0.14)
        }
    } else {
        t.hover
    };
    let el = el
        .continuous_corners()
        .shadow_outside()
        .press_scale(0.965)
        .hover(hover);
    if primary {
        let (fill, top, bottom, rim_top, rim_bottom, inner, shadow, press) = if t.dark {
            (
                rgb(0xf5f5f5),
                Color::WHITE.alpha(0.65),
                Color::BLACK.alpha(0.16),
                Color::WHITE.alpha(0.95),
                Color::BLACK.alpha(0.18),
                Color::WHITE.alpha(0.70),
                Color::BLACK.alpha(0.42),
                Color::BLACK.alpha(0.12),
            )
        } else {
            (
                rgb(0x1c1c1c),
                Color::WHITE.alpha(0.20),
                Color::BLACK.alpha(0.28),
                Color::WHITE.alpha(0.50),
                Color::WHITE.alpha(0.06),
                Color::WHITE.alpha(0.22),
                Color::BLACK.alpha(0.30),
                Color::BLACK.alpha(0.22),
            )
        };
        el.fill(fill)
            .gradient(top, bottom)
            .border_gradient(1.0, rim_top, rim_bottom)
            .box_shadow(Shadow {
                x: 0.0,
                y: 1.0,
                blur: 1.0,
                spread: 0.0,
                color: inner,
                inset: true,
            })
            .box_shadow(Shadow {
                x: 0.0,
                y: 2.5,
                blur: 7.0,
                spread: 0.0,
                color: shadow,
                inset: false,
            })
            .press(press)
            .press_brightness(0.96)
    } else {
        let (fill, top, bottom, rim_top, rim_bottom, inner_top, inner_bottom, shadow, press) =
            if t.dark {
                (
                    Color::WHITE.alpha(0.09),
                    Color::WHITE.alpha(0.14),
                    Color::BLACK.alpha(0.10),
                    Color::WHITE.alpha(0.38),
                    Color::WHITE.alpha(0.07),
                    Color::WHITE.alpha(0.24),
                    Color::BLACK.alpha(0.30),
                    Color::BLACK.alpha(0.42),
                    Color::BLACK.alpha(0.16),
                )
            } else {
                (
                    Color::WHITE.alpha(0.78),
                    Color::WHITE.alpha(0.42),
                    Color::BLACK.alpha(0.055),
                    Color::WHITE.alpha(0.96),
                    Color::BLACK.alpha(0.14),
                    Color::WHITE.alpha(0.96),
                    Color::BLACK.alpha(0.09),
                    Color::BLACK.alpha(0.16),
                    Color::BLACK.alpha(0.08),
                )
            };
        el.fill(fill)
            .gradient(top, bottom)
            .border_gradient(1.0, rim_top, rim_bottom)
            .box_shadow(Shadow {
                x: 0.0,
                y: 1.0,
                blur: 0.5,
                spread: 0.0,
                color: inner_top,
                inset: true,
            })
            .box_shadow(Shadow {
                x: 0.0,
                y: -1.0,
                blur: 1.5,
                spread: 0.0,
                color: inner_bottom,
                inset: true,
            })
            .box_shadow(Shadow {
                x: 0.0,
                y: 2.0,
                blur: 6.0,
                spread: -1.0,
                color: shadow,
                inset: false,
            })
            .press(press)
            .press_brightness(0.97)
    }
}

/// A borderless control that is clear at rest and picks up the glass hover fill
/// when the pointer reaches it.
pub(crate) fn plain_button(el: El, t: &Theme) -> El {
    el.fill(CLEAR)
        .hover(t.hover)
        .press(t.selected(t.glass))
        .press_scale(0.97)
}

/// Thick glass for menus, popovers and floating panels: heavy backdrop blur
/// with boosted saturation, a translucent frost fill, a lit rim around the
/// outline, an inner top highlight and a soft, deep drop shadow.
pub(crate) fn menu(surface: El, t: &Theme, blur: f32) -> El {
    let surface = surface
        .continuous_corners()
        .shadow_outside()
        .box_shadow(Shadow {
            x: 0.0,
            y: 1.0,
            blur: 1.0,
            spread: 0.0,
            color: if t.dark {
                Color::WHITE.alpha(0.14)
            } else {
                Color::WHITE.alpha(0.80)
            },
            inset: true,
        })
        .box_shadow(Shadow {
            x: 0.0,
            y: 12.0,
            blur: 34.0,
            spread: -4.0,
            color: Color::BLACK.alpha(if t.dark { 0.58 } else { 0.22 }),
            inset: false,
        })
        .box_shadow(Shadow {
            x: 0.0,
            y: 2.0,
            blur: 8.0,
            spread: -2.0,
            color: Color::BLACK.alpha(if t.dark { 0.38 } else { 0.12 }),
            inset: false,
        });
    if t.glass {
        let (fill, top, bottom, rim_top, rim_bottom) = if t.dark {
            (
                rgb(0x1d1d20).alpha(0.66),
                Color::WHITE.alpha(0.10),
                Color::BLACK.alpha(0.14),
                Color::WHITE.alpha(0.34),
                Color::WHITE.alpha(0.06),
            )
        } else {
            (
                Color::WHITE.alpha(0.68),
                Color::WHITE.alpha(0.34),
                Color::BLACK.alpha(0.035),
                Color::WHITE.alpha(0.95),
                Color::BLACK.alpha(0.12),
            )
        };
        surface
            .backdrop_blur(BackdropBlur::new(blur + 6.0).saturate(1.32).contrast(1.02))
            .fill(fill)
            .gradient(top, bottom)
            .border_gradient(1.0, rim_top, rim_bottom)
    } else {
        let (fill, top, bottom, rim_top, rim_bottom) = if t.dark {
            (
                t.surface,
                Color::WHITE.alpha(0.07),
                Color::BLACK.alpha(0.12),
                Color::WHITE.alpha(0.24),
                Color::WHITE.alpha(0.04),
            )
        } else {
            (
                t.surface,
                Color::WHITE.alpha(0.60),
                Color::BLACK.alpha(0.03),
                Color::WHITE.alpha(0.90),
                Color::BLACK.alpha(0.12),
            )
        };
        surface
            .fill(fill)
            .gradient(top, bottom)
            .border_gradient(1.0, rim_top, rim_bottom)
    }
}
