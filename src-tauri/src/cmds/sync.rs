//! 连库同步的命令（设计方案 5.3）。只在 Windows 上有，Mac 第一版不连库。
//!
//! - [`connect_source`]：用户点了“连接”才连。确认能登录，列出这个库里所有的用户（库）和各自的表数，
//!   用来勾同步范围。连上了才把数据源和密码存下来
//! - [`start_sync`]：马上返回，活儿在后台干。进度用事件报给界面，做完再用一个事件报结果
//! - [`cancel_sync`]：让后台那个同步停下来。停下来以后什么都不写
//!
//! 同一时间只允许一个同步在进行。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use super::AppState;
use crate::db::{self, Endpoint};
use crate::dictionary::{DbError, Dictionary, SchemaCount, Step};
use crate::secrets::SecretStore;
use crate::storage::project::{self, Project};
use crate::storage::schema;
use crate::storage::settings::{self, Source};
use crate::sync::{self, CompareItem, Interrupted, Progress, SourceInfo};

/// 进度事件的名字
const EVENT_PROGRESS: &str = "sync-progress";
/// 做完了的事件的名字
const EVENT_FINISHED: &str = "sync-finished";
/// 进度报得再密也没有意义，隔这么久报一次
const PROGRESS_EVERY: Duration = Duration::from_millis(120);

/// 连上之后带回来的东西
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connected {
    /// 存下来的数据源。新数据源这时候才有 ID
    pub source: Source,
    /// 库的版本号
    pub version: String,
    /// 实际登录进去的账号
    pub user: String,
    /// 这个库里所有的用户（Oracle）或库（MySQL）
    pub schemas: Vec<SchemaCount>,
    /// 表数是不是都数出来了。库太大、等不及时是 false，这时每个的表数都是 0
    pub counts_complete: bool,
}

/// 同步做完了报给界面的结果
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finished {
    pub project_id: String,
    pub ok: bool,
    /// 是用户自己取消的
    pub cancelled: bool,
    /// 做成了才有
    pub summary: Option<sync::Summary>,
    /// 没做成的原因，一句话
    pub message: String,
}

fn endpoint(source: &Source) -> Endpoint {
    Endpoint {
        host: source.host.clone(),
        port: source.port,
        service: source.service.clone(),
        user: source.user.clone(),
    }
}

/// 是不是开发用的假库。假库只在调试版里有，所以发布版里永远是 false。
/// 类型名写死成字面量，是因为 fakedb 模块在发布版里不存在，引用不到
fn is_fake(source: &Source) -> bool {
    cfg!(debug_assertions) && source.kind == "fake"
}

/// 这次用哪个密码：界面上填了就用填的，没填就用钥匙串里原来存的。假库不要密码
fn resolve_password(
    secrets: &dyn SecretStore,
    source: &Source,
    typed: Option<&str>,
) -> Result<String, String> {
    match typed.filter(|typed| !typed.trim().is_empty()) {
        Some(typed) => Ok(typed.to_string()),
        None => match secrets.get(&source.id)? {
            Some(stored) => Ok(stored),
            None if is_fake(source) => Ok(String::new()),
            None => Err("这个数据源还没有存密码。把密码填上再点“连接”".to_string()),
        },
    }
}

/// 真的去连一个库：确认能登录，读出同步范围
fn connect_real(source: &Source, secret: &str) -> Result<(db::ServerInfo, db::SchemaList), String> {
    let endpoint = endpoint(source);
    match source.kind.as_str() {
        "mysql" => Ok((
            db::mysql::server_info(&endpoint, secret).map_err(|e| e.to_string())?,
            db::mysql::list_schemas(&endpoint, secret).map_err(|e| e.to_string())?,
        )),
        _ => Ok((
            db::oracle::server_info(&endpoint, secret).map_err(|e| e.to_string())?,
            db::oracle::list_schemas(&endpoint, secret).map_err(|e| e.to_string())?,
        )),
    }
}

/// 连一下：确认能登录，并列出这个库里所有的用户（库）和各自的表数（设计方案 5.3 的“同步范围不用手填”）。
/// 只有用户点了“连接”才会调到它。连上了才把数据源记进 settings.json、密码存进系统钥匙串
#[tauri::command]
pub async fn connect_source(
    state: State<'_, AppState>,
    source: Source,
    password: Option<String>,
) -> Result<Connected, String> {
    let path = state.settings_path.clone();
    let secrets = state.secrets.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let creating = source.id.trim().is_empty();
        let mut source = source.checked()?;
        if creating {
            source.id = Source::new_id();
        }
        let typed = password.filter(|typed| !typed.trim().is_empty());
        let secret = resolve_password(secrets.as_ref(), &source, typed.as_deref())?;

        let started = Instant::now();
        // 调试版里的假库不连任何数据库
        #[cfg(debug_assertions)]
        let (info, schemas) = if is_fake(&source) {
            (
                db::ServerInfo {
                    version: "假库（调试版，不连数据库）".to_string(),
                    user: "FAKE".to_string(),
                },
                db::SchemaList {
                    schemas: crate::fakedb::schemas(),
                    counts_complete: true,
                },
            )
        } else {
            connect_real(&source, &secret)?
        };
        #[cfg(not(debug_assertions))]
        let (info, schemas) = connect_real(&source, &secret)?;

        // 先记数据源，再存密码。反过来做的话，密码存好了数据源却没记上，钥匙串里会留下一条没人用的
        settings::update(&path, |settings| settings.upsert_source(source.clone()))
            .map_err(|e| e.to_string())?;
        if let Some(typed) = &typed {
            secrets.set(&source.id, typed)?;
        }
        tracing::info!(
            source = %source.name,
            host = %source.host,
            service = %source.service,
            user = %info.user,
            version = %info.version,
            schemas = schemas.schemas.len(),
            counts_complete = schemas.counts_complete,
            elapsed = ?started.elapsed(),
            "连上了数据库，读出了同步范围"
        );
        Ok(Connected {
            source,
            version: info.version,
            user: info.user,
            schemas: schemas.schemas,
            counts_complete: schemas.counts_complete,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 数各个用户（Oracle）或库（MySQL）各有几张表，用来在同步范围里显示。
///
/// 和“连接”分开：Oracle 的库大的时候，这一步要把整个库的对象表扫一遍，冷的库实测要三分钟。
/// 所以连接先回来，表数等这个命令数完再补到界面上。界面不等它，用户已经可以先勾。
/// 密码从系统钥匙串里取
#[tauri::command]
pub async fn count_tables(
    state: State<'_, AppState>,
    source_id: String,
) -> Result<Vec<SchemaCount>, String> {
    let settings = settings::load(&state.settings_path).map_err(|e| e.to_string())?;
    let source = settings
        .sources
        .into_iter()
        .find(|source| source.id == source_id)
        .ok_or_else(|| "找不到这个数据源，可能已经被删了。重新选一个".to_string())?;
    let secrets = state.secrets.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let secret = resolve_password(secrets.as_ref(), &source, None)?;
        let endpoint = endpoint(&source);
        let started = Instant::now();
        let counted = match source.kind.as_str() {
            "mysql" => db::mysql::count_tables(&endpoint, &secret).map_err(|e| e.to_string())?,
            _ => db::oracle::count_tables(&endpoint, &secret).map_err(|e| e.to_string())?,
        };
        tracing::info!(
            source = %source.name,
            secs = started.elapsed().as_secs_f32(),
            "数完了各个用户的表数"
        );
        Ok(counted)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 开始同步。马上就返回，活儿在后台干：
/// 进度用事件 `sync-progress` 报（内容是 [`Progress`]），做完用 `sync-finished` 报（内容是 [`Finished`]）。
/// `source` 要是已经存下来的数据源；密码从系统钥匙串里取
#[tauri::command]
pub async fn start_sync(
    app: AppHandle,
    state: State<'_, AppState>,
    source_id: String,
    // 同步到已有的项目。新建项目时不给
    project_id: Option<String>,
    // 新建一个项目再同步进去，这是它的名字。不读 pdm，表结构全从库里来
    new_project: Option<String>,
    schemas: Vec<String>,
) -> Result<(), String> {
    // 参数先查一遍，不对的直接告诉界面，不开后台的活儿
    if schemas.is_empty() {
        return Err("至少勾一个同步范围".into());
    }
    let settings = settings::load(&state.settings_path).map_err(|e| e.to_string())?;
    let source = settings
        .sources
        .into_iter()
        .find(|source| source.id == source_id)
        .ok_or_else(|| "找不到这个数据源，可能已经被删了。重新选一个".to_string())?;
    let compare = sync::parse_compare(&settings.compare);
    let existing = project_id.filter(|id| !id.trim().is_empty());
    let found = match &existing {
        Some(id) => Some(state.library().get(id).map_err(|e| e.to_string())?.clone()),
        None => {
            // 新项目的名字先让建项目的代码查一遍，不对的话这时就报
            project::check_name(new_project.as_deref().unwrap_or_default())
                .map_err(|e| e.to_string())?;
            None
        }
    };
    // 登记完了才开后台的活儿，不然两个同时来的请求都能过
    let cancel = state.begin_sync()?;
    // 同步到一个还没建的项目：先建一个空的，等同步把结构写进去
    let (project, created) = match found {
        Some(project) => (project, false),
        None => {
            match project::create_empty(&state.data_dir, new_project.as_deref().unwrap_or_default())
            {
                Ok(project) => (project, true),
                Err(e) => {
                    state.end_sync();
                    return Err(e.to_string());
                }
            }
        }
    };

    let secrets = state.secrets.clone();
    let data_dir = state.data_dir.clone();
    let settings_path = state.settings_path.clone();
    tracing::info!(
        project = %project.name,
        created,
        source = %source.name,
        schemas = ?schemas,
        "开始连库同步"
    );
    let project_name = project.name.clone();
    let project_path = project.path.clone();
    let project_id = project.id.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // 后台线程要是中途出了事，靠它在退出的时候把“正在同步”清掉，不然以后再也同步不了
        let _running = Running(&app);
        let source_id = source.id.clone();
        let scope = schemas.join(", ");
        let result = run_job(
            &app,
            &cancel,
            Job {
                source,
                project,
                schemas,
                compare,
            },
            secrets.as_ref(),
            &data_dir,
        );
        if result.is_ok() {
            // 记住这次的同步范围，下次连这个数据源时先替用户勾上
            let _ = settings::update(&settings_path, |settings| {
                if let Some(old) = settings.sources.iter_mut().find(|old| old.id == source_id) {
                    old.schema = scope.clone();
                }
            });
        }
        if let Err(e) = &result {
            tracing::warn!(project = %project_name, "连库同步没有做成：{e}");
        }
        let mut finished = finished(&project_id, result);
        // 这次顺手新建的项目没同步成功：把它删掉，项目清单里不留一个空壳
        if created && !finished.ok {
            match std::fs::remove_file(&project_path) {
                Ok(()) => {
                    tracing::info!(project = %project_name, "同步没成功，刚新建的空项目已经删掉")
                }
                Err(e) => tracing::warn!(file = %project_path, "刚新建的空项目删不掉：{e}"),
            }
            finished.project_id.clear();
        }
        let _ = app.emit(EVENT_FINISHED, &finished);
    });
    Ok(())
}

/// 取消正在进行的同步。没有同步在进行时返回 false
#[tauri::command]
pub fn cancel_sync(state: State<'_, AppState>) -> bool {
    state.cancel_sync()
}

/// 退出的时候把“正在同步”清掉
struct Running<'a>(&'a AppHandle);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.state::<AppState>().end_sync();
    }
}

/// 一次同步要做的事
struct Job {
    source: Source,
    project: Project,
    schemas: Vec<String>,
    compare: Vec<CompareItem>,
}

/// 从读库到写入的全过程
fn run_job(
    app: &AppHandle,
    cancel: &AtomicBool,
    job: Job,
    secrets: &dyn SecretStore,
    data_dir: &Path,
) -> std::result::Result<sync::Summary, Interrupted> {
    let missing = || {
        Interrupted::Db(DbError::Connect(
            "这个数据源没有存密码。点“连接”，把密码填上再试".into(),
        ))
    };
    let secret = secrets
        .get(&job.source.id)
        .map_err(|e| Interrupted::Db(DbError::Connect(e)))?
        // 假库不要密码
        .or_else(|| is_fake(&job.source).then(String::new))
        .ok_or_else(missing)?;
    let mut reader = DbReader {
        source: &job.source,
        password: &secret,
        schemas: &job.schemas,
    };
    let mut throttle = Throttle::default();
    let mut on_progress = |progress: Progress| {
        for due in throttle.due(progress, Instant::now()) {
            let _ = app.emit(EVENT_PROGRESS, due);
        }
    };
    let path = PathBuf::from(&job.project.path);
    let mut conn = schema::open(&path, true).map_err(|e| Interrupted::Sync(e.into()))?;
    let info = SourceInfo {
        id: job.source.id.clone(),
        name: job.source.name.clone(),
        kind: job.source.kind.clone(),
        server: job.source.service.clone(),
    };
    sync::run(
        &mut reader,
        &|| cancel.load(Ordering::Relaxed),
        sync::READ_TIMEOUT,
        &mut on_progress,
        |dictionary| {
            sync::apply(
                &mut conn,
                &path,
                data_dir,
                dictionary,
                &info,
                &job.schemas,
                &job.compare,
            )
        },
    )
}

/// 结果变成报给界面的样子
fn finished(project_id: &str, result: std::result::Result<sync::Summary, Interrupted>) -> Finished {
    match result {
        Ok(summary) => Finished {
            project_id: project_id.to_string(),
            ok: true,
            cancelled: false,
            summary: Some(summary),
            message: String::new(),
        },
        Err(Interrupted::Cancelled) => Finished {
            project_id: project_id.to_string(),
            ok: false,
            cancelled: true,
            summary: None,
            message: Interrupted::Cancelled.to_string(),
        },
        Err(e) => Finished {
            project_id: project_id.to_string(),
            ok: false,
            cancelled: false,
            summary: None,
            message: e.to_string(),
        },
    }
}

/// 真正去读库的办法，交给 [`sync::run`] 用。按数据源的种类选驱动
struct DbReader<'a> {
    source: &'a Source,
    password: &'a str,
    schemas: &'a [String],
}

impl sync::Reader for DbReader<'_> {
    fn read(
        &mut self,
        progress: &mut dyn FnMut(Step, usize) -> bool,
    ) -> std::result::Result<Dictionary, DbError> {
        // 调试版里的假库不连数据库
        #[cfg(debug_assertions)]
        if is_fake(self.source) {
            return crate::fakedb::FakeReader {
                schemas: self.schemas.to_vec(),
            }
            .read(progress);
        }
        let endpoint = endpoint(self.source);
        match self.source.kind.as_str() {
            "mysql" => db::mysql::read_dictionary(&endpoint, self.password, self.schemas, progress),
            _ => db::oracle::read_dictionary(&endpoint, self.password, self.schemas, progress),
        }
    }
}

/// 进度报得太密没有意义：隔一会儿报一次。每一步的开始和最后的写入一定报，
/// 每一步的最后一行也一定报，不然界面上那一步完成的行数会少几个
#[derive(Default)]
struct Throttle {
    last: Option<Instant>,
    /// 攒着还没报的那一行
    pending: Option<Progress>,
}

/// 读数的进度是哪一步的。连接和写入不是
fn step_of(progress: &Progress) -> Option<Step> {
    match progress {
        Progress::Reading { step, .. } => Some(*step),
        _ => None,
    }
}

impl Throttle {
    /// 现在该往外报的，按先后排好
    fn due(&mut self, progress: Progress, now: Instant) -> Vec<Progress> {
        let always = matches!(
            progress,
            Progress::Connecting | Progress::Writing | Progress::Reading { rows: 0, .. }
        );
        let too_soon = self
            .last
            .is_some_and(|last| now.duration_since(last) < PROGRESS_EVERY);
        // 攒下的那一行要是已经不是这一步的（或者现在到了写入），说明它那一步读完了，先把它报出去
        let mut out: Vec<Progress> = self
            .pending
            .take()
            .filter(|waiting| step_of(waiting) != step_of(&progress))
            .into_iter()
            .collect();
        if always || !too_soon {
            self.last = Some(now);
            out.push(progress);
        } else {
            self.pending = Some(progress);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemoryStore;

    fn source() -> Source {
        Source {
            id: "src-1".into(),
            name: "测试库".into(),
            kind: "oracle".into(),
            host: "192.0.2.10".into(),
            port: 1521,
            service: "ORCL".into(),
            schema: String::new(),
            user: "DEMO_RO".into(),
        }
    }

    #[test]
    fn 密码填了就用填的_没填用钥匙串里的() {
        let store = MemoryStore::default();
        let source = source();
        assert!(
            resolve_password(&store, &source, None)
                .unwrap_err()
                .contains("还没有存密码")
        );
        store.set("src-1", "原来存的").unwrap();
        assert_eq!(resolve_password(&store, &source, None).unwrap(), "原来存的");
        assert_eq!(
            resolve_password(&store, &source, Some("  ")).unwrap(),
            "原来存的"
        );
        assert_eq!(
            resolve_password(&store, &source, Some("新填的")).unwrap(),
            "新填的"
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn 假库不要密码_调试版里才认() {
        let store = MemoryStore::default();
        let mut fake = source();
        fake.kind = "fake".into();
        assert!(is_fake(&fake));
        assert!(fake.clone().checked().is_ok());
        assert_eq!(resolve_password(&store, &fake, None).unwrap(), "");
        // 别的类型没有密码还是不行
        assert!(!is_fake(&source()));
    }

    #[test]
    fn 结果变成报给界面的样子() {
        let shrunk = finished(
            "p1",
            Err(Interrupted::Sync(sync::SyncError::Empty {
                scope: "TC".into(),
            })),
        );
        assert!(!shrunk.ok && !shrunk.cancelled && shrunk.summary.is_none());
        assert!(shrunk.message.contains("一张表都没读到"));

        let cancelled = finished("p1", Err(Interrupted::Cancelled));
        assert!(cancelled.cancelled && !cancelled.ok);
        assert!(cancelled.message.contains("已取消"));
    }

    #[test]
    fn 进度隔一会儿报一次() {
        let start = Instant::now();
        let mut throttle = Throttle::default();
        let reading = |step: Step, rows: usize| Progress::Reading { step, rows };
        let ms = Duration::from_millis;
        // 第一个一定报
        assert_eq!(
            throttle.due(reading(Step::Tables, 1), start),
            [reading(Step::Tables, 1)]
        );
        // 紧跟着的不报，先攒着
        assert!(
            throttle
                .due(reading(Step::Tables, 2), start + ms(50))
                .is_empty()
        );
        // 隔够了再报
        assert_eq!(
            throttle.due(reading(Step::Tables, 3), start + ms(150)),
            [reading(Step::Tables, 3)]
        );
        // 一步的开始和最后的写入不管隔多久都报
        assert_eq!(
            throttle.due(reading(Step::Columns, 0), start + ms(160)),
            [reading(Step::Columns, 0)]
        );
        assert!(
            throttle
                .due(reading(Step::Columns, 7), start + ms(170))
                .is_empty()
        );
        assert_eq!(
            throttle.due(Progress::Writing, start + ms(180)),
            [reading(Step::Columns, 7), Progress::Writing]
        );
    }

    #[test]
    fn 换步骤时把上一步的最后一行补报出去() {
        let start = Instant::now();
        let mut throttle = Throttle::default();
        let reading = |step: Step, rows: usize| Progress::Reading { step, rows };
        let ms = Duration::from_millis;
        // 读表读到最后几行，报得太密被攒下了两行，留下的是最后那行
        throttle.due(reading(Step::Tables, 198), start);
        throttle.due(reading(Step::Tables, 199), start + ms(10));
        assert_eq!(throttle.due(reading(Step::Tables, 200), start + ms(20)), []);
        // 下一步开始了：先把读表的第 200 行报出去，再报下一步的开始
        assert_eq!(
            throttle.due(reading(Step::Columns, 0), start + ms(30)),
            [reading(Step::Tables, 200), reading(Step::Columns, 0)]
        );
        // 攒下的那行就是这一步的，不重复报
        throttle.due(reading(Step::Columns, 5), start + ms(40));
        assert_eq!(throttle.due(reading(Step::Columns, 9), start + ms(50)), []);
    }
}
