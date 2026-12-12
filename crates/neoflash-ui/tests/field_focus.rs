//! Keyboard traversal is tested on the focused AccessKit node, including unnamed stops.
use eframe::egui::{self, Event, Key, Modifiers, accesskit::Role};
use neoflash_ui::{Theme, components as c, metrics, theme, typography};

struct Form {
    ctx: egui::Context,
    minutes: f64,
    folder: String,
    search: String,
    search_changed: bool,
    choice: bool,
}

impl Form {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ctx.set_fonts(typography::font_definitions());
        theme::install(&ctx, Theme::Light);
        // Inspect the popup's focus colour after fading in, independent of frame time.
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let mut form = Self {
            ctx,
            minutes: 5.0,
            folder: "build".into(),
            search: "Star".into(),
            search_changed: false,
            choice: false,
        };
        form.frame(None);
        form
    }

    fn frame(&mut self, key: Option<(Key, Modifiers, bool)>) -> egui::FullOutput {
        let mut input = egui::RawInput::default();
        if let Some((key, modifiers, pressed)) = key {
            input.modifiers = modifiers;
            input.events.push(Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            });
        }
        self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.add(c::Button::new("Previous"));
                c::Select::new("theme", "Dark").show(ui, |ui| {
                    if ui.add(c::MenuItem::new("Light")).clicked() {
                        self.choice = true;
                    }
                });
                c::Select::new("scale", "100%").show(ui, |_| {});
                let minutes = ui.add(
                    c::Field::new(&mut self.minutes, "Autosave minutes")
                        .prefix("Save")
                        .unit("min")
                        .stepper()
                        .range(1.0..=60.0)
                        .width(180.0),
                );
                let folder =
                    ui.add(c::TextField::new(&mut self.folder, "Output folder").prefix("Path"));
                let search =
                    ui.add(c::Search::new(&mut self.search, "Search library").width(200.0));
                self.search_changed |= search.changed();
                ui.add(c::Button::new("Next"));
                let mut color = egui::Color32::WHITE;
                c::ColorField::new(&mut color, "Fill color").show(ui);
                for field in [minutes, folder, search] {
                    let edit_id = c::TextField::edit_id(field.id);
                    assert!(ctx.read_response(edit_id).is_some());
                }
            });
        })
    }

    fn press(&mut self, key: Key, mods: Modifiers) -> egui::FullOutput {
        self.frame(Some((key, mods, true)));
        // Reverse Tab is scheduled by egui for the following pass.
        self.frame(Some((key, mods, false)))
    }

    fn tab(&mut self, shift: bool) -> egui::FullOutput {
        self.press(
            Key::Tab,
            if shift {
                Modifiers::SHIFT
            } else {
                Modifiers::NONE
            },
        )
    }

    fn focused<'a>(
        &self,
        output: &'a egui::FullOutput,
        name: &str,
        role: Role,
    ) -> &'a egui::accesskit::Node {
        let tree = output.platform_output.accesskit_update.as_ref().unwrap();
        let id = self.ctx.memory(|m| m.focused()).expect("keyboard focus");
        assert_eq!(tree.focus, egui::accesskit::NodeId::from(id.value()));
        let node = &tree
            .nodes
            .iter()
            .find(|(id, _)| *id == tree.focus)
            .expect("focused node")
            .1;
        assert_eq!((node.label(), node.role()), (Some(name), role));
        assert_eq!(
            tree.nodes
                .iter()
                .filter(|(_, n)| n.label() == Some(name))
                .count(),
            1,
            "{name} named twice"
        );
        let bounds = node.bounds().unwrap();
        let center = egui::pos2(
            ((bounds.x0 + bounds.x1) * 0.5) as f32,
            ((bounds.y0 + bounds.y1) * 0.5) as f32,
        );
        let focus = theme::palette(&self.ctx).border_focus;
        assert!(output.shapes.iter().any(|item| matches!(&item.shape, egui::Shape::Rect(r)
            if r.stroke.color == focus && r.stroke.width == metrics::FOCUS_RING && r.rect.contains(center))),
            "no focus indication for {name}");
        node
    }
}

#[test]
fn tab_visits_each_named_field_once_in_both_directions() {
    let order = [
        ("Previous", Role::Button),
        ("Dark", Role::ComboBox),
        ("100%", Role::ComboBox),
        ("Increase", Role::Button),
        ("Decrease", Role::Button),
        ("Autosave minutes", Role::SpinButton),
        ("Output folder", Role::TextInput),
        ("Search library", Role::TextInput),
        ("Clear search", Role::Button),
        ("Next", Role::Button),
        ("Fill color", Role::ColorWell),
        ("Fill color hex", Role::TextInput),
        ("Alpha", Role::SpinButton),
    ];
    for density in metrics::Density::ALL {
        metrics::set_density(density);
        let mut form = Form::new();
        for (name, role) in order {
            let frame = form.tab(false);
            let node = form.focused(&frame, name, role);
            match name {
                "Autosave minutes" => {
                    assert_eq!(node.value(), Some("5 min"));
                    assert_eq!(node.numeric_value(), Some(5.0));
                }
                "Output folder" => assert_eq!(node.value(), Some("build")),
                "Search library" => assert_eq!(node.value(), Some("Star")),
                _ => {}
            }
        }
        for (name, role) in order.into_iter().rev().skip(1) {
            let frame = form.tab(true);
            form.focused(&frame, name, role);
        }
    }
}

#[test]
fn enter_operates_the_select_and_clear_returns_focus_to_the_editor() {
    let mut form = Form::new();
    form.tab(false);
    form.tab(false);
    let frame = form.press(Key::Enter, Modifiers::NONE);
    assert_eq!(
        form.focused(&frame, "Dark", Role::ComboBox).is_expanded(),
        Some(true)
    );
    let frame = form.tab(false);
    form.focused(&frame, "Light", Role::Button);
    form.press(Key::Enter, Modifiers::NONE);
    assert!(form.choice, "Enter activates a menu item");

    let mut form = Form::new();
    for _ in 0..6 {
        form.tab(false);
    }
    form.press(Key::ArrowUp, Modifiers::SHIFT);
    assert_eq!(form.minutes, 15.0);
    form.press(Key::Enter, Modifiers::NONE);
    assert_eq!(form.minutes, 15.0);
    assert!(form.ctx.memory(|m| m.focused()).is_none());

    for clear_key in [Key::Enter, Key::Escape] {
        let mut form = Form::new();
        for _ in 0..8 {
            form.tab(false);
        }
        let edit = form.ctx.memory(|m| m.focused());
        if clear_key == Key::Enter {
            form.tab(false);
        }
        let frame = form.press(clear_key, Modifiers::NONE);
        assert!(form.search.is_empty() && form.search_changed);
        assert_eq!(form.ctx.memory(|m| m.focused()), edit);
        let node = form.focused(&frame, "Search library", Role::TextInput);
        assert_eq!(node.value(), Some(""));
        let frame = form.tab(false);
        form.focused(&frame, "Next", Role::Button);
    }
}
