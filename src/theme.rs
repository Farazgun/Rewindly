pub fn hex(value: &str) -> Option<[u8; 3]> {
    let value = value.trim();
    let s = value.strip_prefix('#').unwrap_or(value);
    if s.len() != 6 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some([
        u8::from_str_radix(&s[0..2], 16).ok()?,
        u8::from_str_radix(&s[2..4], 16).ok()?,
        u8::from_str_radix(&s[4..6], 16).ok()?,
    ])
}
pub const GRADIENTS: [(&str, &str, &str, &str, f32); 6] = [
    ("Midnight", "#101827", "#263B55", "#E6EDF7", 135.),
    ("Forest", "#10251F", "#285344", "#E1F4E8", 45.),
    ("Ocean", "#091F30", "#18586B", "#DEF5FA", 90.),
    ("Ember", "#271715", "#663C2B", "#FFE9D5", 135.),
    ("Graphite", "#121212", "#383D44", "#F3F4F6", 0.),
    ("Dawn", "#F4E5D6", "#B6D1DB", "#202B38", 45.),
];
pub fn apply_gradient(cfg: &mut crate::config::Config, notice: bool, index: usize) {
    let (_, first, second, text, angle) = GRADIENTS[index];
    if notice {
        cfg.notice_first = first.into();
        cfg.notice_second = second.into();
        cfg.notice_text = text.into();
        cfg.notice_angle = angle;
        cfg.notice_gradient = true;
    } else {
        cfg.background_first = first.into();
        cfg.background_second = second.into();
        cfg.client_text = text.into();
        cfg.background_angle = angle;
        cfg.background_gradient = true;
    }
}
pub fn background(colors: [[u8; 3]; 2], angle: f32, x: f32, y: f32, enabled: bool) -> [u8; 3] {
    if !enabled {
        return colors[0];
    }
    let (sin, cos) = angle.to_radians().sin_cos();
    let t = (((x - 0.5) * sin + (y - 0.5) * cos) / (cos.abs() + sin.abs()) + 0.5).clamp(0., 1.);
    std::array::from_fn(|i| {
        (f32::from(colors[0][i]) * (1. - t) + f32::from(colors[1][i]) * t).round() as u8
    })
}
pub const PRESETS: [(&str, &str); 6] = [
    ("#1E1E2E", "#89B4FA"),
    ("#202035", "#B4BEFE"),
    ("#271E32", "#CBA6F7"),
    ("#30202D", "#F5C2E7"),
    ("#1D2B26", "#A6E3A1"),
    ("#1A292D", "#94E2D5"),
];
#[derive(Clone, Copy)]
pub struct Notice {
    pub colors: [[u8; 3]; 2],
    pub text: [u8; 3],
    pub angle: f32,
    pub gradient: bool,
}
impl Default for Notice {
    fn default() -> Self {
        Self {
            colors: [[28, 28, 28], [50, 50, 72]],
            text: [255, 255, 255],
            angle: 0.,
            gradient: false,
        }
    }
}
impl Notice {
    pub fn from_config(cfg: &crate::config::Config) -> Self {
        Self {
            colors: [
                hex(&cfg.notice_first).unwrap_or([28, 28, 28]),
                hex(&cfg.notice_second).unwrap_or([50, 50, 72]),
            ],
            text: hex(&cfg.notice_text).unwrap_or([255, 255, 255]),
            angle: if cfg.notice_angle.is_finite() {
                cfg.notice_angle
            } else {
                0.
            },
            gradient: cfg.notice_gradient,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bare_hex_and_gradient_presets_are_valid_and_independent() {
        assert_eq!(hex(" FF00ff "), Some([255, 0, 255]));
        assert_eq!(hex("#FF00FF"), Some([255, 0, 255]));
        assert_eq!(hex("FF00"), None);
        assert_eq!(hex("GG0000"), None);
        for index in 0..GRADIENTS.len() {
            let mut cfg = crate::config::Config::default();
            let notice = cfg.notice_first.clone();
            apply_gradient(&mut cfg, false, index);
            assert_eq!(cfg.notice_first, notice);
            assert!(cfg.background_gradient);
            for value in [
                &cfg.background_first,
                &cfg.background_second,
                &cfg.client_text,
            ] {
                assert!(hex(value).is_some());
            }
            let client = cfg.background_first.clone();
            apply_gradient(&mut cfg, true, index);
            assert_eq!(cfg.background_first, client);
            assert!(cfg.notice_gradient);
            assert!(hex(&cfg.notice_text).is_some());
        }
    }
    #[test]
    fn client_and_notice_styles_are_independent() {
        let cfg = crate::config::Config {
            background_first: "#FF0000".into(),
            background_second: "#00FF00".into(),
            client_text: "#ABCDEF".into(),
            notice_first: "#0000FF".into(),
            notice_second: "#112233".into(),
            notice_text: "#FFFFFF".into(),
            notice_gradient: true,
            notice_angle: 90.,
            ..Default::default()
        };
        let restored: crate::config::Config =
            serde_json::from_slice(&serde_json::to_vec(&cfg).unwrap()).unwrap();
        let n = Notice::from_config(&restored);
        assert_eq!(n.colors, [[0, 0, 255], [17, 34, 51]]);
        assert_eq!(n.text, [255, 255, 255]);
        assert!(n.gradient);
        assert_eq!(n.angle, 90.);
        assert_eq!(restored.client_text, "#ABCDEF");
    }
    #[test]
    fn colors_and_angle_survive_config_roundtrip() {
        let cfg = crate::config::Config {
            background_first: "#123456".into(),
            background_second: "#FEDCBA".into(),
            background_angle: 37.,
            background_gradient: true,
            ..Default::default()
        };
        let restored: crate::config::Config =
            serde_json::from_slice(&serde_json::to_vec(&cfg).unwrap()).unwrap();
        assert_eq!(hex(&restored.background_first), Some([18, 52, 86]));
        assert_eq!(restored.background_second, "#FEDCBA");
        assert_eq!(restored.background_angle, 37.);
        assert!(restored.background_gradient);
    }
    #[test]
    fn gradient_endpoints_and_hex_are_valid() {
        assert_eq!(hex("#FF0080"), Some([255, 0, 128]));
        assert_eq!(hex("#１２３"), None);
        let c = [[0, 0, 0], [255, 255, 255]];
        assert_eq!(background(c, 0., 0., 0., true), c[0]);
        assert_eq!(background(c, 0., 0., 1., true), c[1]);
        assert_eq!(background(c, 90., 1., 0., true), c[1]);
    }
}
