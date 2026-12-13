//! Bounded LRU local-disk `WarMonImageCache` (`512` textures / `128 MiB`, zero direct GPUI HTTP).

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

pub const IMAGE_CACHE_MAX_TEXTURES: usize = 512;
pub const IMAGE_CACHE_MAX_BYTES: usize = 128 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedTextureEntry {
    pub local_path: PathBuf,
    pub estimated_bytes: usize,
}

/// Bounded LRU tracker for decoded item icons (strictly local disk paths, never remote URLs).
#[derive(Debug)]
pub struct WarMonImageCache {
    max_textures: usize,
    max_bytes: usize,
    total_bytes: usize,
    entries: HashMap<String, CachedTextureEntry>,
    order: VecDeque<String>,
}

impl Default for WarMonImageCache {
    fn default() -> Self {
        Self::new(IMAGE_CACHE_MAX_TEXTURES, IMAGE_CACHE_MAX_BYTES)
    }
}

impl WarMonImageCache {
    pub fn new(max_textures: usize, max_bytes: usize) -> Self {
        Self {
            max_textures: max_textures.max(1),
            max_bytes: max_bytes.max(1),
            total_bytes: 0,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn get(&mut self, key: &str) -> Option<&CachedTextureEntry> {
        if self.entries.contains_key(key) {
            self.touch(key);
        }
        self.entries.get(key)
    }

    /// Insert a local disk icon path (rejecting any non-local `http://`/`https://` URI) and evict
    /// least-recently-used entries past `max_textures` or `max_bytes`.
    pub fn insert(
        &mut self,
        key: &str,
        local_path: PathBuf,
        estimated_bytes: usize,
    ) -> Vec<String> {
        let path_str = local_path.to_string_lossy();
        if path_str.starts_with("http://") || path_str.starts_with("https://") {
            return Vec::new();
        }

        if let Some(prev) = self.entries.remove(key) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.estimated_bytes);
            self.order.retain(|k| k != key);
        }

        self.entries.insert(
            key.to_owned(),
            CachedTextureEntry {
                local_path,
                estimated_bytes,
            },
        );
        self.total_bytes = self.total_bytes.saturating_add(estimated_bytes);
        self.order.push_back(key.to_owned());

        let mut evicted = Vec::new();
        while self.entries.len() > self.max_textures || self.total_bytes > self.max_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if oldest == key && self.entries.len() == 1 {
                self.order.push_back(oldest);
                break;
            }
            if let Some(removed) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.estimated_bytes);
                evicted.push(oldest);
            }
        }
        evicted
    }

    fn touch(&mut self, key: &str) {
        if let Some(pos) = self.order.iter().position(|k| k == key)
            && let Some(k) = self.order.remove(pos)
        {
            self.order.push_back(k);
        }
    }

    /// Category-typed fallback glyph badge when an item icon is still hydrating asynchronously.
    pub fn fallback_glyph(category: &str) -> &'static str {
        match category.to_ascii_lowercase().as_str() {
            "warframe" => "WF",
            "primary" | "secondary" | "melee" | "weapon" => "WP",
            "mod" => "MD",
            "relic" => "RL",
            "arcane" => "AR",
            "resource" => "RS",
            _ => "IT",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_evicts_by_texture_count_and_byte_budget_and_blocks_http() {
        let mut cache = WarMonImageCache::new(2, 100);
        assert_eq!(
            cache.insert("remote", PathBuf::from("https://example.com/a.png"), 10),
            Vec::<String>::new()
        );
        assert!(cache.is_empty());

        cache.insert("a", PathBuf::from("/tmp/a.png"), 40);
        cache.insert("b", PathBuf::from("/tmp/b.png"), 40);
        // Touch `a` so `b` becomes LRU.
        assert!(cache.get("a").is_some());

        let evicted = cache.insert("c", PathBuf::from("/tmp/c.png"), 40);
        assert_eq!(evicted, vec!["b".to_owned()]);
        assert_eq!(cache.len(), 2);
        assert!(cache.total_bytes() <= 100);
    }
}
