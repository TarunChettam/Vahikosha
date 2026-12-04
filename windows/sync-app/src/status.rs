//! Turning what the services report into three plain-language lights.
//! Kept free of Windows calls so it can be tested anywhere.

// Only the Windows build uses these outside the tests.
#![cfg_attr(not(windows), allow(dead_code))]

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Ok,
    Warn,
    Bad,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Light {
    pub level: Level,
    pub text: String,
}

impl Light {
    fn new(level: Level, text: impl Into<String>) -> Self {
        Self {
            level,
            text: text.into(),
        }
    }

    pub fn mark(&self) -> &'static str {
        match self.level {
            Level::Ok => "\u{2714}",   // check mark
            Level::Warn => "\u{26A0}", // warning sign
            Level::Bad => "\u{2716}",  // heavy x
        }
    }
}

/// "just now", "5 min ago", "3 h ago", "2 days ago".
pub fn ago(then_ms: i64, now_ms: i64) -> String {
    let mins = (now_ms - then_ms).max(0) / 60_000;
    match mins {
        0 => "just now".into(),
        1..=59 => format!("{mins} min ago"),
        60..=2879 => format!("{} h ago", mins / 60),
        _ => format!("{} days ago", mins / 1440),
    }
}

/// Tally sync, from the connector's status.json (None = the connector did not answer).
pub fn tally_sync(status: Option<&Value>, now_ms: i64) -> Light {
    let Some(s) = status else {
        return Light::new(
            Level::Bad,
            "Tally sync is not running. Restart the PC, or run the Vahikosha setup again.",
        );
    };
    let links = s["links"].as_array().cloned().unwrap_or_default();
    if links.is_empty() {
        return Light::new(
            Level::Warn,
            "Tally sync: not linked yet. Open Tally Sync settings to link.",
        );
    }
    if let Some(bad) = links.iter().find(|l| {
        matches!(
            l["state"].as_str(),
            Some("offline") | Some("error") | Some("unlinked")
        )
    }) {
        let name = bad["workspace_name"].as_str().unwrap_or("Vahikosha");
        let what = match bad["state"].as_str() {
            Some("offline") => "cannot reach Vahikosha (check the internet)".to_string(),
            Some("unlinked") => "unlinked in Vahikosha; link this PC again".to_string(),
            _ => bad["last_error"]
                .as_str()
                .unwrap_or("there is a problem")
                .to_string(),
        };
        return Light::new(Level::Bad, format!("Tally sync ({name}): {what}"));
    }
    if s["tally"]["reachable"].as_bool() != Some(true) {
        return Light::new(
            Level::Warn,
            "Tally sync: Tally is closed. Open Tally on this PC.",
        );
    }
    if links.iter().any(|l| l["company"].is_null()) {
        return Light::new(
            Level::Warn,
            "Tally sync: choose the Tally company in Vahikosha (Tally page).",
        );
    }
    let last = links
        .iter()
        .filter_map(|l| l["last_sync_at"].as_i64())
        .max();
    let busy = links
        .iter()
        .any(|l| matches!(l["state"].as_str(), Some("syncing") | Some("pushing")));
    match (busy, last) {
        (true, _) => Light::new(Level::Ok, "Tally sync: syncing now"),
        (false, Some(t)) => Light::new(
            Level::Ok,
            format!("Tally sync: working, last sync {}", ago(t, now_ms)),
        ),
        (false, None) => Light::new(Level::Ok, "Tally sync: linked, first sync coming"),
    }
}

/// The server on this PC (None = not installed here, so no light).
pub fn server(installed: bool, answers: bool) -> Option<Light> {
    installed.then(|| {
        if answers {
            Light::new(Level::Ok, "Server: running")
        } else {
            Light::new(
                Level::Bad,
                "Server: not answering. Restart the PC if it stays like this.",
            )
        }
    })
}

/// The internet link (Cloudflare tunnel) on this PC (None = not installed here).
/// `public_answers`: the Vahikosha address answered from the internet (None = not checked yet).
pub fn internet_link(
    installed: bool,
    running: bool,
    public_answers: Option<bool>,
) -> Option<Light> {
    if !installed {
        return None;
    }
    Some(match (running, public_answers) {
        (false, _) => Light::new(Level::Bad, "Internet link: stopped. Restart the PC."),
        (true, Some(true)) => Light::new(Level::Ok, "Internet link: connected"),
        (true, Some(false)) => Light::new(
            Level::Warn,
            "Internet link: running, but the address does not answer yet",
        ),
        (true, None) => Light::new(Level::Ok, "Internet link: running"),
    })
}

/// The worst of the lights decides the icon colour.
pub fn overall(lights: &[Light]) -> Level {
    lights.iter().map(|l| l.level).max().unwrap_or(Level::Ok)
}

/// The text shown when the mouse rests on the icon (Windows allows about 127 characters).
pub fn tooltip(lights: &[Light]) -> String {
    let t = match overall(lights) {
        Level::Ok => "Vahikosha Sync: all working".to_string(),
        _ => {
            let worst = lights
                .iter()
                .max_by_key(|l| l.level)
                .map(|l| l.text.clone())
                .unwrap_or_default();
            format!("Vahikosha Sync: {worst}")
        }
    };
    t.chars().take(120).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn connector_states_read_plainly() {
        assert_eq!(tally_sync(None, NOW).level, Level::Bad);
        let unlinked = json!({ "links": [], "tally": { "reachable": true } });
        assert_eq!(tally_sync(Some(&unlinked), NOW).level, Level::Warn);
        let working = json!({ "tally": { "reachable": true }, "links": [
            { "workspace_name": "Chittam", "state": "idle", "company": "Chittam 2026", "last_sync_at": NOW - 5 * 60_000 }
        ]});
        let l = tally_sync(Some(&working), NOW);
        assert_eq!(l.level, Level::Ok);
        assert!(l.text.contains("5 min ago"), "{}", l.text);
        let closed = json!({ "tally": { "reachable": false }, "links": [
            { "workspace_name": "Chittam", "state": "idle", "company": "C" }
        ]});
        assert!(
            tally_sync(Some(&closed), NOW)
                .text
                .contains("Tally is closed")
        );
        let offline = json!({ "tally": { "reachable": true }, "links": [
            { "workspace_name": "Chittam", "state": "offline", "company": "C" }
        ]});
        assert_eq!(tally_sync(Some(&offline), NOW).level, Level::Bad);
        let no_company = json!({ "tally": { "reachable": true }, "links": [
            { "workspace_name": "Chittam", "state": "idle", "company": null }
        ]});
        assert!(
            tally_sync(Some(&no_company), NOW)
                .text
                .contains("choose the Tally company")
        );
    }

    #[test]
    fn host_lights_only_when_installed() {
        assert!(server(false, false).is_none());
        assert_eq!(server(true, true).unwrap().level, Level::Ok);
        assert!(internet_link(false, true, Some(true)).is_none());
        assert_eq!(internet_link(true, false, None).unwrap().level, Level::Bad);
        assert_eq!(
            internet_link(true, true, Some(false)).unwrap().level,
            Level::Warn
        );
    }

    #[test]
    fn worst_light_wins() {
        let a = server(true, true).unwrap();
        let b = internet_link(true, true, Some(false)).unwrap();
        assert_eq!(overall(&[a.clone(), b.clone()]), Level::Warn);
        assert!(tooltip(&[a.clone(), b]).contains("does not answer"));
        assert_eq!(tooltip(&[a]), "Vahikosha Sync: all working");
        assert_eq!(ago(NOW - 3 * 3_600_000, NOW), "3 h ago");
    }
}
