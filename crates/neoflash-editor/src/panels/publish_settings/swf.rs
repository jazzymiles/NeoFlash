//! The SWF page edits the same draft used by Publish and direct movie export.
use super::{PublishSettingsDraft, Ui, c, form_row, group_caption, metrics};
use neoflash_export::{SwfAudioEncoding, SwfPublishProfile};

fn audio_row(ui: &mut Ui, label: &str, encoding: &mut SwfAudioEncoding, initial_kbps: u16) {
    form_row(ui, label, |ui| {
        let mut mp3 = matches!(encoding, SwfAudioEncoding::Mp3 { .. });
        let gap = ui.spacing().item_spacing.x;
        let width = metrics::field_s().min((ui.available_width() - 2. * gap) / 3.);
        if c::Select::options(
            ui,
            (label, "encoding"),
            &mut mp3,
            &[(false, "Original"), (true, "MP3")],
            width,
        ) {
            *encoding = if mp3 {
                SwfAudioEncoding::Mp3 {
                    kbps: initial_kbps,
                    stereo: false,
                }
            } else {
                SwfAudioEncoding::Original
            };
        }
        if let SwfAudioEncoding::Mp3 { kbps, stereo } = encoding {
            c::Select::new((label, "bitrate"), &format!("{kbps} kbps"))
                .width(width)
                .show(ui, |ui| {
                    for &rate in SwfAudioEncoding::BITRATES {
                        if ui
                            .add(c::MenuItem::new(&format!("{rate} kbps")).checked(rate == *kbps))
                            .clicked()
                        {
                            *kbps = rate;
                            ui.close();
                        }
                    }
                });
            c::Select::options(
                ui,
                (label, "channels"),
                stereo,
                &[(false, "Mono"), (true, "Stereo")],
                width,
            );
        }
    });
}

pub(super) fn settings_page(
    ui: &mut Ui,
    project: &neoflash_core::Project,
    draft: &mut PublishSettingsDraft,
) {
    use SwfPublishProfile::{FlashPlayer8Avm1, FlashPlayer9Avm2, FlashPlayer10Avm2};
    let prefs = &mut draft.settings;
    let movie = &mut prefs.swf_movie;
    form_row(ui, "Version", |ui| {
        c::Select::options(
            ui,
            "swf-version",
            &mut prefs.swf_profile,
            &[
                (None, "Auto (document)"),
                (Some(FlashPlayer8Avm1), "Flash Player 8"),
                (Some(FlashPlayer9Avm2), "Flash Player 9"),
                (Some(FlashPlayer10Avm2), "Flash Player 10"),
            ],
            metrics::field_l(),
        );
    });
    form_row(ui, "Load order", |ui| {
        c::Select::options(
            ui,
            "swf-load",
            &mut movie.top_down,
            &[(false, "Bottom up"), (true, "Top down")],
            metrics::field_l(),
        );
    });
    form_row(ui, "Script", |ui| {
        c::Select::options(
            ui,
            "swf-script",
            &mut prefs.swf_scriptless,
            &[
                (false, project.effective_script_language().display_label()),
                (true, "Visuals only"),
            ],
            metrics::field_l(),
        );
    });
    group_caption(ui, "Audio");
    audio_row(ui, "Audio stream", &mut movie.audio_stream, 16);
    audio_row(ui, "Audio event", &mut movie.audio_event, 80);
    group_caption(ui, "Movie");
    form_row(ui, "JPEG quality", |ui| {
        let mut override_quality = movie.jpeg_quality.is_some();
        let mut q = f64::from(movie.jpeg_quality.unwrap_or(80));
        ui.add(c::Checkbox::new(&mut override_quality, "Override"));
        ui.add_enabled(
            override_quality,
            c::Slider::new(&mut q, 1.0..=100.0, "JPEG quality")
                .value(c::SliderValue::Field)
                .unit("%")
                .width(metrics::field_m()),
        );
        movie.jpeg_quality = override_quality.then_some(q.round().clamp(1., 100.) as u8);
    });
    for (flag, label) in [
        (&mut prefs.swf_compress, "Compress movie"),
        (&mut prefs.swf_outline_text, "Outline static text"),
        (&mut movie.export_hidden_layers, "Export hidden layers"),
        (&mut movie.omit_trace, "Omit trace actions"),
        (&mut movie.generate_size_report, "Generate size report"),
    ] {
        form_row(ui, "", |ui| ui.add(c::Checkbox::new(flag, label)));
    }
    form_row(ui, "Script time limit", |ui| {
        let mut override_timeout = movie.script_timeout.is_some();
        let mut timeout = f64::from(movie.script_timeout.unwrap_or(15));
        ui.add(c::Checkbox::new(&mut override_timeout, "Override"));
        ui.add_enabled(
            override_timeout,
            c::Field::new(&mut timeout, "Script time limit")
                .unit("s")
                .range(1.0..=65535.)
                .width(metrics::field_s()),
        );
        movie.script_timeout = override_timeout.then_some(timeout.round().clamp(1., 65535.) as u16);
    });
}
