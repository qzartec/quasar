use troy_model::NodeId;

use crate::layout::{Point2, SunburstConfig, SunburstLayout};

fn canonical_f32_bits(val: f32) -> u32 {
    if val.is_nan() {
        0x7FC0_0000
    } else if val == 0.0 {
        0
    } else {
        val.to_bits()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GeometryCacheKey {
    pub tree_generation_id: u64,
    pub tree_revision: u64,
    pub root_id: NodeId,
    pub viewport_w_px: u32,
    pub viewport_h_px: u32,
    pub center_x_bits: u32,
    pub center_y_bits: u32,
    pub max_radius_bits: u32,
    pub config_hash: u64,
    pub theme_hash: u64,
    pub is_admin: bool,
    pub anim_bucket: u16,
}

impl GeometryCacheKey {
    #[must_use]
    pub const fn new(
        tree_revision: u64,
        root_id: NodeId,
        viewport_w_px: u32,
        viewport_h_px: u32,
        theme_hash: u64,
        is_admin: bool,
        anim_bucket: u16,
    ) -> Self {
        Self {
            tree_generation_id: 0,
            tree_revision,
            root_id,
            viewport_w_px,
            viewport_h_px,
            center_x_bits: 0,
            center_y_bits: 0,
            max_radius_bits: 0,
            config_hash: 0,
            theme_hash,
            is_admin,
            anim_bucket,
        }
    }

    #[must_use]
    pub fn with_geometry(
        self,
        center: Point2,
        max_radius: f32,
        config: &SunburstConfig,
        tree_generation_id: u64,
    ) -> Self {
        Self {
            tree_generation_id,
            center_x_bits: canonical_f32_bits(center.x),
            center_y_bits: canonical_f32_bits(center.y),
            max_radius_bits: canonical_f32_bits(max_radius),
            config_hash: config.config_hash(),
            ..self
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct LayoutCache {
    last_key: Option<GeometryCacheKey>,
    last_layout: Option<SunburstLayout>,
    hits: u64,
    misses: u64,
}

impl LayoutCache {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            last_key: None,
            last_layout: None,
            hits: 0,
            misses: 0,
        }
    }

    #[must_use]
    pub const fn hits(&self) -> u64 {
        self.hits
    }

    #[must_use]
    pub const fn misses(&self) -> u64 {
        self.misses
    }

    pub fn invalidate(&mut self) {
        self.last_key = None;
        self.last_layout = None;
    }

    #[must_use]
    pub const fn cached_layout(&self) -> Option<&SunburstLayout> {
        self.last_layout.as_ref()
    }

    pub fn get_or_compute(
        &mut self,
        key: GeometryCacheKey,
        compute: impl FnOnce() -> SunburstLayout,
    ) -> &SunburstLayout {
        if self.last_key == Some(key) && self.last_layout.is_some() {
            self.hits += 1;
            if let Some(ref layout) = self.last_layout {
                return layout;
            }
        }
        self.misses += 1;
        self.last_key = Some(key);
        self.last_layout.insert(compute())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_layout(root_id: NodeId, bytes: u64) -> SunburstLayout {
        SunburstLayout {
            root_id,
            center: Point2::new(100.0, 100.0),
            inner_radius: 40.0,
            outer_radius: 160.0,
            sectors: Vec::new(),
            total_bytes: bytes,
        }
    }

    fn base_key() -> GeometryCacheKey {
        GeometryCacheKey::new(1, NodeId::ROOT, 1280, 800, 0xDEAD_BEEF, false, 0)
            .with_geometry(Point2::new(640.0, 400.0), 300.0, &SunburstConfig::default(), 1)
    }

    #[test]
    fn cache_hits_on_unchanged_key_and_misses_on_change() {
        let mut cache = LayoutCache::new();
        assert!(cache.cached_layout().is_none());
        assert_eq!(cache.hits(), 0);
        assert_eq!(cache.misses(), 0);

        let key = base_key();
        let mut calls = 0;

        let l1 = cache.get_or_compute(key, || {
            calls += 1;
            dummy_layout(NodeId::ROOT, 1000)
        });
        assert_eq!(l1.total_bytes, 1000);
        assert_eq!(cache.misses(), 1);
        assert_eq!(cache.hits(), 0);
        assert_eq!(calls, 1);

        let l2 = cache.get_or_compute(key, || {
            calls += 1;
            dummy_layout(NodeId::ROOT, 9999)
        });
        assert_eq!(l2.total_bytes, 1000);
        assert_eq!(cache.hits(), 1);
        assert_eq!(cache.misses(), 1);
        assert_eq!(calls, 1);

        let resized = GeometryCacheKey {
            viewport_w_px: 1920,
            ..key
        };
        let l3 = cache.get_or_compute(resized, || {
            calls += 1;
            dummy_layout(NodeId::ROOT, 2000)
        });
        assert_eq!(l3.total_bytes, 2000);
        assert_eq!(cache.misses(), 2);
        assert_eq!(calls, 2);

        let shifted_center = key.with_geometry(
            Point2::new(640.25, 400.0),
            300.0,
            &SunburstConfig::default(),
            1,
        );
        assert_ne!(shifted_center, key);
        let _ = cache.get_or_compute(shifted_center, || {
            calls += 1;
            dummy_layout(NodeId::ROOT, 2500)
        });
        assert_eq!(cache.misses(), 3);

        let different_gen = key.with_geometry(
            Point2::new(640.0, 400.0),
            300.0,
            &SunburstConfig::default(),
            2,
        );
        assert_ne!(different_gen, key);
        let _ = cache.get_or_compute(different_gen, || {
            calls += 1;
            dummy_layout(NodeId::ROOT, 2750)
        });
        assert_eq!(cache.misses(), 4);

        let cfg2 = SunburstConfig {
            max_rings: 7,
            ..SunburstConfig::default()
        };
        let different_cfg = key.with_geometry(Point2::new(640.0, 400.0), 300.0, &cfg2, 1);
        assert_ne!(different_cfg, key);
        let _ = cache.get_or_compute(different_cfg, || {
            calls += 1;
            dummy_layout(NodeId::ROOT, 2900)
        });
        assert_eq!(cache.misses(), 5);

        cache.invalidate();
        assert!(cache.cached_layout().is_none());
        let l4 = cache.get_or_compute(resized, || {
            calls += 1;
            dummy_layout(NodeId::ROOT, 3000)
        });
        assert_eq!(l4.total_bytes, 3000);
        assert_eq!(cache.misses(), 6);
        assert_eq!(calls, 6);
    }

    #[test]
    fn canonicalizes_zero_and_nan_in_geometry_key() {
        let base = GeometryCacheKey::new(1, NodeId::ROOT, 800, 600, 1, false, 0);
        let cfg = SunburstConfig::default();
        let neg_zero = base.with_geometry(Point2::new(-0.0, 0.0), -0.0, &cfg, 1);
        let pos_zero = base.with_geometry(Point2::new(0.0, -0.0), 0.0, &cfg, 1);
        assert_eq!(neg_zero, pos_zero);

        let nan1 = base.with_geometry(Point2::new(f32::NAN, 1.0), f32::NAN, &cfg, 1);
        let nan2 = base.with_geometry(
            Point2::new(f32::from_bits(0x7FC0_0001), 1.0),
            f32::from_bits(0x7FC0_0002),
            &cfg,
            1,
        );
        assert_eq!(nan1, nan2);
    }
}
