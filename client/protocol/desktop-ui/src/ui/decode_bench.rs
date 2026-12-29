//! Local codec comparison. Choices live with the launcher, independent of saved stream settings.
use super::*;
use nightjar_desktop_config::decode_bench::{Failure, Report, Stage};
use nightjar_policy::decode_bench::{Settings as Spec, Verdict};

const SIZES: [(u32, u32); 4] = [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)];
const RATES: [u32; 7] = [30, 60, 90, 120, 144, 165, 240];

pub(super) struct Options {
    pub(super) size: Option<(u32, u32)>,
    pub(super) rate: Option<u32>,
    width: u32,
    height: u32,
    hz: f64,
    mbps: f64,
    hdr: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            size: Some(SIZES[1]),
            rate: Some(60),
            width: 1920,
            height: 1080,
            hz: 60.,
            mbps: 20.,
            hdr: false,
        }
    }
}
impl Options {
    fn spec(&self) -> Option<Spec> {
        let (w, h) = self.size.unwrap_or((self.width, self.height));
        let hz = self.rate.map_or(self.hz, f64::from);
        Spec::parse(
            &w.to_string(),
            &h.to_string(),
            &format!("{hz:.3}"),
            &format!("{:.3}", self.mbps),
            self.hdr,
        )
    }
    fn controls(&mut self, ui: &mut Ui) -> Response {
        let size = |s: Option<(u32, u32)>| {
            s.map_or_else(|| tr("Custom").to_owned(), |(w, h)| format!("{w} × {h}"))
        };
        let first = row(ui, "Resolution", "", |ui| {
            Combo::from_id_salt("decode-size")
                .selected_text(size(self.size))
                .show_ui(ui, |ui| {
                    for s in SIZES.map(Some).into_iter().chain([None]) {
                        ui.selectable_value(&mut self.size, s, size(s));
                    }
                })
                .response
        });
        if self.size.is_none() {
            for (name, n, range) in [
                (en("Width"), &mut self.width, 640..=7680),
                (en("Height"), &mut self.height, 360..=4320),
            ] {
                row(ui, name, "", |ui| {
                    step_value(ui, n, range, 2., |v| v.speed(2.))
                });
            }
        }
        let rate =
            |r: Option<u32>| r.map_or_else(|| tr("Custom").to_owned(), |v| format!("{v} Hz"));
        row(ui, "Refresh rate", "", |ui| {
            Combo::from_id_salt("decode-rate")
                .selected_text(rate(self.rate))
                .show_ui(ui, |ui| {
                    for r in RATES.map(Some).into_iter().chain([None]) {
                        ui.selectable_value(&mut self.rate, r, rate(r));
                    }
                })
                .response
        });
        if self.rate.is_none() {
            row(ui, "Frame rate", "", |ui| {
                step_value(ui, &mut self.hz, 10.0..=480., 1., |v| {
                    v.max_decimals(3).suffix(" Hz")
                })
            });
        }
        // Keep the slider's cached full width out of rows inserted by Custom.
        ui.push_id("decode-bitrate", |ui| {
            row(ui, "Bitrate", "", |ui| {
                log_slider(
                    ui,
                    &mut self.mbps,
                    1.0..=500.,
                    0.1,
                    |v| format!("{v} Mbps"),
                    |r| {
                        r.logarithmic(true)
                            .step_by(0.1)
                            .clamping(egui::SliderClamping::Edits)
                    },
                    |v| v.max_decimals(3).speed(0.1).suffix(" Mbps"),
                )
            });
        });
        row(
            ui,
            "HDR",
            if self.hdr {
                en("H.264 does not support HDR in this test.")
            } else {
                ""
            },
            |ui| toggle(ui, &mut self.hdr),
        );
        first
    }
}
fn caption(ui: &mut Ui, line: impl Into<String>) {
    ui.label(
        RichText::new(line.into())
            .font(regular(text::BODY))
            .color(ON_SURFACE_VARIANT),
    );
}
fn results(ui: &mut Ui, report: &Report) {
    let Some(s) = report.settings else { return };
    let fps = f64::from(s.fps_milli) / 1000.;
    let mode = if s.hdr { "HDR" } else { "SDR" };
    ui.add_space(space::M);
    caption(
        ui,
        format!(
            "{} × {} · {fps} Hz · {} Mbps · {mode}",
            s.width,
            s.height,
            f64::from(s.bitrate_kbps) / 1000.
        ),
    );
    if let Some(codec) = report.recommended {
        caption(ui, format!("{} · {codec}", tr("Recommended")));
    }
    for r in &report.results {
        let verdict = match r.verdict {
            Verdict::Smooth => tr("Smooth"),
            Verdict::Borderline => tr("Borderline"),
            Verdict::CannotKeepUp => tr("Can’t keep up"),
            Verdict::Unsupported => tr("Not supported"),
        };
        ui.add_space(space::M);
        ui.label(
            RichText::new(format!("{} · {verdict}", r.codec))
                .font(bold(text::BODY))
                .color(ON_SURFACE),
        );
        if let Some(error) = r.failure {
            caption(
                ui,
                match error {
                    Failure::Hdr => tr("H.264 does not support HDR in this test."),
                    Failure::Memory => {
                        tr("Not enough free memory. Try a lower resolution or bitrate.")
                    }
                    Failure::Invalid => tr("Check the resolution, refresh rate and bitrate."),
                    Failure::Generation => tr("Could not generate the clip."),
                    Failure::Stall => tr("The decoder stopped responding."),
                    Failure::Decoder => tr("No decoder returned a usable picture."),
                },
            );
        }
        if let Some(t) = r.stats {
            caption(
                ui,
                format!(
                    "{:.2} / {fps} fps · {} {}/{} · {} {:.1}",
                    t.fps,
                    tr("Late frames"),
                    t.late,
                    t.frames,
                    tr("Maximum fps"),
                    t.highest_fps
                ),
            );
            caption(
                ui,
                format!(
                    "p50 {:.2} ms · p95 {:.2} ms · p99 {:.2} ms",
                    t.p50_ms, t.p95_ms, t.p99_ms
                ),
            );
        }
        if let Some(kbps) = r.actual_kbps {
            let mut line = format!("{} Mbps", f64::from(kbps) / 1000.);
            if let Some(decoder) = &r.decoder {
                let kind = match r.hardware {
                    Some(true) => tr("hardware"),
                    Some(false) => tr("software"),
                    None => tr("Unknown"),
                };
                line = format!("{decoder} · {kind} · {line}");
            }
            caption(ui, line);
        }
    }
}
impl Launcher {
    pub(super) fn decode_page(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        let focus = std::mem::take(&mut self.focus_screen);
        let mut copy = false;
        let ran = egui::Id::unique("decode-ran");
        column(ui, SETTINGS_W, |ui| {
            let report = &self.decode_report;
            if let Some((codec, stage, percent)) = report.progress {
                ui.data_mut(|d| d.insert_temp(ran, true));
                let stop = primary_button(ui, "Stop test");
                if focus || ui.memory(|m| m.focused().is_none()) {
                    stop.request_focus();
                }
                if stop.clicked() {
                    commands.push(Command::StopDecodeBenchmark);
                }
                ui.add_space(space::M);
                let label = match stage {
                    Stage::Generate => tr("Generating clip…"),
                    Stage::Settle => tr("Preparing"),
                    Stage::Paced => tr("Testing…"),
                    Stage::Maximum => tr("Maximum fps"),
                    Stage::Stopping => tr("Stopping…"),
                };
                caption(ui, format!("{codec} · {label}  {percent}%"));
                results(ui, report);
            } else {
                let finished = ui.data_mut(|d| d.remove_temp::<bool>(ran)).is_some();
                let shown = !report.results.is_empty();
                // Finished results come first: under the settings a phone would hide them.
                if shown {
                    results(ui, report);
                    ui.add_space(space::M);
                    let button = quiet_button(ui, "Copy results");
                    if focus || finished {
                        button.request_focus();
                    }
                    copy = button.clicked();
                    ui.add_space(space::L);
                }
                caption(
                    ui,
                    tr("Compare H.264, HEVC and AV1 on this device without a PC."),
                );
                ui.add_space(space::M);
                let first = self.decode_options.controls(ui);
                if !shown && (focus || finished) {
                    first.request_focus();
                }
                ui.add_space(space::M);
                if let Some(s) = self.decode_options.spec() {
                    if primary_button(ui, "Start test").clicked() {
                        commands.push(Command::StartDecodeBenchmark(s));
                    }
                } else {
                    caption(ui, tr("Use even values for width and height."));
                }
            }
        });
        if copy {
            self.copy_report("decoding-results.json", self.decode_report.json());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn custom_dimensions_and_fractional_rates_are_exact() {
        let mut options = Options {
            size: None,
            rate: None,
            width: 1919,
            height: 1200,
            hz: 59.94,
            mbps: 42.125,
            hdr: true,
        };
        assert!(options.spec().is_none());
        options.width = 1920;
        let s = options.spec().unwrap();
        assert_eq!(
            (s.width, s.height, s.fps_milli, s.bitrate_kbps, s.hdr),
            (1920, 1200, 59940, 42125, true)
        );
    }
}
