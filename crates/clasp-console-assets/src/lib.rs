//! The built web UI of the CLASP Console. See the crate README.

include!(concat!(env!("OUT_DIR"), "/files.rs"));

/// One embedded file.
#[derive(Clone, Copy, Debug)]
pub struct Asset {
    /// Its path under the UI root, such as `assets/index-3f2a.js`.
    pub path: &'static str,
    pub bytes: &'static [u8],
    pub content_type: &'static str,
}

impl Asset {
    /// Whether the file name carries a content hash, so it can be cached
    /// for good: everything Vite writes under `assets/`.
    pub fn immutable(&self) -> bool {
        self.path.starts_with("assets/")
    }
}

/// The file at `path` (no leading `/`), if the UI has one.
pub fn get(path: &str) -> Option<Asset> {
    FILES
        .iter()
        .find(|(p, _, _)| *p == path)
        .map(|&(path, bytes, content_type)| Asset {
            path,
            bytes,
            content_type,
        })
}

/// The page every client-side route is served.
pub fn index() -> Option<Asset> {
    get("index.html")
}

/// Every embedded file.
pub fn all() -> impl Iterator<Item = Asset> {
    FILES.iter().map(|&(path, bytes, content_type)| Asset {
        path,
        bytes,
        content_type,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_index_is_embedded_and_paths_have_no_leading_slash() {
        let index = super::index().expect("dist/index.html is embedded");
        assert!(index.content_type.starts_with("text/html"));
        assert!(super::all().all(|a| !a.path.starts_with('/')));
        assert!(super::get("missing.txt").is_none());
    }
}
