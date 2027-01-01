//! GNOME's displays through Mutter's `DisplayConfig` interface.
use crate::heads::{Change, Head, Mode};
use anyhow::{Context, Result, bail};
use std::{collections::HashMap, sync::Mutex};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{OwnedValue, Value},
};

type Properties = HashMap<String, OwnedValue>;
type Spec = (String, String, String, String);
type MonitorMode = (String, i32, i32, f64, f64, Vec<f64>, Properties);
type Monitor = (Spec, Vec<MonitorMode>, Properties);
type Logical = (i32, i32, f64, u32, bool, Vec<Spec>, Properties);
type State = (u32, Vec<Monitor>, Vec<Logical>, Properties);

fn proxy() -> Result<Proxy<'static>> {
    static CONNECTION: Mutex<Option<Connection>> = Mutex::new(None);
    let mut slot = CONNECTION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let connection = match slot.as_ref() {
        Some(connection) => connection.clone(),
        None => slot.insert(Connection::session()?).clone(),
    };
    Ok(Proxy::new(
        &connection,
        "org.gnome.Mutter.DisplayConfig",
        "/org/gnome/Mutter/DisplayConfig",
        "org.gnome.Mutter.DisplayConfig",
    )?)
}
fn state(proxy: &Proxy<'_>) -> Result<State> {
    proxy
        .call("GetCurrentState", &())
        .context("asking GNOME for its displays")
}
fn flag(properties: &Properties, name: &str) -> bool {
    properties
        .get(name)
        .is_some_and(|value| matches!(&**value, Value::Bool(true)))
}
fn number(properties: &Properties, name: &str) -> Option<u32> {
    properties
        .get(name)
        .and_then(|value| u32::try_from(&**value).ok())
}
/// `color-mode` and `supported-color-modes` (GNOME 48), a property of each monitor in
/// `GetCurrentState` and of each in `ApplyMonitorsConfig`, where leaving it out means `DEFAULT`:
/// <https://gitlab.gnome.org/GNOME/mutter/-/blob/gnome-50/data/dbus-interfaces/org.gnome.Mutter.DisplayConfig.xml>.
/// Never send a mode the list doesn't have: Mutter 51 takes HDR for a display without it, and ends
/// over `SDR_NATIVE` for one that doesn't offer that.
mod color {
    pub const DEFAULT: u32 = 0;
    pub const BT2100: u32 = 1;
    /// GNOME 50.
    pub const SDR_NATIVE: u32 = 2;
}
fn offers(properties: &Properties, color: u32) -> bool {
    let list = properties.get("supported-color-modes").map(|list| &**list);
    matches!(list, Some(Value::Array(list)) if list.contains(&Value::U32(color)))
}
/// The colour mode a display gets, `None` before GNOME 48. One nobody asked to change stays.
fn color(properties: &Properties, change: &Change) -> Option<u32> {
    let now = number(properties, "color-mode")?;
    Some(match change.hdr {
        Some(true) if offers(properties, color::BT2100) => color::BT2100,
        Some(true) => now,
        _ if change.native_sdr && offers(properties, color::SDR_NATIVE) => color::SDR_NATIVE,
        Some(false) if now == color::BT2100 => color::DEFAULT,
        _ => now,
    })
}
fn mode(mode: &MonitorMode) -> Mode {
    Mode {
        width: mode.1.max(0) as u32,
        height: mode.2.max(0) as u32,
        refresh_mhz: (mode.3 * 1000.).round() as u32,
    }
}
pub(crate) fn heads() -> Result<Vec<Head>> {
    Ok(read(&state(&proxy()?)?))
}
fn read(state: &State) -> Vec<Head> {
    state
        .1
        .iter()
        .map(|(spec, modes, properties)| {
            let logical = state
                .2
                .iter()
                .find(|logical| logical.5.iter().any(|s| s.0 == spec.0));
            let name = properties
                .get("display-name")
                .and_then(|value| <&str>::try_from(&**value).ok());
            let shown = number(properties, "color-mode");
            Head {
                name: spec.0.clone(),
                description: name.unwrap_or(&spec.2).to_owned(),
                make: spec.1.clone(),
                model: spec.2.clone(),
                serial: spec.3.clone(),
                enabled: logical.is_some(),
                modes: modes.iter().map(mode).collect(),
                preferred: modes.iter().find(|m| flag(&m.6, "is-preferred")).map(mode),
                mode: modes.iter().find(|m| flag(&m.6, "is-current")).map(mode),
                position: logical.map_or((0, 0), |l| (l.0, l.1)),
                scale: logical.map_or(1., |l| l.2),
                transform: logical.map_or(0, |l| l.3),
                primary: logical.is_some_and(|l| l.4),
                hdr: shown
                    .filter(|_| offers(properties, color::BT2100))
                    .map(|mode| mode == color::BT2100),
                native_sdr: shown == Some(color::SDR_NATIVE),
            }
        })
        .collect()
}
type NewMonitor<'a> = (String, String, HashMap<&'a str, Value<'a>>);
type NewLogical<'a> = (i32, i32, f64, u32, bool, Vec<NewMonitor<'a>>);

/// Mutter takes whole layouts: every display that stays on, changed or not.
fn layout(state: &State, heads: &[Head], changes: &[Change]) -> Result<Vec<NewLogical<'static>>> {
    let new_primary = changes
        .iter()
        .find(|change| change.primary == Some(true))
        .map(|change| change.name.as_str());
    let mut result = vec![];
    for (head, (_, modes, shown)) in heads.iter().zip(&state.1) {
        let none = Change::default();
        let change = changes
            .iter()
            .find(|c| c.name == head.name)
            .unwrap_or(&none);
        if !change.enabled.unwrap_or(head.enabled) {
            continue;
        }
        let wanted = change.mode.or(head.mode).or(head.preferred);
        let wanted = wanted.context("a display to switch on has no mode")?;
        let id = modes
            .iter()
            .filter(|m| (m.1, m.2) == (wanted.width as i32, wanted.height as i32))
            .min_by_key(|m| mode(m).refresh_mhz.abs_diff(wanted.refresh_mhz))
            .map(|m| m.0.clone());
        let Some(id) = id else {
            bail!(
                "{} offers no {}x{} mode",
                head.name,
                wanted.width,
                wanted.height
            );
        };
        let mut properties = HashMap::new();
        if let Some(color) = color(shown, change) {
            properties.insert("color-mode", Value::U32(color));
        }
        let (x, y) = change.position.unwrap_or(head.position);
        result.push((
            x,
            y,
            change.scale.unwrap_or(head.scale),
            change.transform.unwrap_or(head.transform),
            new_primary.map_or(head.primary, |name| name == head.name),
            vec![(head.name.clone(), id, properties)],
        ));
    }
    let Some(first) = result.first() else {
        bail!("a layout needs a display");
    };
    // Mutter wants one primary and the layout to start at the origin.
    let left = result.iter().map(|l| l.0).min().unwrap_or(first.0);
    let top = result.iter().map(|l| l.1).min().unwrap_or(first.1);
    for logical in &mut result {
        logical.0 -= left;
        logical.1 -= top;
    }
    if !result.iter().any(|logical| logical.4) {
        result[0].4 = true;
    }
    Ok(result)
}
pub(crate) fn apply(plan: &crate::heads::Plan<'_>) -> Result<()> {
    let proxy = proxy()?;
    let state = state(&proxy)?;
    let heads = read(&state);
    let changes = plan(&heads)?;
    if changes.is_empty() {
        return Ok(());
    }
    let layout = layout(&state, &heads, &changes)?;
    // Method 1 is temporary: GNOME neither saves the layout nor asks the user to keep it.
    proxy
        .call::<_, _, ()>(
            "ApplyMonitorsConfig",
            &(state.0, 1u32, layout, HashMap::<&str, Value>::new()),
        )
        .context("GNOME refused the display layout")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One display in `color`, of those it `offers`; no properties at all before GNOME 48.
    fn monitor(color: Option<u32>, offers: &[u32]) -> State {
        let spec: Spec = ("DP-1".into(), "Make".into(), "Model".into(), "1".into());
        let owned = |value: Value<'_>| value.try_to_owned().unwrap();
        let current = Properties::from([("is-current".into(), owned(true.into()))]);
        let mode = |id: &str, width, height, properties| {
            (id.into(), width, height, 60., 1., vec![1.], properties)
        };
        let modes = vec![
            mode("large", 2560, 1440, current),
            mode("small", 1920, 1080, Properties::new()),
        ];
        let properties = color.map_or_else(Properties::new, |color| {
            Properties::from([
                ("color-mode".into(), owned(color.into())),
                (
                    "supported-color-modes".into(),
                    owned(offers.to_vec().into()),
                ),
            ])
        });
        (
            1,
            vec![(spec.clone(), modes, properties)],
            vec![(0, 0, 1., 0, true, vec![spec], Properties::new())],
            Properties::new(),
        )
    }
    fn sent(state: &State, change: Change) -> Option<u32> {
        let layout = layout(state, &read(state), &[change]).unwrap();
        match layout[0].5[0].2.get("color-mode") {
            Some(Value::U32(color)) => Some(*color),
            None => None,
            other => panic!("{other:?}"),
        }
    }
    fn smaller() -> Change {
        Change {
            mode: Some(Mode {
                width: 1920,
                height: 1080,
                refresh_mhz: 60_000,
            }),
            ..Change::of("DP-1")
        }
    }
    fn hdr(on: bool) -> Change {
        Change {
            hdr: Some(on),
            ..Change::of("DP-1")
        }
    }

    #[test]
    fn hdr_is_offered_only_where_the_display_takes_it() {
        let offered = |color, offers: &[u32]| read(&monitor(color, offers))[0].hdr;
        assert_eq!(offered(None, &[]), None);
        assert_eq!(offered(Some(0), &[0]), None);
        assert_eq!(offered(Some(2), &[0, 2]), None);
        assert_eq!(offered(Some(0), &[0, 1]), Some(false));
        assert_eq!(offered(Some(2), &[0, 2, 1]), Some(false));
        assert_eq!(offered(Some(1), &[0, 2, 1]), Some(true));
        // One asked for all the same is not sent.
        assert_eq!(sent(&monitor(Some(0), &[0]), hdr(true)), Some(0));
    }

    #[test]
    fn a_layout_change_keeps_each_colour_mode() {
        assert_eq!(sent(&monitor(None, &[]), smaller()), None);
        for color in [0, 1, 2] {
            assert_eq!(
                sent(&monitor(Some(color), &[0, 2, 1]), smaller()),
                Some(color)
            );
        }
        assert_eq!(sent(&monitor(Some(2), &[0, 2]), smaller()), Some(2));
    }

    #[test]
    fn hdr_goes_back_to_the_colours_it_came_from() {
        let native = Change {
            native_sdr: true,
            ..hdr(false)
        };
        assert_eq!(sent(&monitor(Some(2), &[0, 2, 1]), hdr(true)), Some(1));
        let in_hdr = monitor(Some(1), &[0, 2, 1]);
        assert_eq!(sent(&in_hdr, native.clone()), Some(2));
        assert_eq!(sent(&in_hdr, hdr(false)), Some(0));
        assert_eq!(sent(&monitor(Some(1), &[0, 1]), native.clone()), Some(0));
        // In the wrong SDR it isn't there yet.
        assert!(!native.met_by(&read(&monitor(Some(0), &[0, 2, 1]))[0]));
        assert!(native.met_by(&read(&monitor(Some(2), &[0, 2, 1]))[0]));
        assert!(hdr(false).met_by(&read(&monitor(Some(2), &[0, 2, 1]))[0]));
    }
}
