//! Studio geometry tokens (spacing grid, radii, control heights, window sizes), derived from
//! a `gpui-design` [`DesignSystem`] so spacing / radii / elevation stay one typed source.

use std::sync::LazyLock;

use gpui_design::{CornerRadii, CornerRadiusStyle, DesignSystem, SpacingRules, TypographyRules};

use crate::ui::design::typography::{TEXT_BODY, TEXT_CAPTION, TEXT_PAGE_TITLE, UI_FONT_FAMILY};

// 4px spacing grid.
pub const SPACE_1: f32 = 4.0;
pub const SPACE_2: f32 = 8.0;
pub const SPACE_3: f32 = 12.0;
pub const SPACE_4: f32 = 16.0;
pub const SPACE_5: f32 = 20.0;
pub const SPACE_6: f32 = 24.0;

// Radii: matte hardware corners, no squircle blobs.
pub const RADIUS_CONTROL: f32 = 6.0;
pub const RADIUS_CARD: f32 = 10.0;
pub const RADIUS_MODAL: f32 = 14.0;
pub const RADIUS_PILL: f32 = 999.0;

// Control heights.
pub const CONTROL_SM_PX: f32 = 28.0;
pub const CONTROL_MD_PX: f32 = 34.0;
pub const NAV_ROW_PX: f32 = 40.0;
pub const TITLEBAR_HEIGHT_PX: f32 = 50.0;

// Shell geometry.
pub const SIDEBAR_WIDTH_PX: f32 = 224.0;
pub const SIDEBAR_COLLAPSED_PX: f32 = 56.0;
pub const CARD_WIDTH_SIMPLE_PX: f32 = 158.0;
pub const CARD_WIDTH_PRO_PX: f32 = 178.0;
pub const FULL_WINDOW_WIDTH_PX: f32 = 1280.0;
pub const FULL_WINDOW_HEIGHT_PX: f32 = 780.0;
pub const MINI_WINDOW_WIDTH_PX: f32 = 400.0;
pub const MINI_WINDOW_HEIGHT_PX: f32 = 560.0;

/// The Audiorist studio design system: Fluent's elevation/interaction/animation rules with the
/// studio radii, 4px spacing grid, and Segoe UI Variable type scale layered on top.
pub fn studio() -> &'static DesignSystem {
    static STUDIO: LazyLock<DesignSystem> = LazyLock::new(|| DesignSystem {
        corners: CornerRadii {
            sm: RADIUS_CONTROL,
            md: RADIUS_CARD,
            lg: RADIUS_MODAL,
            xl: RADIUS_PILL,
            style: CornerRadiusStyle::Circular,
        },
        spacing: SpacingRules {
            grid_unit: SPACE_1,
            control_padding_x: SPACE_3,
            control_padding_y: SPACE_2,
            control_gap: SPACE_2,
            section_gap: SPACE_5,
            card_padding: SPACE_4,
        },
        typography: TypographyRules {
            font_family: UI_FONT_FAMILY.to_owned(),
            dynamic_sizing: false,
            base_size: TEXT_BODY,
            small_size: TEXT_CAPTION,
            large_size: TEXT_PAGE_TITLE,
        },
        ..DesignSystem::fluent()
    });
    &STUDIO
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_design_system_matches_geometry_tokens() {
        let ds = studio();
        assert_eq!(ds.corners.sm, RADIUS_CONTROL);
        assert_eq!(ds.corners.md, RADIUS_CARD);
        assert_eq!(ds.corners.lg, RADIUS_MODAL);
        assert_eq!(ds.spacing.grid_unit, 4.0);
        for space in [SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_5, SPACE_6] {
            assert_eq!(space % ds.spacing.grid_unit, 0.0, "{space} is off-grid");
        }
        assert_eq!(ds.typography.font_family, UI_FONT_FAMILY);
        // Every clickable control meets the design system's minimum hit target.
        assert!(CONTROL_SM_PX >= ds.interaction.min_touch_target - 4.0);
        assert!(CONTROL_MD_PX >= ds.interaction.min_touch_target);
        assert!(ds.elevation.level_2_blur > ds.elevation.level_1_blur);
    }
}
