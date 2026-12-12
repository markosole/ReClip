use runeshot_app::{
    EXPERT_INSPECTOR_MAX, EXPERT_INSPECTOR_MIN, EditorWorkspaceMode, STANDARD_INSPECTOR_MAX,
    STANDARD_INSPECTOR_MIN,
};

pub(crate) const MIN_CLIENT_WIDTH: f32 = 800.0;
pub(crate) const MIN_CLIENT_HEIGHT: f32 = 560.0;
pub(crate) const STANDARD_BAR_HEIGHT: f32 = 54.0;
pub(crate) const EXPERT_BAR_HEIGHT: f32 = 52.0;
pub(crate) const STATUS_BAR_HEIGHT: f32 = 34.0;
pub(crate) const EXPERT_RAIL_WIDTH: f32 = 52.0;

const FULL_WIDTH_MIN: f32 = 1_280.0;
const DOCKED_WIDTH_MIN: f32 = 980.0;
const NORMAL_HEIGHT_MIN: f32 = 720.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WidthTier {
    Full,
    Compact,
    Overlay,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HeightTier {
    Normal,
    Compact,
}

/// The single responsive contract shared by Standard and Expert editor shells.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ResponsiveLayout {
    client: [f32; 2],
    pub(crate) width_tier: WidthTier,
    pub(crate) height_tier: HeightTier,
}

impl ResponsiveLayout {
    pub(crate) fn new(client: [f32; 2]) -> Self {
        let width_tier = if client[0] >= FULL_WIDTH_MIN {
            WidthTier::Full
        } else if client[0] >= DOCKED_WIDTH_MIN {
            WidthTier::Compact
        } else {
            WidthTier::Overlay
        };
        let height_tier = if client[1] >= NORMAL_HEIGHT_MIN {
            HeightTier::Normal
        } else {
            HeightTier::Compact
        };
        Self {
            client,
            width_tier,
            height_tier,
        }
    }

    pub(crate) const fn canvas_padding(self) -> f32 {
        if matches!(self.width_tier, WidthTier::Full)
            && matches!(self.height_tier, HeightTier::Normal)
        {
            16.0
        } else {
            8.0
        }
    }

    pub(crate) const fn gap(self) -> f32 {
        if matches!(self.width_tier, WidthTier::Full)
            && matches!(self.height_tier, HeightTier::Normal)
        {
            8.0
        } else {
            4.0
        }
    }

    pub(crate) const fn inspector_compact(self) -> bool {
        matches!(self.width_tier, WidthTier::Compact)
            || matches!(self.height_tier, HeightTier::Compact)
    }

    pub(crate) fn docked_inspector_width(
        self,
        mode: EditorWorkspaceMode,
        remembered: f64,
    ) -> Option<f32> {
        match self.width_tier {
            WidthTier::Overlay => None,
            WidthTier::Compact => Some(super::ui_scalar(inspector_min(mode))),
            WidthTier::Full => Some(super::ui_scalar(
                remembered.clamp(inspector_min(mode), inspector_max(mode)),
            )),
        }
    }

    pub(crate) fn drawer_width(self, mode: EditorWorkspaceMode, remembered: f64) -> f32 {
        let safe_max = (self.client[0] - 32.0).clamp(0.0, 360.0);
        super::ui_scalar(remembered.clamp(inspector_min(mode), inspector_max(mode))).min(safe_max)
    }

    pub(crate) const fn shows_adjustable_splitter(self) -> bool {
        matches!(self.width_tier, WidthTier::Full)
    }
}

pub(crate) const fn inspector_min(mode: EditorWorkspaceMode) -> f64 {
    match mode {
        EditorWorkspaceMode::Standard => STANDARD_INSPECTOR_MIN,
        EditorWorkspaceMode::Expert => EXPERT_INSPECTOR_MIN,
    }
}

pub(crate) const fn inspector_max(mode: EditorWorkspaceMode) -> f64 {
    match mode {
        EditorWorkspaceMode::Standard => STANDARD_INSPECTOR_MAX,
        EditorWorkspaceMode::Expert => EXPERT_INSPECTOR_MAX,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_breakpoints_are_exact() {
        assert_eq!(
            ResponsiveLayout::new([979.0, 720.0]).width_tier,
            WidthTier::Overlay
        );
        assert_eq!(
            ResponsiveLayout::new([980.0, 720.0]).width_tier,
            WidthTier::Compact
        );
        assert_eq!(
            ResponsiveLayout::new([1_279.0, 720.0]).width_tier,
            WidthTier::Compact
        );
        assert_eq!(
            ResponsiveLayout::new([1_280.0, 720.0]).width_tier,
            WidthTier::Full
        );
    }

    #[test]
    fn height_breakpoints_are_exact() {
        for height in [559.0, 560.0, 719.0] {
            assert_eq!(
                ResponsiveLayout::new([1_280.0, height]).height_tier,
                HeightTier::Compact
            );
        }
        assert_eq!(
            ResponsiveLayout::new([1_280.0, 720.0]).height_tier,
            HeightTier::Normal
        );
    }

    #[test]
    fn inspector_contract_preserves_remembered_widths() {
        let full = ResponsiveLayout::new([1_600.0, 900.0]);
        let compact = ResponsiveLayout::new([1_000.0, 700.0]);
        let overlay = ResponsiveLayout::new([800.0, 560.0]);

        assert_eq!(
            full.docked_inspector_width(EditorWorkspaceMode::Standard, 333.0),
            Some(333.0)
        );
        assert_eq!(
            compact.docked_inspector_width(EditorWorkspaceMode::Standard, 333.0),
            Some(248.0)
        );
        assert_eq!(
            compact.docked_inspector_width(EditorWorkspaceMode::Expert, 377.0),
            Some(264.0)
        );
        assert_eq!(
            overlay.docked_inspector_width(EditorWorkspaceMode::Expert, 377.0),
            None
        );
        assert_eq!(
            overlay.drawer_width(EditorWorkspaceMode::Expert, 377.0),
            360.0
        );
    }
}
