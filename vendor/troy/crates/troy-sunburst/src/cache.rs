//! Geometry cache preventing redundant sunburst layout recomputation on hover or idle frames.

use troy_model::NodeId;

use crate::layout::SunburstLayout;

/// Cache key identifying every input that affects the static sunburst wedge geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GeometryCacheKey {
    pub tree_revision: u64,
    pub root_id: NodeId,
    pub viewport_w_px: u32,
    pub viewport_h_px: u32,
    pub theme_hash: u64,
    pub is_admin: bool,
    pub anim_bucket: u16,
}

/// Single-slot layout cache tracking hits and misses.
///
/// Hover state is intentionally excluded from [`GeometryCacheKey`] so pointer movement
/// never triggers geometry rebuilds.
#[derive(Debug, Clone, Default)]
pub struct LayoutCache {
    last_key: Option<GeometryCacheKey>,
    last_layout: Option<SunburstLayout>,
    hits: u64,
    misses: u64,
}

impl LayoutCache {
    /// Creates an empty cache.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            last_key: None,
            last_layout: None,
            hits: 0,
            misses: 0,
        }
    }

    /// Number of cache hits since creation.
    #[must_use]
    pub const fn hits(&self) -> u64 {
        self.hits
    }

    /// Number of cache misses since creation.
    #[must_use]
    pub const fn misses(&self) -> u64 {
        self.misses
    }

    /// Drops the cached layout while preserving hit/miss counters.
    pub fn invalidate(&mut self) {
        self.last_key = None;
        self.last_layout = None;
    }

    /// Returns a reference to the cached layout if present.
    #[must_use]
    pub const fn cached_layout(&self) -> Option<&SunburstLayout> {
        self.last_layout.as_ref()
    }

    /// Returns the cached layout for `key`, or invokes `compute` once and stores the result.
    pub fn get_or_compute(
        &mut self,
        key: GeometryCacheKey,
        compute: impl FnOnce() -> SunburstLayout,
    ) -> &SunburstLayout {
        if self.last_key == Some(key) && self.last_layout.is_some() {
            self.hits += 1;
        } else {
            self.misses += 1;
            self.last_layout = Some(compute());
            self.last_key = Some(key);
        }
        self.last_layout.as_ref().expect("layout populated above")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Point2;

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
        GeometryCacheKey {
            tree_revision: 1,
            root_id: NodeId::ROOT,
            viewport_w_px: 1280,
            viewport_h_px: 800,
            theme_hash: 0xDEAD_BEEF,
            is_admin: false,
            anim_bucket: 0,
        }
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

        // Repeated calls (e.g. hover frames) hit the cache without recomputing.
        let l2 = cache.get_or_compute(key, || {
            calls += 1;
            dummy_layout(NodeId::ROOT, 9999)
        });
        assert_eq!(l2.total_bytes, 1000);
        assert_eq!(cache.hits(), 1);
        assert_eq!(cache.misses(), 1);
        assert_eq!(calls, 1);

        // Mutating any key field causes a miss and recompute.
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

        // Invalidate forces a recompute on the same key.
        cache.invalidate();
        assert!(cache.cached_layout().is_none());
        let l4 = cache.get_or_compute(resized, || {
            calls += 1;
            dummy_layout(NodeId::ROOT, 3000)
        });
        assert_eq!(l4.total_bytes, 3000);
        assert_eq!(cache.misses(), 3);
        assert_eq!(calls, 3);
    }
}
