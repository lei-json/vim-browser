use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PermissionKind {
    Notifications,
    Geolocation,
    Media,
    Clipboard,
    DeviceInfo,
    PointerLock,
    JavaScript,
}

impl PermissionKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            PermissionKind::Notifications => "notifications",
            PermissionKind::Geolocation => "geolocation",
            PermissionKind::Media => "media",
            PermissionKind::Clipboard => "clipboard",
            PermissionKind::DeviceInfo => "device-info",
            PermissionKind::PointerLock => "pointer-lock",
            PermissionKind::JavaScript => "javascript",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let normalized = raw.trim().to_ascii_lowercase().replace('_', "-");
        match normalized.as_str() {
            "notifications" | "notification" | "notify" => Some(Self::Notifications),
            "geolocation" | "geo" | "location" => Some(Self::Geolocation),
            "media" | "mic" | "microphone" | "camera" | "usermedia" | "user-media" => {
                Some(Self::Media)
            }
            "clipboard" => Some(Self::Clipboard),
            "device-info" | "deviceinfo" => Some(Self::DeviceInfo),
            "pointer-lock" | "pointerlock" => Some(Self::PointerLock),
            "javascript" | "js" => Some(Self::JavaScript),
            _ => None,
        }
    }
}

impl fmt::Display for PermissionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_and_parses_aliases() {
        let all = [
            PermissionKind::Notifications,
            PermissionKind::Geolocation,
            PermissionKind::Media,
            PermissionKind::Clipboard,
            PermissionKind::DeviceInfo,
            PermissionKind::PointerLock,
            PermissionKind::JavaScript,
        ];
        for kind in all {
            assert_eq!(PermissionKind::parse(kind.as_str()), Some(kind));
            assert_eq!(PermissionKind::parse(&kind.to_string()), Some(kind));
        }

        assert_eq!(
            PermissionKind::parse("notification"),
            Some(PermissionKind::Notifications)
        );
        assert_eq!(
            PermissionKind::parse("GEO"),
            Some(PermissionKind::Geolocation)
        );
        assert_eq!(PermissionKind::parse("mic"), Some(PermissionKind::Media));
        assert_eq!(PermissionKind::parse("camera"), Some(PermissionKind::Media));
        assert_eq!(
            PermissionKind::parse("usermedia"),
            Some(PermissionKind::Media)
        );
        assert_eq!(
            PermissionKind::parse("device_info"),
            Some(PermissionKind::DeviceInfo)
        );
        assert_eq!(
            PermissionKind::parse("pointer_lock"),
            Some(PermissionKind::PointerLock)
        );
        assert_eq!(PermissionKind::parse("unknown"), None);
    }
}
