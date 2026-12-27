use sha2::{Digest, Sha256};

/// Deterministic Expanded Beam+ portrait parameters derived from a Subverse Root ID.
///
/// Consumed identically by Desktop (Iced `Canvas`) and Android (Jetpack Compose `Canvas`)
/// via UniFFI so both platforms render the exact same visual hash for a given ID.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct VisualHashPortrait {
    pub bg_argb: u32,
    pub shirt_argb: u32,
    pub skin_argb: u32,
    pub hair_argb: u32,
    pub ink_argb: u32,
    pub cheek_argb: u32,
    pub head_shape: u8,
    pub hair_style: u8,
    pub eye_style: u8,
    pub mouth_style: u8,
    pub accent_style: u8,
}

struct SkinPalette {
    skin: u32,
    hair: u32,
    ink: u32,
    cheek: u32,
}

const SKIN_PALETTES: [SkinPalette; 6] = [
    SkinPalette {
        skin: 0xFFFCE5D0,
        hair: 0xFF1E293B,
        ink: 0xFF18181B,
        cheek: 0xFFF48FB1,
    },
    SkinPalette {
        skin: 0xFFF5C9A2,
        hair: 0xFF292524,
        ink: 0xFF18181B,
        cheek: 0xFFFB7185,
    },
    SkinPalette {
        skin: 0xFFE2A779,
        hair: 0xFF18181B,
        ink: 0xFF18181B,
        cheek: 0xFFE11D48,
    },
    SkinPalette {
        skin: 0xFFB5744B,
        hair: 0xFFF8FAFC,
        ink: 0xFF18181B,
        cheek: 0xFFF43F5E,
    },
    SkinPalette {
        skin: 0xFF7C4B32,
        hair: 0xFFF1F5F9,
        ink: 0xFFF8FAFC,
        cheek: 0xFFFDA4AF,
    },
    SkinPalette {
        skin: 0xFFE9EEF4,
        hair: 0xFF0F172A,
        ink: 0xFF18181B,
        cheek: 0xFF60A5FA,
    },
];

/// Converts HSL (`h_deg` in degrees, `s` and `l` in `[0.0, 1.0]`) to `0xFFRRGGBB`.
pub fn hsl_to_argb(h_deg: f32, s: f32, l: f32) -> u32 {
    let h = h_deg.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);

    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let h_prime = h / 60.0;
    let x = c * (1.0 - (h_prime.rem_euclid(2.0) - 1.0).abs());
    let m = l - c * 0.5;

    let (r1, g1, b1) = if h_prime < 1.0 {
        (c, x, 0.0)
    } else if h_prime < 2.0 {
        (x, c, 0.0)
    } else if h_prime < 3.0 {
        (0.0, c, x)
    } else if h_prime < 4.0 {
        (0.0, x, c)
    } else if h_prime < 5.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };

    let r = (((r1 + m) * 255.0).round() as i32).clamp(0, 255) as u32;
    let g = (((g1 + m) * 255.0).round() as i32).clamp(0, 255) as u32;
    let b = (((b1 + m) * 255.0).round() as i32).clamp(0, 255) as u32;
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

/// Computes the deterministic Expanded Beam+ portrait spec for any string ID.
pub fn portrait_for_id(id: &str) -> VisualHashPortrait {
    let hash = Sha256::digest(id.as_bytes());
    let bg_hue = ((hash[7] as f32) / 255.0 * 360.0).round();
    let shirt_hue = (bg_hue + 145.0).rem_euclid(360.0);
    let pal = &SKIN_PALETTES[(hash[6] as usize) % SKIN_PALETTES.len()];

    VisualHashPortrait {
        bg_argb: hsl_to_argb(bg_hue, 0.52, 0.44),
        shirt_argb: hsl_to_argb(shirt_hue, 0.62, 0.34),
        skin_argb: pal.skin,
        hair_argb: pal.hair,
        ink_argb: pal.ink,
        cheek_argb: pal.cheek,
        head_shape: hash[0] % 3,
        hair_style: hash[1] % 8,
        eye_style: hash[2] % 8,
        mouth_style: hash[3] % 6,
        accent_style: hash[4] % 4,
    }
}

/// UniFFI-exported constructor returning the deterministic Expanded Beam+ portrait for `id`.
#[uniffi::export]
pub fn visual_hash_portrait(id: String) -> VisualHashPortrait {
    portrait_for_id(&id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn luma(argb: u32) -> f32 {
        let r = ((argb >> 16) & 0xFF) as f32;
        let g = ((argb >> 8) & 0xFF) as f32;
        let b = (argb & 0xFF) as f32;
        0.299 * r + 0.587 * g + 0.114 * b
    }

    #[test]
    fn test_portrait_deterministic_and_valid_ranges() {
        let id = "sv_root_k9XmP2qR7vL4nW8yB3jT6cF1dH5zA0eN";
        let p1 = portrait_for_id(id);
        let p2 = visual_hash_portrait(id.to_string());
        assert_eq!(p1, p2);
        assert_eq!(portrait_for_id(""), portrait_for_id(""));

        for p in [p1, portrait_for_id("")] {
            assert!(p.head_shape < 3);
            assert!(p.hair_style < 8);
            assert!(p.eye_style < 8);
            assert!(p.mouth_style < 6);
            assert!(p.accent_style < 4);
            for c in [
                p.bg_argb,
                p.shirt_argb,
                p.skin_argb,
                p.hair_argb,
                p.ink_argb,
                p.cheek_argb,
            ] {
                assert_eq!(c >> 24, 0xFF);
            }
        }
    }

    #[test]
    fn test_portrait_diversity_across_100_ids() {
        let mut heads = HashSet::new();
        let mut hairs = HashSet::new();
        let mut eyes = HashSet::new();
        let mut mouths = HashSet::new();
        let mut accents = HashSet::new();
        let mut combinations = HashSet::new();

        for i in 0..100 {
            let p = portrait_for_id(&format!("sv_root_synthetic_{i}_test_key"));
            heads.insert(p.head_shape);
            hairs.insert(p.hair_style);
            eyes.insert(p.eye_style);
            mouths.insert(p.mouth_style);
            accents.insert(p.accent_style);
            combinations.insert((
                p.head_shape,
                p.hair_style,
                p.eye_style,
                p.mouth_style,
                p.accent_style,
            ));
        }

        assert_eq!(heads.len(), 3);
        assert_eq!(hairs.len(), 8);
        assert_eq!(eyes.len(), 8);
        assert_eq!(mouths.len(), 6);
        assert_eq!(accents.len(), 4);
        assert!(combinations.len() >= 90);
    }

    #[test]
    fn test_grayscale_luminance_contrast() {
        for pal in &SKIN_PALETTES {
            let skin_l = luma(pal.skin);
            let hair_l = luma(pal.hair);
            let ink_l = luma(pal.ink);
            assert!(
                (skin_l - hair_l).abs() >= 100.0,
                "Expected >=100 luma contrast between skin ({skin_l}) and hair ({hair_l})"
            );
            assert!(
                (skin_l - ink_l).abs() >= 100.0,
                "Expected >=100 luma contrast between skin ({skin_l}) and ink ({ink_l})"
            );
        }
    }
}
