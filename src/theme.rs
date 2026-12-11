use gpui::{FontWeight, Rgba, Styled};

use crate::{
    assets::{ICON_LANTERN, ICON_SNOWFLAKE},
    config::{Theme, ThemePreset},
};

/// 为当前 GPUI 版本补齐常用字重语义，保持 UI 声明式代码易读。
pub(crate) trait FontWeightExt: Styled + Sized {
    fn font_medium(self) -> Self {
        self.font_weight(FontWeight::MEDIUM)
    }

    fn font_semibold(self) -> Self {
        self.font_weight(FontWeight::SEMIBOLD)
    }
}

impl<T: Styled> FontWeightExt for T {}

/// 编译期 RGB 十六进制转 GPUI `Rgba`，让所有主题规格表均可静态常量化。
const fn hex(value: u32) -> Rgba {
    let [_, r, g, b] = value.to_be_bytes();
    Rgba {
        r: (r as f32) / 255.0,
        g: (g as f32) / 255.0,
        b: (b as f32) / 255.0,
        a: 1.0,
    }
}

/// 界面完整语义色板；每套主题均须同时提供浅色与深色两份配色。
#[derive(Clone, Copy)]
pub(crate) struct Palette {
    pub(crate) background: Rgba,
    pub(crate) surface: Rgba,
    pub(crate) surface_alt: Rgba,
    pub(crate) border: Rgba,
    pub(crate) text: Rgba,
    pub(crate) muted: Rgba,
    pub(crate) accent: Rgba,
    pub(crate) accent_soft: Rgba,
    pub(crate) success: Rgba,
    pub(crate) success_soft: Rgba,
    /// 侧边栏 `new` 更新提示徽章配色；独立于 `accent`，避免红系主题下撞色。
    pub(crate) badge_bg: Rgba,
    pub(crate) badge_hover: Rgba,
    pub(crate) badge_text: Rgba,
    /// 主题装饰点缀色（品牌图标、侧栏静态纹理等）。
    pub(crate) decor: Rgba,
}

/// 侧边栏留白区可选的静态几何背景点缀；不启动定时器或动画帧，保持零后台开销。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SidebarPattern {
    None,
    /// 极淡的静态六角雪花星芒点缀。
    Snowflakes,
    /// 极淡的静态中式宫灯、菱形窗格与金星点缀。
    ChineseLattice,
}

/// 主题可选的轻量静态装饰声明；渲染层仅消费此结构，不写针对具体主题名的分支。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ThemeDecor {
    /// 品牌区（标题栏、侧边栏、托盘悬浮卡片）旁展示的可选单色 SVG 图标路径。
    pub(crate) brand_icon: Option<&'static str>,
    /// 侧边栏中段留白区可选的静态背景纹理。
    pub(crate) sidebar_pattern: SidebarPattern,
}

impl ThemeDecor {
    pub(crate) const NONE: Self = Self {
        brand_icon: None,
        sidebar_pattern: SidebarPattern::None,
    };
}

/// 单个主题预设的统一规格声明；新增主题只需扩展 `ThemePreset` 并在注册表追加一条声明。
#[derive(Clone, Copy)]
pub(crate) struct ThemeSpec {
    pub(crate) preset: ThemePreset,
    /// 稳定标识片段，用于生成设置项 GPUI 元素 ID。
    pub(crate) id: &'static str,
    /// 国际化文案键（对应 `locales/*.yml`），用于设置页展示主题名称。
    pub(crate) label_key: &'static str,
    /// 浅色模式配色。
    pub(crate) light: Palette,
    /// 深色模式配色。
    pub(crate) dark: Palette,
    /// 主题可选静态视觉装饰。
    pub(crate) decor: ThemeDecor,
}

/// 默认原生主题。
const DEFAULT_THEME: ThemeSpec = ThemeSpec {
    preset: ThemePreset::Default,
    id: "default",
    label_key: "theme.default",
    light: Palette {
        background: hex(0xf4f6f8),
        surface: hex(0xffffff),
        surface_alt: hex(0xf8fafc),
        border: hex(0xe2e7ec),
        text: hex(0x17202b),
        muted: hex(0x687587),
        accent: hex(0x3468df),
        accent_soft: hex(0xeaf0ff),
        success: hex(0x16845c),
        success_soft: hex(0xe3f5ed),
        badge_bg: hex(0xdc2626),
        badge_hover: hex(0xb91c1c),
        badge_text: hex(0xffffff),
        decor: hex(0x3468df),
    },
    dark: Palette {
        background: hex(0x15191e),
        surface: hex(0x1c222a),
        surface_alt: hex(0x242c36),
        border: hex(0x343e4a),
        text: hex(0xf2f5f7),
        muted: hex(0x9aa7b5),
        accent: hex(0x7ea5ff),
        accent_soft: hex(0x26385d),
        success: hex(0x5ace9f),
        success_soft: hex(0x204438),
        badge_bg: hex(0xdc2626),
        badge_hover: hex(0xb91c1c),
        badge_text: hex(0xffffff),
        decor: hex(0x7ea5ff),
    },
    decor: ThemeDecor::NONE,
};

/// 圣诞主题：浅色为「暖雪」奶油冬松系，深色为「夜杉」平安夜松林系。
const CHRISTMAS_THEME: ThemeSpec = ThemeSpec {
    preset: ThemePreset::Christmas,
    id: "christmas",
    label_key: "theme.christmas",
    light: Palette {
        background: hex(0xf7f4ee),
        surface: hex(0xfffdf9),
        surface_alt: hex(0xf1ece2),
        border: hex(0xe5ddd0),
        text: hex(0x1e2520),
        muted: hex(0x666d65),
        accent: hex(0xc4363b),
        accent_soft: hex(0xfceaea),
        success: hex(0x1e6f4e),
        success_soft: hex(0xe4f2eb),
        badge_bg: hex(0xb58424),
        badge_hover: hex(0x9b6f1b),
        badge_text: hex(0xfffdf9),
        decor: hex(0xc89b3c),
    },
    dark: Palette {
        background: hex(0x111815),
        surface: hex(0x18221e),
        surface_alt: hex(0x202d27),
        border: hex(0x2e3e37),
        text: hex(0xf4f1ea),
        muted: hex(0x97a89f),
        accent: hex(0xe25b5b),
        accent_soft: hex(0x3b2023),
        success: hex(0x52c18e),
        success_soft: hex(0x1b3b2e),
        badge_bg: hex(0xd9ae52),
        badge_hover: hex(0xc59a3f),
        badge_text: hex(0x141b17),
        decor: hex(0xd9ae52),
    },
    decor: ThemeDecor {
        brand_icon: Some(ICON_SNOWFLAKE),
        sidebar_pattern: SidebarPattern::Snowflakes,
    },
};

/// 新春主题：浅色为「宣纸朱砂」暖杏中国红，深色为「宫灯绛夜」朱漆鎏金系。
const SPRING_THEME: ThemeSpec = ThemeSpec {
    preset: ThemePreset::Spring,
    id: "spring",
    label_key: "theme.spring",
    light: Palette {
        background: hex(0xfbf3ec),
        surface: hex(0xfffbf6),
        surface_alt: hex(0xf6e7da),
        border: hex(0xebcfb8),
        text: hex(0x2b1814),
        muted: hex(0x7c5c52),
        accent: hex(0xc9242b),
        accent_soft: hex(0xfde5e2),
        success: hex(0x1b7a58),
        success_soft: hex(0xe3f3ec),
        badge_bg: hex(0xb87812),
        badge_hover: hex(0x9d640d),
        badge_text: hex(0xfffbf6),
        decor: hex(0xc88a1e),
    },
    dark: Palette {
        background: hex(0x1a1010),
        surface: hex(0x241616),
        surface_alt: hex(0x2f1d1c),
        border: hex(0x4b2e2b),
        text: hex(0xfaf0e6),
        muted: hex(0xb8988e),
        accent: hex(0xf0544f),
        accent_soft: hex(0x471e1f),
        success: hex(0x4ac796),
        success_soft: hex(0x1b3c2f),
        badge_bg: hex(0xe5af3e),
        badge_hover: hex(0xcf9a2c),
        badge_text: hex(0x1e120c),
        decor: hex(0xe5af3e),
    },
    decor: ThemeDecor {
        brand_icon: Some(ICON_LANTERN),
        sidebar_pattern: SidebarPattern::ChineseLattice,
    },
};

/// 全部内置主题注册表，按设置页展示顺序排列。
pub(crate) const THEME_SPECS: &[ThemeSpec] = &[DEFAULT_THEME, CHRISTMAS_THEME, SPRING_THEME];

impl ThemeSpec {
    pub(crate) const fn all() -> &'static [Self] {
        THEME_SPECS
    }

    pub(crate) const fn of(preset: ThemePreset) -> &'static Self {
        match preset {
            ThemePreset::Default => &DEFAULT_THEME,
            ThemePreset::Christmas => &CHRISTMAS_THEME,
            ThemePreset::Spring => &SPRING_THEME,
        }
    }

    pub(crate) const fn palette(&self, mode: Theme) -> Palette {
        match mode {
            Theme::Light => self.light,
            Theme::Dark => self.dark,
        }
    }
}

impl Palette {
    pub(crate) const fn for_theme(preset: ThemePreset, mode: Theme) -> Self {
        ThemeSpec::of(preset).palette(mode)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use gpui::AssetSource;
    use rust_i18n::t;

    use super::*;
    use crate::assets::Assets;

    #[test]
    fn every_registered_theme_has_distinct_ids_palettes_and_translations() {
        let assets = Assets::new();
        let mut seen_ids = HashSet::new();
        assert!(ThemeSpec::all().len() >= 2);

        for locale in ["zh-CN", "en-US"] {
            assert_ne!(
                t!("settings.theme_preset", locale = locale),
                "settings.theme_preset"
            );
            assert_ne!(
                t!("settings.theme_preset_detail", locale = locale),
                "settings.theme_preset_detail"
            );
        }

        for spec in ThemeSpec::all() {
            assert!(
                seen_ids.insert(spec.id),
                "主题注册表存在重复 id：{}",
                spec.id
            );
            assert_eq!(ThemeSpec::of(spec.preset).id, spec.id);
            assert_ne!(
                spec.palette(Theme::Light).background,
                spec.palette(Theme::Dark).background,
                "主题 {} 的浅色与深色背景不能相同",
                spec.id
            );
            for locale in ["zh-CN", "en-US"] {
                let translated = t!(spec.label_key, locale = locale);
                assert!(
                    !translated.is_empty() && translated != spec.label_key,
                    "主题 {} 缺少 {locale} 翻译：{}",
                    spec.id,
                    spec.label_key
                );
            }
            if let Some(icon_path) = spec.decor.brand_icon {
                let bytes = assets
                    .load(icon_path)
                    .expect("加载主题图标不应报错")
                    .expect("主题图标资源必须已内嵌到 Assets");
                assert!(!bytes.is_empty());
            }
        }
    }
}
