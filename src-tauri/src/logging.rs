//! 日志（设计方案 3、4.1）：用 tracing 写到 `logs\app.log`，按天滚动。
//!
//! 当天的日志一直写进 `app.log`。过了一天，先把前一天的改名成 `app.2026-11-25.log`，
//! 再新开一个 `app.log`。出了问题，让用户把 `logs` 目录发过来就行。

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::NaiveDate;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::time::FormatTime;
use tracing_subscriber::fmt::writer::{MakeWriter, MakeWriterExt};

/// 写日志的文件。第一次写的时候才打开，跨天的时候换文件
pub struct DailyLog {
    dir: PathBuf,
    /// 现在写的文件是哪一天的、是哪个文件
    open: Mutex<Option<(NaiveDate, File)>>,
}

impl DailyLog {
    fn new(dir: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join("app.log");
        // 上次运行留下的 app.log 要是不是今天的，先归到它那一天的文件里去
        if let Ok(modified) = std::fs::metadata(&path).and_then(|meta| meta.modified()) {
            let modified: chrono::DateTime<chrono::Local> = modified.into();
            let date = modified.date_naive();
            if date != today() {
                let _ = std::fs::rename(&path, dir.join(archive_name(date)));
            }
        }
        Ok(DailyLog {
            dir: dir.to_path_buf(),
            open: Mutex::new(None),
        })
    }

    /// 打开今天的文件。`previous` 是之前开着的那个文件的日期，它该归档了
    fn open_today(&self, previous: Option<NaiveDate>) -> io::Result<File> {
        if let Some(previous) = previous {
            let _ = std::fs::rename(
                self.dir.join("app.log"),
                self.dir.join(archive_name(previous)),
            );
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("app.log"))
    }
}

fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

/// 前几天的日志文件名
fn archive_name(date: NaiveDate) -> String {
    format!("app.{date}.log")
}

impl Write for &DailyLog {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut open = self
            .open
            .lock()
            .map_err(|_| io::Error::other("日志文件的锁坏了"))?;
        let today = today();
        let file = match open.as_mut() {
            // 开着的还是今天的文件，接着写
            Some((date, file)) if *date == today => file,
            // 没开过，或者开的是前一天的：把前一天的归档，打开今天的
            _ => {
                let previous = open.as_ref().map(|(date, _)| *date);
                let file = self.open_today(previous)?;
                *open = Some((today, file));
                &mut open.as_mut().expect("上面刚放进去").1
            }
        };
        file.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        match self
            .open
            .lock()
            .map_err(|_| io::Error::other("日志文件的锁坏了"))?
            .as_mut()
        {
            Some((_, file)) => file.flush(),
            None => Ok(()),
        }
    }
}

impl<'a> MakeWriter<'a> for DailyLog {
    type Writer = &'a DailyLog;

    fn make_writer(&'a self) -> Self::Writer {
        self
    }
}

/// 日志每行开头的时间，用本地时间。日志库自己带的是 UTC，看着要换算
struct LocalNow;

impl FormatTime for LocalNow {
    fn format_time(&self, w: &mut Writer<'_>) -> fmt::Result {
        write!(
            w,
            "{}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f")
        )
    }
}

/// 开始记日志：写进 `dir` 里的 app.log，同时也写到标准错误（开发的时候在终端里看得到）。
/// 日志级别可以用环境变量 `RUST_LOG` 覆盖，默认 info。
/// 已经初始化过了就什么都不做，比如测试里第二次调用
pub fn init(dir: &Path) -> Result<(), io::Error> {
    let log = DailyLog::new(dir)?;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let result = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_timer(LocalNow)
        // 文件里不放颜色码
        .with_ansi(false)
        .with_writer(log.and(std::io::stderr))
        .try_init();
    result.map_err(|e| io::Error::other(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn contents(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    #[test]
    fn 写进app_log() {
        let dir = TempDir::new("log");
        let log = DailyLog::new(dir.path()).unwrap();
        writeln!(&log, "第一行").unwrap();
        (&log).flush().unwrap();
        assert_eq!(contents(&dir.path().join("app.log")), "第一行\n");
    }

    #[test]
    fn 跨天时把前一天的归档再新开一个() {
        let dir = TempDir::new("log-rotate");
        let log = DailyLog::new(dir.path()).unwrap();
        writeln!(&log, "昨天写的").unwrap();
        // 把开着的文件记成昨天开的，下一次写就该换文件了
        {
            let mut open = log.open.lock().unwrap();
            let file = OpenOptions::new()
                .append(true)
                .open(dir.path().join("app.log"))
                .unwrap();
            *open = Some((today() - chrono::Duration::days(1), file));
        }
        writeln!(&log, "今天写的").unwrap();
        (&log).flush().unwrap();
        assert_eq!(
            contents(
                &dir.path()
                    .join(archive_name(today() - chrono::Duration::days(1)))
            ),
            "昨天写的\n"
        );
        assert_eq!(contents(&dir.path().join("app.log")), "今天写的\n");
    }

    #[test]
    fn 上次留下的不是今天的日志会归档() {
        let dir = TempDir::new("log-old");
        std::fs::write(dir.path().join("app.log"), "很久以前\n").unwrap();
        // 把修改时间改成十天前
        let ten_days_ago =
            std::time::SystemTime::now() - std::time::Duration::from_secs(60 * 60 * 24 * 10);
        let file = File::options()
            .write(true)
            .open(dir.path().join("app.log"))
            .unwrap();
        file.set_modified(ten_days_ago).unwrap();
        drop(file);
        DailyLog::new(dir.path()).unwrap();
        let date: chrono::DateTime<chrono::Local> = ten_days_ago.into();
        assert_eq!(
            contents(&dir.path().join(archive_name(date.date_naive()))),
            "很久以前\n"
        );
        assert!(!dir.path().join("app.log").exists());
    }
}
