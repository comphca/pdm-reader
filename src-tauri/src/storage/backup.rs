//! 写入前的备份（设计方案 1、5.3、5.5）。
//!
//! 每次写入可能丢数据之前（连库同步、清理“库中不存在”），先把数据文件拷一份到 `backup\`。
//! 每个项目最多留 5 份，多出来的删最旧的。
//!
//! 直接拷文件就够了：数据文件不用 WAL，同一时刻只有程序自己在写，而且写之前不会有没提交的事务。

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Local, NaiveDateTime};

use super::{PROJECT_EXT, Result, io};

/// 每个项目最多留几份
const KEEP: usize = 5;

/// 时间在文件名里的写法
const TIME_FORMAT: &str = "%Y%m%d-%H%M%S";

/// 备份目录
pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("backup")
}

/// 写入之前调一次：先拷一份，再把旧的收拾到只剩 [`KEEP`] 份。返回这次备份到了哪里。
/// 拷不下来就报错，调用方这时候什么都不要写
pub fn before_write(data_dir: &Path, project: &Path) -> Result<PathBuf> {
    let dir = dir(data_dir);
    std::fs::create_dir_all(&dir).map_err(|e| io(&dir, e))?;
    let stem = project
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("项目");

    // 名字里的时间只往后走：现存的备份里最晚的那份，这一次至少比它晚一秒。
    // 不这样定的话，同一秒里备份好几次、最旧的又刚好被清掉，新的会拿到比现存备份还早的名字，
    // 下一次清理就先删了它
    let mut time = Local::now();
    if let Some(latest) = existing(&dir, stem).iter().map(|(_, at)| *at).max() {
        time = time.max(latest + Duration::from_secs(1));
    }
    let mut target = file_name(&dir, stem, time);
    // 正常走不到这里，留一道保险
    let mut tries = 0;
    while target.exists() {
        tries += 1;
        if tries > 60 {
            return Err(io(
                &target,
                std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "同一秒里已经有一份同名的备份了",
                ),
            ));
        }
        time += Duration::from_secs(1);
        target = file_name(&dir, stem, time);
    }
    std::fs::copy(project, &target).map_err(|e| io(&target, e))?;
    prune(&dir, stem);
    Ok(target)
}

/// 文件名是“项目名-年月日-时分秒.sqlite”
fn file_name(dir: &Path, stem: &str, time: DateTime<Local>) -> PathBuf {
    dir.join(format!("{stem}-{}.{PROJECT_EXT}", time.format(TIME_FORMAT)))
}

/// 这个项目的数据文件备份有哪些（不含数据文件本身）。删除项目时一起处理
pub(crate) fn files_for(data_dir: &Path, project: &Path) -> Vec<PathBuf> {
    let stem = project
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default();
    existing(&dir(data_dir), stem)
        .into_iter()
        .map(|(path, _)| path)
        .collect()
}

/// 这个项目现存的备份，和各自名字里的时间
fn existing(dir: &Path, stem: &str) -> Vec<(PathBuf, DateTime<Local>)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter_map(|path| {
            let at = backup_time(&path, stem)?;
            Some((path, at))
        })
        .collect()
}

/// 是不是这个项目的备份，是的话取出名字里的时间。文件名是“项目名-年月日-时分秒.sqlite”
fn backup_time(path: &Path, stem: &str) -> Option<DateTime<Local>> {
    if path
        .extension()
        .is_none_or(|ext| !super::is_project_ext(&ext.to_string_lossy()))
    {
        return None;
    }
    let name = path.file_stem().and_then(|name| name.to_str())?;
    let rest = name
        .strip_prefix(stem)
        .and_then(|rest| rest.strip_prefix('-'))?;
    let naive = NaiveDateTime::parse_from_str(rest, TIME_FORMAT).ok()?;
    naive.and_local_timezone(Local).single()
}

/// 删掉多出来的旧备份。删不掉的只记一条日志，不影响这次的写入
fn prune(dir: &Path, stem: &str) {
    let mut mine = existing(dir, stem);
    mine.sort();
    let excess = mine.len().saturating_sub(KEEP);
    for (old, _) in &mine[..excess] {
        match std::fs::remove_file(old) {
            Ok(()) => tracing::info!(file = %old.display(), "删掉了一份旧备份"),
            Err(e) => tracing::warn!(file = %old.display(), "旧备份删不掉：{e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::schema;

    #[test]
    fn 每次写入前拷一份最多留五份() {
        let data_dir = crate::test_support::TempDir::new("backup");
        let project = data_dir.path().join("直销 3.8.pdmreader");
        schema::create(&project).unwrap();

        let backups: Vec<PathBuf> = (0..7)
            .map(|_| before_write(data_dir.path(), &project).unwrap())
            .collect();
        let names: Vec<String> = backups
            .iter()
            .map(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert!(names[0].starts_with("直销 3.8-"));
        assert!(names[0].ends_with(".sqlite"));
        // 名字一次比一次晚，同一秒里的几次也不重样
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(sorted, names);

        // 只留最新的 5 份：后 5 次备份的文件都还在，目录里一共也只有 5 份
        let left = list_backups(data_dir.path());
        assert_eq!(left.len(), KEEP);
        for path in &backups[2..] {
            assert!(path.exists(), "{} 应该还在", path.display());
        }
        assert!(!backups[0].exists());
        assert!(!backups[1].exists());
    }

    #[test]
    fn 各个项目的备份分开数() {
        let data_dir = crate::test_support::TempDir::new("backup-projects");
        for name in ["甲", "甲乙", "乙"] {
            let project = data_dir.path().join(format!("{name}.pdmreader"));
            schema::create(&project).unwrap();
            for _ in 0..6 {
                before_write(data_dir.path(), &project).unwrap();
            }
        }
        let left = list_backups(data_dir.path());
        assert_eq!(left.len(), 15);
        for name in ["甲-", "甲乙-", "乙-"] {
            assert_eq!(
                left.iter().filter(|file| file.starts_with(name)).count(),
                KEEP
            );
        }
        // “甲-”不会把“甲乙-”的备份当成自己的
        assert!(backup_time(Path::new("backup/甲-20261126-100000.pdmreader"), "甲").is_some());
        assert!(backup_time(Path::new("backup/甲乙-20261126-100000.pdmreader"), "甲").is_none());
        assert!(backup_time(Path::new("backup/甲.pdmreader"), "甲").is_none());
        assert!(backup_time(Path::new("backup/甲-说明.pdmreader"), "甲").is_none());
        assert!(backup_time(Path::new("backup/甲-20261126-100000.bak"), "甲").is_none());
    }

    #[test]
    fn 源文件不在就拷不成() {
        let data_dir = crate::test_support::TempDir::new("backup-missing");
        assert!(before_write(data_dir.path(), &data_dir.path().join("没有.pdmreader")).is_err());
    }

    fn list_backups(data_dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir(data_dir))
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}
