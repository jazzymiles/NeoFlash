//! Small code text, diagnostics and line metadata must remain legible on every surface they use.
use eframe::egui::{self, Color32};
use neoflash_ui::{
    Theme,
    components::code::{self, CompilerMessage, Severity, Token},
    theme, typography,
};

fn luminance(color: Color32) -> f32 {
    assert!(
        color.is_opaque(),
        "composite translucent colours before comparing contrast"
    );
    // Color32 stores sRGB. Rgba converts the channels to linear light.
    let c = egui::Rgba::from(color);
    0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b()
}

fn legible(
    theme: Theme,
    role: impl std::fmt::Debug,
    text: Color32,
    surface: &str,
    background: Color32,
) {
    let a = luminance(text);
    let b = luminance(background);
    let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
    assert!(
        ratio >= 4.5,
        "{theme:?} {role:?} ({text:?}) on {surface} ({background:?}) = {ratio:.4}"
    );
}

const SEVERITIES: [Severity; 4] = [
    Severity::Info,
    Severity::Success,
    Severity::Warning,
    Severity::Error,
];

#[test]
fn syntax_and_diagnostics_contrast_across_builtin_themes() {
    for theme in Theme::ALL {
        let p = theme.palette();
        for (surface, background) in [
            ("code", p.bg_field),
            ("current line", p.syntax_current_line),
            ("selection", p.syntax_selection),
        ] {
            for token in [
                Token::Plain,
                Token::Identifier,
                Token::Punct,
                Token::Keyword,
                Token::Type,
                Token::Function,
                Token::String,
                Token::Number,
                Token::Comment,
                Token::Tag,
                Token::Attr,
            ] {
                legible(theme, token, token.color(p), surface, background);
            }
            // Diagnostic underlines share the editor backgrounds.
            for severity in SEVERITIES {
                legible(theme, severity, severity.color(p), surface, background);
            }
        }
        for severity in SEVERITIES {
            let color = severity.color(p);
            legible(theme, severity, color, "gutter", p.bg_panel);
            legible(theme, severity, color, "diagnostic", severity.fill(p));
            legible(
                theme,
                "message",
                p.text_primary,
                severity.label(),
                severity.fill(p),
            );
        }
        legible(theme, "timestamp", p.text_tertiary, "output", p.bg_field);
    }
}

// Read the actual glyph colour, including text whose colour is resolved after layout.
fn painted(output: &egui::FullOutput, text: &str) -> Color32 {
    output
        .shapes
        .iter()
        .find_map(|s| {
            let egui::Shape::Text(t) = &s.shape else {
                return None;
            };
            if t.galley.text() != text {
                return None;
            }
            let color = t.galley.job.sections[0].format.color;
            Some(
                t.override_text_color
                    .unwrap_or(if color == Color32::PLACEHOLDER {
                        t.fallback_color
                    } else {
                        color
                    }),
            )
        })
        .unwrap_or_else(|| panic!("missing text {text:?}"))
}

#[test]
fn compiler_locations_and_status_text_keep_contrast_on_hover() {
    for theme in Theme::ALL {
        let ctx = egui::Context::default();
        ctx.set_fonts(typography::font_definitions());
        theme::install(&ctx, theme);
        let p = theme.palette();
        let mut status = egui::Rect::NOTHING;
        for hovered in [false, true] {
            let mut input = egui::RawInput::default();
            if hovered {
                input
                    .events
                    .push(egui::Event::PointerMoved(status.center()));
            }
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    for severity in SEVERITIES {
                        ui.add(CompilerMessage {
                            severity,
                            message: "Message",
                            location: severity.label(),
                        });
                    }
                    let response = code::script_status(ui, 7, 2, 9, Some((3, 5)));
                    status = response.rect;
                    assert_eq!(response.hovered(), hovered);
                });
            });
            for severity in SEVERITIES {
                legible(
                    theme,
                    "location",
                    painted(&output, severity.label()),
                    severity.label(),
                    severity.fill(p),
                );
            }
            let background = if hovered { p.bg_hover } else { p.bg_panel };
            for text in ["Line 7, Col 2  ·  9 lines", "·", "3", "5"] {
                legible(theme, text, painted(&output, text), "status", background);
            }
        }
    }
}
