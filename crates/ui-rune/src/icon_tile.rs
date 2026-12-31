//! Gradient Keyline icon tiles for search results and command settings.
//!
//! Tiles use the theme's neutral tile surface with a slight shadow. The
//! filled Keyline glyph inside carries a Tailwind CSS 400-to-500 vertical
//! gradient in both the light and dark themes.

use std::sync::OnceLock;

use rune::{Color, El, IconSource, OwnedIcon, el, icon};

use crate::icons::Icon;
use crate::theme::{Theme, rgb};

/// Element id of the linear gradient embedded in each generated icon SVG.
const GRADIENT_ID: &str = "ansa-tone";
/// Glyph size as a fraction of the square tile it is centred in.
const GLYPH_SCALE: f32 = 0.58;

/// Tailwind CSS hues assigned to command icon tiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Red,
    Orange,
    Amber,
    Yellow,
    Lime,
    Green,
    Emerald,
    Teal,
    Cyan,
    Sky,
    Blue,
    Indigo,
    Violet,
    Purple,
    Fuchsia,
    Pink,
    Rose,
    Slate,
}

impl Tone {
    /// Tailwind 400 shade used for the top of glyph gradients.
    pub(crate) const fn shade_400(self) -> u32 {
        match self {
            Self::Red => 0xff6467,
            Self::Orange => 0xff8904,
            Self::Amber => 0xffb900,
            Self::Yellow => 0xfdc700,
            Self::Lime => 0x9ae600,
            Self::Green => 0x05df72,
            Self::Emerald => 0x00d492,
            Self::Teal => 0x00d5be,
            Self::Cyan => 0x00d3f2,
            Self::Sky => 0x00bcff,
            Self::Blue => 0x51a2ff,
            Self::Indigo => 0x7c86ff,
            Self::Violet => 0xa684ff,
            Self::Purple => 0xc27aff,
            Self::Fuchsia => 0xed6aff,
            Self::Pink => 0xfb64b6,
            Self::Rose => 0xff637e,
            Self::Slate => 0x90a1b9,
        }
    }

    /// Tailwind 500 shade used for the bottom of glyph gradients.
    pub(crate) const fn shade_500(self) -> u32 {
        match self {
            Self::Red => 0xfb2c36,
            Self::Orange => 0xff6900,
            Self::Amber => 0xfe9a00,
            Self::Yellow => 0xf0b100,
            Self::Lime => 0x7ccf00,
            Self::Green => 0x00c950,
            Self::Emerald => 0x00bc7d,
            Self::Teal => 0x00bba7,
            Self::Cyan => 0x00b8db,
            Self::Sky => 0x00a6f4,
            Self::Blue => 0x2b7fff,
            Self::Indigo => 0x615fff,
            Self::Violet => 0x8e51ff,
            Self::Purple => 0xad46ff,
            Self::Fuchsia => 0xe12afb,
            Self::Pink => 0xf6339a,
            Self::Rose => 0xff2056,
            Self::Slate => 0x62748e,
        }
    }

    /// Top (400) and bottom (500) gradient colours for the tone.
    pub(crate) fn gradient(self) -> (Color, Color) {
        (rgb(self.shade_400()), rgb(self.shade_500()))
    }
}

/// The Tailwind hue for a command glyph.
pub(crate) const fn tone_for(glyph: Icon) -> Tone {
    use Icon::*;
    match glyph {
        Search
        | Info
        | Open
        | Clipboard
        | Windows
        | WindowMinimize
        | WindowMaximize
        | WindowRestore
        | WindowDisplay
        | WindowDisplayPrevious
        | WindowMove => Tone::Sky,
        Back | Right | ChevronDown | ChevronUp | Copy | Empty | Glass => Tone::Slate,
        App => Tone::Indigo,
        Settings => Tone::Orange,
        Refresh | Play | CheckList | Check => Tone::Green,
        Link | ClipboardImage => Tone::Cyan,
        Calculator | Warning | Layers | Puzzle | Folder => Tone::Amber,
        Pin => Tone::Rose,
        Doc => Tone::Purple,
        Image => Tone::Pink,
        Terminal => Tone::Emerald,
        Plus => Tone::Lime,
        Edit | Music => Tone::Yellow,
        Trash | Stop | Close | Aperture | Camera | SwitchCamera | Microphone => Tone::Red,
        ClipboardList | WindowLayout => Tone::Blue,
        ClipboardFile => Tone::Indigo,
        Documents | Theme | Film => Tone::Violet,
        Code | Mirror => Tone::Teal,
        Sparkles => Tone::Fuchsia,
        Lock => Tone::Slate,
        Confetti => Tone::Pink,
    }
}

/// Generated gradient-bearing SVG icons, one per role, built on first use.
static GRADIENT_ICONS: [OnceLock<OwnedIcon>; Icon::COUNT] =
    [const { OnceLock::new() }; Icon::COUNT];

/// The linear-gradient definition painted into a generated icon SVG.
fn gradient_defs(top: u32, bottom: u32) -> String {
    format!(
        r##"<defs><linearGradient id="{GRADIENT_ID}" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="0" y2="24"><stop offset="0" stop-color="#{top:06x}"/><stop offset="1" stop-color="#{bottom:06x}"/></linearGradient></defs>"##
    )
}

/// Turns a monochrome Keyline SVG into a full-colour icon whose `currentColor`
/// paint is filled or stroked with a vertical `top`-to-`bottom` gradient. The
/// content is scaled down about the viewBox centre so the icon element can
/// fill its tile and let Rune centre the rendered glyph inside it exactly.
fn gradient_svg(body: &str, top: u32, bottom: u32) -> String {
    let paint = format!("url(#{GRADIENT_ID})");
    let painted = body.replace("currentColor", &paint);
    let Some(end) = painted.find('>') else {
        return painted;
    };
    let mut out = String::with_capacity(painted.len() + 384);
    out.push_str(&painted[..=end]);
    out.push_str(&gradient_defs(top, bottom));
    out.push_str(&format!(
        r#"<g transform="translate(12 12) scale({GLYPH_SCALE}) translate(-12 -12)">"#
    ));
    match painted.rfind("</svg>") {
        Some(close) if close > end => {
            out.push_str(&painted[end + 1..close]);
            out.push_str("</g>");
            out.push_str(&painted[close..]);
        }
        _ => {
            out.push_str(&painted[end + 1..]);
            out.push_str("</g>");
        }
    }
    out
}

/// A cached full-colour Rune icon for `glyph`'s tone gradient.
fn gradient_icon(glyph: Icon) -> IconSource {
    let owned = GRADIENT_ICONS[glyph.index()].get_or_init(|| {
        let source = glyph.two_tone_rune().unwrap_or_else(|| glyph.filled_rune());
        let tone = tone_for(glyph);
        let body = gradient_svg(source.body, tone.shade_400(), tone.shade_500());
        OwnedIcon::from_parts(format!("{}-gradient", source.name), 0.0, body)
    });
    IconSource::from(owned)
}

/// A rounded command icon tile: the theme's neutral tile surface with a
/// slight shadow and the filled Keyline glyph painted in a Tailwind 400-to-500
/// vertical gradient.
pub(crate) fn glyph_tile(glyph: Icon, size: f32, t: Theme, selected: bool, _scale: f32) -> El {
    let tone = tone_for(glyph);
    let shadow_alpha = match (t.dark, selected) {
        (true, true) => 0.40,
        (true, false) => 0.34,
        (false, true) => 0.15,
        (false, false) => 0.11,
    };
    el().size(size, size)
        .center()
        .radius((size * 0.28).clamp(6.0, 11.0))
        .continuous_corners()
        .fill(t.tile)
        .shadow_outside()
        .shadow(1.5, 4.0, Color::BLACK.alpha(shadow_alpha))
        .child(
            icon(gradient_icon(glyph), size)
                .color(rgb(tone.shade_400()))
                .pixel_snap(true),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_use_tailwind_400_to_500_glyph_gradient_for_both_themes() {
        assert_eq!(tone_for(Icon::Aperture), Tone::Red);
        assert_eq!(Tone::Red.gradient(), (rgb(0xff6467), rgb(0xfb2c36)));
        assert_eq!(Tone::Sky.gradient(), (rgb(0x00bcff), rgb(0x00a6f4)));
        assert_eq!(Tone::Yellow.gradient(), (rgb(0xfdc700), rgb(0xf0b100)));
        assert!(Icon::Aperture.two_tone_rune().is_some());
        assert!(Icon::App.two_tone_rune().is_some());
        assert!(Icon::Settings.two_tone_rune().is_none());
    }

    #[test]
    fn gradient_svg_paints_current_color_with_the_tone_gradient() {
        let link = gradient_svg(
            Icon::Link.filled_rune().body,
            Tone::Cyan.shade_400(),
            Tone::Cyan.shade_500(),
        );
        assert!(link.contains(r#"gradientUnits="userSpaceOnUse""#));
        assert!(link.contains(r##"stop-color="#00d3f2""##));
        assert!(link.contains(r##"stop-color="#00b8db""##));
        assert!(!link.contains("currentColor"));
        assert!(link.contains(r#"stroke="url(#ansa-tone)""#));
        // The definition lands inside the root <svg> element, not before it.
        assert!(link.starts_with("<svg"));
        assert!(link.find("<defs>") < link.find("</defs>"));
        assert!(link.find("</defs>") < link.find("<g transform="));
        assert!(link.find("<g transform=") < link.find("<path"));
        assert!(link.contains(r#"translate(12 12) scale(0.58) translate(-12 -12)"#));
        assert!(link.trim_end().ends_with("</g></svg>"));

        let aperture = gradient_svg(
            Icon::Aperture.two_tone_rune().unwrap().body,
            Tone::Red.shade_400(),
            Tone::Red.shade_500(),
        );
        assert!(aperture.contains(r#"fill-opacity="0.4""#));
        assert!(aperture.matches("url(#ansa-tone)").count() >= 2);

        let settings = gradient_svg(
            Icon::Settings.filled_rune().body,
            Tone::Orange.shade_400(),
            Tone::Orange.shade_500(),
        );
        assert!(settings.contains(r##"stop-color="#ff8904""##));
        assert!(settings.contains(r##"stop-color="#ff6900""##));
        assert!(settings.contains(r#"fill="url(#ansa-tone)""#));

        let app = gradient_svg(
            Icon::App.two_tone_rune().unwrap().body,
            Tone::Indigo.shade_400(),
            Tone::Indigo.shade_500(),
        );
        assert!(app.contains(r##"stop-color="#7c86ff""##));
        assert!(app.contains(r##"stop-color="#615fff""##));
        assert!(app.contains(r#"fill-opacity="0.4""#));
        assert!(app.matches("url(#ansa-tone)").count() >= 3);
    }
}
