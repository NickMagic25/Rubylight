//! Exercise the real recovery path on a private session bus.
use super::*;
use std::{collections::HashMap, process::Command, sync::Arc};
use zbus::zvariant::{OwnedValue, Value};

type Properties = HashMap<String, OwnedValue>;
type Spec = (String, String, String, String);
type MonitorMode = (String, i32, i32, f64, f64, Vec<f64>, Properties);
type Physical = (Spec, Vec<MonitorMode>, Properties);
type Logical = (i32, i32, f64, u32, bool, Vec<Spec>, Properties);
type Layout = Vec<(i32, i32, f64, u32, bool, Vec<(String, String, Properties)>)>;

struct Mutter {
    serial: u32,
    attempts: Arc<Mutex<Vec<u32>>>,
}

#[zbus::interface(name = "org.gnome.Mutter.DisplayConfig")]
impl Mutter {
    fn get_current_state(&mut self) -> (u32, Vec<Physical>, Vec<Logical>, Properties) {
        let serial = self.serial;
        let monitor = if serial == 1 { "B" } else { "A" };
        let spec: Spec = ("DP-1".into(), "Make".into(), "Model".into(), monitor.into());
        let target: MonitorMode = (
            "target".into(),
            1920,
            1080,
            60.,
            1.,
            vec![1.],
            Properties::new(),
        );
        // Swap immediately after answering. A accepts exactly the same mode.
        self.serial = 2;
        (
            serial,
            vec![(spec.clone(), vec![target], Properties::new())],
            vec![(0, 0, 1., 0, true, vec![spec], Properties::new())],
            Properties::new(),
        )
    }

    fn apply_monitors_config(
        &self,
        serial: u32,
        _method: u32,
        _layout: Layout,
        _properties: Properties,
    ) -> zbus::fdo::Result<()> {
        self.attempts.lock().unwrap().push(serial);
        if serial != self.serial {
            return Err(zbus::fdo::Error::Failed("stale serial".into()));
        }
        Ok(())
    }
}

/// GNOME 50 with one HDR display that shows SDR in its own colours.
struct Colours {
    color: Arc<Mutex<u32>>,
    refuse_hdr: Arc<Mutex<bool>>,
}

#[zbus::interface(name = "org.gnome.Mutter.DisplayConfig")]
impl Colours {
    fn get_current_state(&self) -> (u32, Vec<Physical>, Vec<Logical>, Properties) {
        let owned = |value: Value<'_>| value.try_to_owned().unwrap();
        let spec: Spec = ("DP-1".into(), "Make".into(), "Model".into(), "1".into());
        let current = Properties::from([("is-current".into(), owned(true.into()))]);
        let mode = ("mode".into(), 2560, 1440, 60., 1., vec![1.], current);
        let color = *self.color.lock().unwrap();
        let properties = Properties::from([
            ("color-mode".into(), owned(color.into())),
            (
                "supported-color-modes".into(),
                owned(vec![0u32, 2, 1].into()),
            ),
        ]);
        (
            1,
            vec![(spec.clone(), vec![mode], properties)],
            vec![(0, 0, 1., 0, true, vec![spec], Properties::new())],
            Properties::new(),
        )
    }

    fn apply_monitors_config(
        &self,
        _serial: u32,
        _method: u32,
        layout: Layout,
        _properties: Properties,
    ) -> zbus::fdo::Result<()> {
        let color = layout[0].5[0].2.get("color-mode");
        let color = color.map_or(0, |color| u32::try_from(&**color).unwrap());
        if color == 1 && *self.refuse_hdr.lock().unwrap() {
            return Err(zbus::fdo::Error::Failed("no HDR here".into()));
        }
        *self.color.lock().unwrap() = color;
        Ok(())
    }
}

/// Whether `test` still has to run: it does in a process with a session bus of its own.
fn on_a_private_bus(test: &str) -> Result<bool> {
    const CHILD: &str = "RUBYLIGHT_TEST_PRIVATE_MUTTER";
    if std::env::var_os(CHILD).is_some() {
        return Ok(true);
    }
    let status = Command::new("dbus-run-session")
        .arg("--")
        .arg(std::env::current_exe()?)
        .arg(test)
        .env(CHILD, "1")
        .env("XDG_CURRENT_DESKTOP", "GNOME")
        .status()?;
    anyhow::ensure!(status.success());
    Ok(false)
}

#[test]
fn gnome_keeps_its_colours_and_a_refused_hdr_ends_nothing() -> Result<()> {
    use crate::display::{Guard, VirtualOptions};
    if !on_a_private_bus("gnome_keeps_its_colours_and_a_refused_hdr_ends_nothing")? {
        return Ok(());
    }
    let color = Arc::new(Mutex::new(2));
    let refuse_hdr = Arc::new(Mutex::new(true));
    let _server = zbus::blocking::connection::Builder::session()?
        .name("org.gnome.Mutter.DisplayConfig")?
        .serve_at(
            "/org/gnome/Mutter/DisplayConfig",
            Colours {
                color: color.clone(),
                refuse_hdr: refuse_hdr.clone(),
            },
        )?
        .build()?;
    let shown = || *color.lock().unwrap();
    let hdr_stream = || {
        let rate = butterpollo_media_policy::framegen::Rate(60_000);
        let options = VirtualOptions::default();
        Guard::new_virtual_options(
            "DP-1",
            false,
            "",
            2560,
            1440,
            rate,
            Some(true),
            None,
            None,
            &options,
        )
    };
    // The stream starts, and the picture stays SDR.
    drop(hdr_stream()?);
    assert_eq!(shown(), 2);

    *refuse_hdr.lock().unwrap() = false;
    let before = desktop_head()?;
    let mut stream = hdr_stream()?;
    assert_eq!(shown(), 1);
    stream.rotate(180)?;
    assert_eq!(shown(), 1);
    // RTX HDR and the way back leave HDR while the stream runs.
    assert!(stream.switch_hdr(Some(false))?);
    assert_eq!(shown(), 2);
    assert!(stream.switch_hdr(Some(true))?);
    drop(stream);
    assert_eq!(shown(), 2);

    // A host that died in HDR left its journal, and a layout of several displays its snapshot.
    let journal = serde_json::to_string(&Settings::of(&before))?;
    let layout = serde_json::to_string(&Snapshot::capture()?)?;
    *color.lock().unwrap() = 1;
    let mut left = Journal::default();
    left.displays.insert(
        Monitor::of(&before).device_id,
        serde_json::from_str(&journal)?,
    );
    undo(&mut left, tempfile::tempdir()?.path(), None)?;
    assert_eq!(shown(), 2);
    *color.lock().unwrap() = 1;
    Snapshot::decode(&serde_json::from_str(&layout)?)?.restore()?;
    assert_eq!(shown(), 2);
    Ok(())
}

fn desktop_head() -> Result<Head> {
    let mut heads = rubylight_linux_desktop::heads()?;
    heads.pop().context("no display")
}

#[test]
fn replacement_keeps_the_original_journal_entry() -> Result<()> {
    if !on_a_private_bus("replacement_keeps_the_original_journal_entry")? {
        return Ok(());
    }
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let _server = zbus::blocking::connection::Builder::session()?
        .name("org.gnome.Mutter.DisplayConfig")?
        .serve_at(
            "/org/gnome/Mutter/DisplayConfig",
            Mutter {
                serial: 1,
                attempts: attempts.clone(),
            },
        )?
        .build()?;
    let original = Head {
        name: "DP-1".into(),
        make: "Make".into(),
        model: "Model".into(),
        serial: "B".into(),
        mode: Some(Mode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60000,
        }),
        scale: 1.,
        ..Head::default()
    };
    let id = Monitor::of(&original).device_id;
    let mut left = Journal::default();
    left.displays.insert(id.clone(), Settings::of(&original));
    let directory = tempfile::tempdir()?;
    // The first attempt must use B's stale serial. A retry sees A and must stop before writing.
    for expected in ["stale serial", "cannot confirm the original monitor"] {
        let error = undo(&mut left, directory.path(), None).unwrap_err();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
        assert!(left.displays.contains_key(&id));
        assert_eq!(*attempts.lock().unwrap(), [1]);
    }
    Ok(())
}
