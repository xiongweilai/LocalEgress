//! K — one-shot takeover requests and persisted intent (service side, pure file IO).

use std::fs;
use std::path::Path;

use le_core::fsx::atomic_write;
pub use le_core::takeover::transition;
use le_core::takeover::TakeoverIntent;
use le_core::AppPaths;

/// Consume `data\takeover-request.json` exactly once: a read always deletes the file, even when invalid.
pub fn take_request(path: &Path) -> Option<TakeoverIntent> {
    if !path.exists() {
        return None;
    }
    let text = fs::read_to_string(path).unwrap_or_default();
    let _ = fs::remove_file(path);
    let intent = TakeoverIntent::from_json(&text).unwrap_or_default();
    match intent.word() {
        "takeover" | "release" => Some(intent),
        _ => None,
    }
}

/// K5: read the persisted intent on boot. A missing or unreadable file means "release" (standby).
pub fn load_intent(paths: &AppPaths) -> Option<TakeoverIntent> {
    let text = fs::read_to_string(paths.takeover_intent_file()).ok()?;
    let intent = TakeoverIntent::from_json(&text).ok()?;
    match intent.word() {
        "takeover" | "release" => Some(intent),
        _ => None,
    }
}

pub fn save_intent(paths: &AppPaths, word: &str, by: &str, stamp: &str) {
    let body = serde_json::json!({
        "intent": word,
        "requestedAt": stamp,
        "requestedBy": by,
    });
    if let Ok(text) = serde_json::to_string_pretty(&body) {
        let _ = atomic_write(&paths.takeover_intent_file(), text.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_consumed_once_and_unknown_words_are_dropped() {
        let dir = std::env::temp_dir().join(format!("le-takeover-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("takeover-request.json");
        fs::write(&path, r#"{"intent":"takeover","requestedBy":"gui"}"#).unwrap();
        let first = take_request(&path).expect("takeover");
        assert_eq!(first.word(), "takeover");
        assert!(!path.exists(), "consumed once and removed");
        assert!(take_request(&path).is_none());

        fs::write(&path, r#"{"intent":"force"}"#).unwrap();
        assert!(take_request(&path).is_none());
        assert!(!path.exists(), "an invalid request is also removed");
        fs::remove_dir_all(&dir).ok();
    }

}
