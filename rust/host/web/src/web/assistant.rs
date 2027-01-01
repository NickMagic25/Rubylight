//! `/api/assistant`: the owner's side of AI troubleshooting. Shows who asks, who
//! has access, what was read and what was proposed; a click allows, refuses,
//! ends, applies, declines or undoes. Only for a signed-in console, never an API
//! token, which an assistant could hold itself (`web::guard`).
use super::error;
use axum::{
    body::Bytes,
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use butterpollo_config::config::AssistDuration;
use butterpollo_session::{assist::proposals::Refusal, mcp_bridge::unix_time_ms};
use butterpollo_stream::{mcp_bridge::active_bridge, state::Shared};
use rubylight_native_api::mcp_ipc::{AgentActionEntry, assist::AssistRight};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::PoisonError;

pub(super) const PATH: &str = "/api/assistant";
const MAX_BODY: usize = 1024;
/// How long after an agent's last action a click may still be its own: it can press the
/// button, give up control and so let the release finish the click.
const AGENT_CLICK_MS: u64 = 10_000;

/// What the prompt of a console page from before the choice says.
fn one_hour() -> String {
    AssistDuration::OneHour.name().to_owned()
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Click {
    Allow {
        id: String,
        /// The duration the prompt showed.
        #[serde(default = "one_hour")]
        duration: String,
    },
    /// One more right for the access `id`, on or off.
    Right {
        id: String,
        right: AssistRight,
        on: bool,
    },
    Deny {
        id: String,
    },
    End,
    Apply {
        id: String,
    },
    Decline {
        id: String,
    },
    Undo {
        id: String,
    },
}

pub(super) async fn handle(h: &Shared, method: Method, body: Bytes) -> Response {
    let click = match method {
        Method::GET => None,
        Method::POST if body.len() > MAX_BODY => {
            return error(StatusCode::PAYLOAD_TOO_LARGE, "The request is too large.");
        }
        Method::POST => match serde_json::from_slice::<Click>(&body) {
            Ok(click) => Some(click),
            Err(_) => return error(StatusCode::BAD_REQUEST, "Unknown assistant action."),
        },
        _ => return error(StatusCode::METHOD_NOT_ALLOWED, "Use GET or POST."),
    };
    let h = h.clone();
    // Applying writes the settings file.
    match tokio::task::spawn_blocking(move || run(&h, click)).await {
        Ok(Ok(value)) => axum::Json(value).into_response(),
        Ok(Err(message)) => error(StatusCode::CONFLICT, &message),
        Err(err) => error(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    }
}

/// Whether an assistant waits for the owner's answer, and whether one has access.
pub(super) fn open(h: &Shared) -> (bool, bool) {
    active_bridge(h).map_or((false, false), |bridge| {
        (bridge.assist().waiting(), bridge.assist().has_access())
    })
}

fn run(h: &Shared, click: Option<Click>) -> Result<Value, String> {
    let Some(bridge) = active_bridge(h) else {
        return match click {
            None => Ok(json!({
                "status": true, "enabled": false, "pending": null, "grant": null,
                "activity": [], "proposals": [], "devices": [],
            })),
            Some(_) => Err("AI troubleshooting is off.".into()),
        };
    };
    // An assistant steering the mouse on this PC could click here itself.
    if matches!(
        click,
        Some(Click::Allow { .. } | Click::Right { on: true, .. } | Click::Apply { .. })
    ) {
        let now = unix_time_ms();
        let agent = bridge.hud_snapshot(now);
        // A clock set back makes an entry look new, which only refuses longer.
        let lately =
            |entry: &AgentActionEntry| now.saturating_sub(entry.timestamp_ms) < AGENT_CLICK_MS;
        if agent.active || agent.recent_actions.iter().any(lately) {
            return Err("An AI agent controls this PC, or did so a moment ago. Pause it, wait ten seconds, then decide.".into());
        }
    }
    let service = bridge.assist();
    let lasts = h
        .config
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .mcp_troubleshooting_duration();
    let gone = "This request is no longer open.";
    let answered = |open: bool| open.then_some(()).ok_or_else(|| gone.to_owned());
    // An ID from before the bridge began anew means nothing now.
    let asked = |id: &str| service.own_id(id).map(str::to_owned).ok_or(gone);
    let proposed = |id: &str| {
        let own = service.own_id(id).map(str::to_owned);
        own.ok_or_else(|| Refusal::Gone.to_string())
    };
    match click {
        None => {}
        Some(Click::Allow { id, duration }) => {
            let id = asked(&id)?;
            // Saved in another window meanwhile: never allow longer than the owner read.
            if duration != lasts.name() {
                return Err(
                    "How long access lasts was changed. Check the new time, then decide.".into(),
                );
            }
            answered(service.allow(&id, lasts))?;
        }
        Some(Click::Right { id, right, on }) => {
            answered(service.set_right(&asked(&id)?, right, on))?
        }
        Some(Click::Deny { id }) => answered(service.deny(&asked(&id)?))?,
        // Ending twice is what the owner wanted either way.
        Some(Click::End) => {
            service.end();
        }
        Some(Click::Apply { id }) => service
            .apply(&proposed(&id)?)
            .map_err(|why| why.to_string())?,
        Some(Click::Decline { id }) => service
            .decline(&proposed(&id)?)
            .map_err(|why| why.to_string())?,
        Some(Click::Undo { id }) => service
            .undo(&proposed(&id)?)
            .map_err(|why| why.to_string())?,
    }
    let mut value = service.console();
    let scope = |entry: &mut Value| {
        if let Some(id) = entry["id"].as_str().map(|id| service.console_id(id)) {
            entry["id"] = id.into();
        }
    };
    for key in ["pending", "grant"] {
        if value[key].is_object() {
            scope(&mut value[key]);
        }
    }
    let proposals = value["proposals"].as_array_mut();
    proposals.into_iter().flatten().for_each(scope);
    value["duration"] = json!(lasts.name());
    value["status"] = json!(true);
    Ok(value)
}

#[cfg(test)]
mod tests;
