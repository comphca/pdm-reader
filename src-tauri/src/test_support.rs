//! 测试用的小工具。只在跑测试时编译。

use std::path::{Path, PathBuf};

/// 测试用的临时目录，离开作用域时连里面的东西一起删掉。
/// 先声明它、再打开里面的文件，这样文件会先关掉，目录才删得掉。
pub(crate) struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub(crate) fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "pdm-reader-test-{name}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&path).expect("建临时目录");
        TempDir { path }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
