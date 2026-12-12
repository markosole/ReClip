use runeshot_editor::{Opacity, Rgba, StrokeStyle};
use serde::{Deserialize, Serialize};

pub const MAX_PEN_SWATCHES: usize = 64;
pub const MAX_PEN_SWATCH_NAME_CHARS: usize = 32;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PenSwatch {
    pub name: String,
    pub color: [u8; 3],
}

impl PenSwatch {
    pub fn new(name: impl Into<String>, color: [u8; 3]) -> Self {
        let name = name.into();
        let trimmed = name.trim();
        let name = if trimmed.len() == name.len() {
            name
        } else {
            trimmed.to_owned()
        };
        Self { name, color }
    }

    fn valid(&self) -> bool {
        !self.name.is_empty()
            && self.name == self.name.trim()
            && self.name.chars().count() <= MAX_PEN_SWATCH_NAME_CHARS
            && !self.name.chars().any(char::is_control)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PenPreferences {
    pub color: [u8; 3],
    pub width: u8,
    pub opacity: u8,
    pub smoothing: u8,
    pub palette: Vec<PenSwatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sampled_color: Option<[u8; 3]>,
}

impl Default for PenPreferences {
    fn default() -> Self {
        const BLUE: [u8; 3] = [79, 168, 255];
        Self {
            color: BLUE,
            width: 3,
            opacity: 100,
            smoothing: 100,
            sampled_color: None,
            palette: [
                ("Blue", BLUE),
                ("Red", [255, 120, 102]),
                ("Amber", [243, 182, 76]),
                ("Yellow", [255, 235, 59]),
                ("Green", [74, 203, 128]),
                ("Cyan", [53, 212, 221]),
                ("Purple", [169, 129, 255]),
                ("Pink", [244, 117, 174]),
                ("White", [255, 255, 255]),
                ("Black", [0, 0, 0]),
            ]
            .into_iter()
            .map(|(name, color)| PenSwatch::new(name, color))
            .collect(),
        }
    }
}

impl PenPreferences {
    pub fn brush(&self) -> (StrokeStyle, Opacity) {
        let [r, g, b] = self.color.map(|c| f32::from(c) / 255.0);
        let color = Rgba::new(r, g, b, 1.0).expect("byte channels normalize to unit color");
        let width = f64::from(self.width.clamp(1, 64));
        let opacity = f32::from(self.opacity.clamp(1, 100)) / 100.0;
        (
            StrokeStyle::new(color, width).expect("positive width"),
            Opacity::new(opacity).expect("unit opacity"),
        )
    }

    pub(super) fn valid(&self) -> bool {
        let mut names = std::collections::HashSet::new();
        (1..=64).contains(&self.width)
            && (1..=100).contains(&self.opacity)
            && self.smoothing <= 100
            && self.palette.len() <= MAX_PEN_SWATCHES
            && self
                .palette
                .iter()
                .all(|s| s.valid() && names.insert(s.name.to_lowercase()))
    }

    /// Editing uses the original swatch as a precondition so stale windows cannot
    /// overwrite or remove a newer colour/rename.
    pub(super) fn write_swatch(&mut self, before: Option<&PenSwatch>, after: PenSwatch) -> bool {
        let after = PenSwatch::new(after.name, after.color);
        let name = after.name.to_lowercase();
        let index = before.and_then(|old| self.palette.iter().position(|s| s == old));
        if !after.valid()
            || (before.is_some() && index.is_none())
            || (index.is_none() && self.palette.len() >= MAX_PEN_SWATCHES)
            || self
                .palette
                .iter()
                .enumerate()
                .any(|(i, s)| Some(i) != index && s.name.to_lowercase() == name)
        {
            return false;
        }
        if let Some(index) = index {
            if self.palette[index] == after {
                return false;
            }
            self.palette[index] = after;
        } else {
            self.palette.push(after);
        }
        true
    }

    pub(super) fn remove_swatch(&mut self, before: &PenSwatch) -> bool {
        let Some(index) = self.palette.iter().position(|s| s == before) else {
            return false;
        };
        self.palette.remove(index);
        true
    }
}
