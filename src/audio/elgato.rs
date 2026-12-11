//! Pure Elgato Wave Link endpoint classification by friendly name.

use crate::domain::models::ChannelKind;

/// True when `friendly_name` looks like an Elgato Wave Link virtual endpoint or Wave hardware.
pub fn is_elgato_virtual(friendly_name: &str) -> bool {
    let n = friendly_name.to_ascii_lowercase();
    n.contains("wave link")
        || n.contains("elgato")
        || n.contains("microphonefx")
        || n.contains("wave mic")
        || n.contains("xlr mic")
        || n.contains("wave:3")
        || n.contains("wave:1")
        || n.contains("wave:xlr")
        || n.contains("wave pad")
        || n.contains("wave xlr")
        || n.contains("wave neo")
}

/// Suggests a mixer `ChannelKind` for an Elgato endpoint name, `None` for unrelated devices.
pub fn suggested_channel_kind(friendly_name: &str) -> Option<ChannelKind> {
    if !is_elgato_virtual(friendly_name) {
        return None;
    }
    let n = friendly_name.to_ascii_lowercase();
    // Order matters: check specific Wave Link channels before generic fallbacks.
    let kind = if n.contains("microphonefx") {
        ChannelKind::Mic
    } else if n.contains("voice") || n.contains("chat") {
        ChannelKind::VoiceChat
    } else if n.contains("game") {
        ChannelKind::Game
    } else if n.contains("music") {
        ChannelKind::Music
    } else if n.contains("browser") {
        ChannelKind::Browser
    } else if n.contains("sfx") || n.contains("sound effect") {
        ChannelKind::Sfx
    } else if n.contains("system") {
        ChannelKind::System
    } else if n.contains("aux") {
        ChannelKind::Aux
    } else if n.contains("mic") || n.contains("microphone") {
        ChannelKind::Mic
    } else if n.contains("wave link") {
        ChannelKind::Custom
    } else if n.contains("elgato wave") || n.contains("wave:") || n.contains("wave xlr") {
        ChannelKind::Mic
    } else {
        ChannelKind::Custom
    };
    Some(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_wave_link_channels() {
        assert!(is_elgato_virtual("Wave Link Game"));
        assert!(is_elgato_virtual("MicrophoneFX (Elgato Wave:3)"));
        assert!(!is_elgato_virtual("Speakers (Realtek)"));
        assert_eq!(
            suggested_channel_kind("Wave Link Game"),
            Some(ChannelKind::Game)
        );
        assert_eq!(
            suggested_channel_kind("Wave Link Music"),
            Some(ChannelKind::Music)
        );
        assert_eq!(
            suggested_channel_kind("Wave Link Voice Chat"),
            Some(ChannelKind::VoiceChat)
        );
        assert_eq!(
            suggested_channel_kind("Wave Link Browser"),
            Some(ChannelKind::Browser)
        );
        assert_eq!(
            suggested_channel_kind("Wave Link SFX"),
            Some(ChannelKind::Sfx)
        );
        assert_eq!(
            suggested_channel_kind("Wave Link System"),
            Some(ChannelKind::System)
        );
        assert_eq!(
            suggested_channel_kind("MicrophoneFX (Elgato Wave:3)"),
            Some(ChannelKind::Mic)
        );
        assert_eq!(
            suggested_channel_kind("Elgato Wave:3"),
            Some(ChannelKind::Mic)
        );
        assert_eq!(suggested_channel_kind("Speakers (Realtek)"), None);
    }
}
