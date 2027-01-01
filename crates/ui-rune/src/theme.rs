//! Semantic colour tokens and Liquid Glass surface styling for ansa.

use rune::{BackdropBlur, Color, El, Shadow, el};

/// Horizontal launcher width (logical points), matching the reference panel.
pub(crate) const WIDTH: f32 = 860.0;
/// Search / breadcrumb header height.
pub(crate) const HEADER_HEIGHT: f32 = 54.0;
pub(crate) const AI_FRAME_LABEL_HEIGHT: f32 = 36.0;
pub(crate) const AI_FRAME_INSET: f32 = 4.0;
/// Transparent area beneath compact AI for its attachment popover and shadow.
pub(crate) const AI_ATTACHMENT_GUTTER: f32 = 170.0;
/// Results + preview region height.
pub(crate) const CONTENT_HEIGHT: f32 = 440.0;
/// Inset of the floating footer buttons from the launcher border.
pub(crate) const FLOATING_FOOTER_INSET: f32 = 10.0;
/// Height of the bottom fade where content dissolves under the floating buttons.
pub(crate) const FLOATING_FOOTER_FADE: f32 = 56.0;
/// Bottom clearance for content inside surfaces that render the floating footer
/// pills: footer inset (10) + pill height (36) + gap (12), matching the launcher
/// list padding and keeping content above both the pills and the bottom fade.
pub(crate) const FLOATING_FOOTER_CLEARANCE: f32 = FLOATING_FOOTER_INSET + 48.0;
/// Form header + body + footer height.
pub(crate) const FORM_HEIGHT: f32 = 582.0;
/// Form footer height.
pub(crate) const FORM_FOOTER_HEIGHT: f32 = 48.0;
/// Open Camera preview height above the floating footer pills (normalized from
/// the reference recording: 550×348 window at 860pt width).
pub(crate) const CAMERA_PREVIEW_HEIGHT: f32 = 499.0;
/// Height allowance retained from the reference camera window's footer strip;
/// the preview now runs behind the floating pills to the bottom edge.
pub(crate) const CAMERA_FOOTER_HEIGHT: f32 = 45.0;
/// Total Open Camera surface height (outer size unchanged).
pub(crate) const CAMERA_HEIGHT: f32 = CAMERA_PREVIEW_HEIGHT + CAMERA_FOOTER_HEIGHT;
/// Launcher silhouette radius. One clean curve shared by the panel and the
/// window shadow; inner surfaces step down from it so corners stay related.
pub(crate) const CORNER_RADIUS: f32 = 20.0;
/// Compact radius used by the demo capture mode (shadow disabled).
pub(crate) const CAPTURE_CORNER_RADIUS: f32 = 12.0;
/// Transparent margin inside the native window so Rune's outer shadow is not
/// clipped at the window edge.
pub(crate) const SHELL_MARGIN: f32 = 16.0;
/// Inner corner hierarchy: modal/overlay panels, cards, rows, controls, keycaps,
/// and icon tiles. Keeping these in one place avoids the mixed radii that made
/// the first Rune port look noisy.
pub(crate) const MODAL_RADIUS: f32 = 16.0;
pub(crate) const CARD_RADIUS: f32 = 14.0;
pub(crate) const ROW_RADIUS: f32 = 10.0;
pub(crate) const CONTROL_RADIUS: f32 = 9.0;
pub(crate) const CHIP_RADIUS: f32 = 8.0;
pub(crate) const KEYCAP_RADIUS: f32 = 6.0;
/// Result row heights.
pub(crate) const ROW_HEIGHT: f32 = 48.0;
pub(crate) const CALCULATOR_CARD_HEIGHT: f32 = 96.0;
pub(crate) const CONVERSION_CARD_HEIGHT: f32 = 152.0;
pub(crate) const TIME_CONVERSION_CARD_HEIGHT: f32 = 182.0;

pub(crate) fn rgb(hex: u32) -> Color {
    Color::srgb(hex)
}

pub(crate) const CLEAR: Color = Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 0.0,
};

/// The Oxocarbon IBM Carbon palette with Liquid Glass derived tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Theme {
    /// Window/page background.
    pub background: Color,
    /// Raised panels, menus and result rows.
    pub surface: Color,
    /// Stronger raised surface for hover and selected rows.
    pub surface_raised: Color,
    /// Primary text.
    pub text: Color,
    /// Secondary labels, hints and placeholders.
    pub muted_text: Color,
    /// Tertiary labels, hints and placeholders.
    pub faint: Color,
    /// Monotone accent used for focus, the caret and active affordances.
    pub accent: Color,
    /// Stronger accent for filled affordances.
    pub accent_strong: Color,
    /// Text painted on top of accent fills.
    pub on_accent: Color,
    /// Translucent accent wash behind selections and keywords.
    pub selection: Color,
    /// Hairline borders and separators.
    pub border: Color,
    /// Stronger border for inputs, keycaps and focus affordances.
    pub border_strong: Color,
    /// Destructive actions and error states.
    pub danger: Color,
    /// Hover wash for inactive controls.
    pub hover: Color,
    /// Input field background.
    pub field: Color,
    /// Neutral icon tile background.
    pub tile: Color,
    /// Glass tint painted over the platform material.
    pub glass_tint: Color,
    /// Whether translucent glass surfaces are active.
    pub glass: bool,
    /// Whether the palette is dark.
    pub dark: bool,
}

impl Theme {
    pub(crate) fn new(light: bool, glass: bool) -> Self {
        if light {
            let text = rgb(0x171717);
            Self {
                background: rgb(0xffffff),
                surface: if glass {
                    rgb(0xf1f1f1).alpha(0.42)
                } else {
                    rgb(0xf1f1f1)
                },
                surface_raised: if glass {
                    rgb(0xe4e4e4).alpha(0.55)
                } else {
                    rgb(0xe4e4e4)
                },
                text,
                // Light glass can pick up a dark backdrop, so use the same
                // ink for small labels and icons as for primary text.
                muted_text: if glass { text } else { rgb(0x4b4b4b) },
                faint: if glass { text } else { rgb(0x717171) },
                accent: rgb(0x171717),
                accent_strong: rgb(0x2c2c2c),
                on_accent: rgb(0xffffff),
                selection: Color::BLACK.alpha(0.10),
                border: if glass {
                    Color::BLACK.alpha(0.10)
                } else {
                    rgb(0xe1e1e1)
                },
                border_strong: if glass {
                    Color::BLACK.alpha(0.18)
                } else {
                    rgb(0xc6c6c6)
                },
                danger: rgb(0xd92d2d),
                hover: if glass {
                    Color::BLACK.alpha(0.055)
                } else {
                    rgb(0xededed)
                },
                field: if glass {
                    Color::WHITE.alpha(0.55)
                } else {
                    rgb(0xf3f3f3)
                },
                tile: if glass {
                    Color::BLACK.alpha(0.045)
                } else {
                    rgb(0xf2f2f2)
                },
                glass_tint: rgb(0xf8f8f8).alpha(0.24),
                glass,
                dark: false,
            }
        } else {
            Self {
                background: rgb(0x121212),
                surface: if glass {
                    Color::WHITE.alpha(0.055)
                } else {
                    rgb(0x1c1c1c)
                },
                surface_raised: if glass {
                    Color::WHITE.alpha(0.11)
                } else {
                    rgb(0x2b2b2b)
                },
                text: rgb(0xf5f5f5),
                muted_text: if glass { rgb(0xc9c9c9) } else { rgb(0xbdbdbd) },
                faint: if glass { rgb(0x9c9c9c) } else { rgb(0x8c8c8c) },
                accent: rgb(0xf5f5f5),
                accent_strong: rgb(0xe2e2e2),
                on_accent: rgb(0x161616),
                selection: Color::WHITE.alpha(0.14),
                border: if glass {
                    Color::WHITE.alpha(0.13)
                } else {
                    rgb(0x343434)
                },
                border_strong: if glass {
                    Color::WHITE.alpha(0.24)
                } else {
                    rgb(0x4b4b4b)
                },
                danger: rgb(0xff6b6b),
                hover: if glass {
                    Color::WHITE.alpha(0.08)
                } else {
                    rgb(0x303030)
                },
                field: if glass {
                    Color::WHITE.alpha(0.07)
                } else {
                    rgb(0x222222)
                },
                tile: if glass {
                    Color::WHITE.alpha(0.07)
                } else {
                    rgb(0x242424)
                },
                glass_tint: rgb(0x121212).alpha(0.50),
                glass,
                dark: true,
            }
        }
    }

    /// In-window backdrop blur radius when glass is active; `0.0` disables it.
    pub(crate) fn glass_blur(self, sigma: f32) -> f32 {
        if self.glass { sigma } else { 0.0 }
    }

    /// Floating footer button fill: a slightly denser glass tint than inner cards.
    pub(crate) fn floating_fill(self, raised: bool) -> Color {
        if self.glass {
            match (self.dark, raised) {
                (true, true) => rgb(0x414141).alpha(0.74),
                (true, false) => rgb(0x323232).alpha(0.68),
                (false, true) => Color::WHITE.alpha(0.60),
                (false, false) => Color::WHITE.alpha(0.42),
            }
        } else if raised {
            self.surface_raised
        } else {
            self.surface
        }
    }

    /// Filled primary button glass; slightly translucent so the backdrop reads through.
    pub(crate) fn accent_fill(self) -> Color {
        if self.glass {
            self.accent.alpha(if self.dark { 0.86 } else { 0.84 })
        } else {
            self.accent
        }
    }

    /// Raised edge treatment for glass surfaces: a lit top rim fading into a
    /// darker lower edge plus a soft inner highlight just under the top border.
    /// Returns `(rim_top, rim_bottom, inner_glow)`.
    pub(crate) fn raised_colors(self, primary: bool, glass: bool) -> (Color, Color, Color) {
        if primary {
            if self.dark {
                (
                    Color::WHITE.alpha(0.70),
                    Color::BLACK.alpha(0.18),
                    Color::WHITE.alpha(0.50),
                )
            } else {
                (
                    Color::WHITE.alpha(0.30),
                    Color::WHITE.alpha(0.04),
                    Color::WHITE.alpha(0.24),
                )
            }
        } else if glass {
            if self.dark {
                (
                    Color::WHITE.alpha(0.24),
                    Color::WHITE.alpha(0.04),
                    Color::WHITE.alpha(0.18),
                )
            } else {
                (
                    Color::WHITE.alpha(0.80),
                    Color::BLACK.alpha(0.07),
                    Color::WHITE.alpha(0.65),
                )
            }
        } else if self.dark {
            (
                Color::WHITE.alpha(0.12),
                Color::WHITE.alpha(0.02),
                Color::WHITE.alpha(0.08),
            )
        } else {
            (
                Color::WHITE.alpha(0.65),
                Color::BLACK.alpha(0.05),
                Color::WHITE.alpha(0.50),
            )
        }
    }

    /// Applies the raised glass edge to a surface while keeping its existing
    /// fill, radius and hover styling.
    pub(crate) fn raised(self, surface: El, primary: bool) -> El {
        let (rim_top, rim_bottom, glow) = self.raised_colors(primary, self.glass);
        surface
            .border_gradient(1.0, rim_top, rim_bottom)
            .box_shadow(Shadow {
                x: 0.0,
                y: 1.0,
                blur: 0.5,
                spread: 0.0,
                color: glow,
                inset: true,
            })
    }

    /// In-window glass must sample our own content (including camera frames),
    /// so it is composited above the content instead of using a native underlay.
    pub(crate) fn popup(self, surface: El, blur: f32) -> El {
        let surface = surface.shadow_outside().box_shadow(self.elevation_shadow());
        let surface = if self.glass {
            let tint = if self.dark {
                rgb(0x262626).alpha(0.88)
            } else {
                rgb(0xf8f8f8).alpha(0.90)
            };
            surface
                .continuous_corners()
                .backdrop_blur(BackdropBlur::new(blur).saturate(1.08))
                .fill(tint)
        } else {
            surface.fill(self.surface)
        };
        self.raised(surface, false)
    }

    /// Use AppKit's live material with a small tint above it to keep the
    /// foreground readable over bright or highly saturated backdrops.
    pub(crate) fn macos_window_glass(self, surface: El) -> El {
        use rune::SystemMaterial;

        let tint = if self.dark {
            rgb(0x10131a)
        } else {
            Color::WHITE
        };
        let opacity = if self.dark { 0.16 } else { 0.14 };
        surface
            .fill(tint.alpha(0.78))
            .system_material(SystemMaterial::Glass)
            .child(
                el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .fill(tint.alpha(opacity)),
            )
    }

    /// Panel fill: translucent tint over the live platform material when glass is on.
    pub(crate) fn panel_fill(self, glass: bool) -> Color {
        if glass {
            self.glass_tint
        } else {
            self.background
        }
    }

    /// Translucent selection wash used for the focused row.
    pub(crate) fn selected(self, glass: bool) -> Color {
        if glass {
            if self.dark {
                Color::WHITE.alpha(0.13)
            } else {
                Color::BLACK.alpha(0.075)
            }
        } else {
            self.surface_raised
        }
    }

    /// Theme-specific opacity for the neutral black shadow on floating surfaces.
    pub(crate) fn elevation_shadow_color(self) -> Color {
        Color::BLACK.alpha(if self.dark { 0.48 } else { 0.46 })
    }

    /// Soft, centered shadow for the launcher window and popovers.
    pub(crate) fn elevation_shadow(self) -> Shadow {
        Shadow {
            x: 0.0,
            y: 0.0,
            blur: 10.0,
            spread: 0.0,
            color: self.elevation_shadow_color(),
            inset: false,
        }
    }
}
