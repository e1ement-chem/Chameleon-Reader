//! Run the bundled, versioned So Novel code through stdin/stdout. No listener,
//! port discovery, shell, external JDK, user configuration or search history.
use super::*;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, Command, Stdio},
    sync::{Mutex, Weak, atomic::AtomicUsize},
    time::{Duration, Instant},
};
use windows_sys::Win32::System::{JobObjects::*, Threading::CREATE_NO_WINDOW};

#[derive(Clone)]
pub(super) struct Engine {
    pub(super) job_folder: Arc<Mutex<Weak<Work>>>,
    pub(super) root: PathBuf,
    pub(super) data: PathBuf,
    #[cfg(test)]
    pub(super) fixture: Option<PathBuf>,
}

fn bind(child: &Child) -> Result<OwnedHandle> {
    // Closing the last job handle on app exit also closes an in-flight request.
    unsafe {
        let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        ensure!(!h.is_null(), "无法创建书源任务");
        let guard = OwnedHandle::from_raw_handle(h);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        ensure!(
            SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of_val(&info) as u32
            ) != 0
                && AssignProcessToJobObject(h, child.as_raw_handle()) != 0,
            "无法管理书源任务"
        );
        Ok(guard)
    }
}

pub(super) struct Work {
    path: PathBuf,
    parent: PathBuf,
}
impl Work {
    fn new(data: &Path) -> Result<Self> {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let parent = data.join("jobs");
        fs::create_dir_all(&parent)?;
        let path = parent.join(format!(
            "sn-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path)?;
        Ok(Self { path, parent })
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        if let (Ok(dir), Ok(parent)) = (self.path.canonicalize(), self.parent.canonicalize())
            && dir.parent() == Some(parent.as_path())
            && dir.file_name() == self.path.file_name()
            && self
                .path
                .symlink_metadata()
                .is_ok_and(|s| s.is_dir() && !s.is_symlink())
        {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

impl Engine {
    pub(super) fn installed() -> Self {
        let exe = std::env::current_exe().unwrap_or_default();
        let project = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut root = exe.with_file_name("SoNovel");
        if !root.is_dir() && exe.starts_with(project.join("target")) {
            root = project.join("SoNovel");
        }
        #[cfg(test)]
        if let Some(test) = std::env::var_os("CHAMELEON_SO_TEST_RUNTIME") {
            root = PathBuf::from(test);
        }
        Self {
            job_folder: Default::default(),
            root,
            data: super::super::config_path().with_file_name("books"),
            #[cfg(test)]
            fixture: None,
        }
    }

    fn folder(&self, base: &Path, data: &Path) -> Result<Arc<Work>> {
        let mut job = self.job_folder.lock().unwrap();
        if let Some(work) = job.upgrade() {
            return Ok(work);
        }
        let work = Arc::new(Work::new(data).context("无法创建下载缓存")?);
        fs::create_dir(work.path.join("rules"))?;
        for name in ["config.ini", "rules/main.json"] {
            fs::copy(base.join(name), work.path.join(name))
                .context("书源组件不完整，请完整解压变色龙")?;
        }
        *job = Arc::downgrade(&work);
        Ok(work)
    }
    fn connect(&self, stop: &AtomicBool) -> Result<Worker> {
        let root = &self.root;
        #[cfg(test)]
        let (base, data, is_test) = match self.fixture.as_ref() {
            Some(dir) => (dir, dir, true),
            None => (root, &self.data, false),
        };
        #[cfg(not(test))]
        let (base, data, is_test) = (root, &self.data, false);
        let work = self.folder(base, data)?;
        let cwd = &work.path;
        let mut cmd = Command::new(root.join("runtime/bin/java.exe"));
        cmd.current_dir(cwd)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for key in [
            "JAVA_TOOL_OPTIONS",
            "_JAVA_OPTIONS",
            "JDK_JAVA_OPTIONS",
            "CLASSPATH",
        ] {
            cmd.env_remove(key);
        }
        cmd.args([
            "-Dfile.encoding=UTF-8",
            "-Djava.awt.headless=true",
            "-Dstdout.encoding=UTF-8",
            "-Xms12m",
            "-Xmx192m",
            "-XX:+UseSerialGC",
            "-XX:ActiveProcessorCount=2",
        ]);
        let mut config = std::ffi::OsString::from("-Dconfig.file=");
        config.push(cwd.join("config.ini"));
        cmd.arg(config);
        if is_test {
            cmd.arg("-Dchameleon.fixture=true");
        }
        ensure!(
            !root.as_os_str().to_string_lossy().contains(';'),
            "请将软件解压到不含分号的路径"
        );
        let mut cp = root.join("bridge/classes").into_os_string();
        cp.push(";");
        cp.push(root.join("app.jar"));
        cmd.arg("-cp").arg(cp).arg("Bridge");
        ensure!(!stop.load(Ordering::Acquire), "已停止");
        let mut child = cmd
            .spawn()
            .context("无法启动内置 So Novel，请完整解压软件包")?;
        let _guard = bind(&child).inspect_err(|_| {
            let _ = child.kill();
            let _ = child.wait();
        })?;
        let stdin = child.stdin.take().unwrap();
        let stream = child.stdout.take().unwrap();
        let (send, recv) = mpsc::sync_channel(32);
        thread::Builder::new()
            .name("so-novel-events".into())
            .spawn(move || {
                let mut r = BufReader::new(stream);
                let mut line = Vec::new();
                loop {
                    line.clear();
                    const CAP: u64 = 4 * 1024 * 1024;
                    match r.by_ref().take(CAP + 1).read_until(b'\n', &mut line) {
                        Err(_) | Ok(0) => break,
                        Ok(n) if n as u64 > CAP => {
                            let _ = send.send(Err("响应过长"));
                            break;
                        }
                        Ok(_) => {}
                    }
                    if let Some(body) = line.strip_prefix(b"@SONOVEL@") {
                        let decoded = serde_json::from_slice::<Packet>(body)
                            .map_err(|_| "书源响应格式不正确");
                        if send.send(decoded).is_err() {
                            break;
                        }
                    }
                }
            })?;
        Ok(Worker {
            child,
            stdin,
            recv,
            _guard,
            work,
            data: data.clone(),
        })
    }
}

// A single user-visible command at a time, with an independent queue for
// directory lookups. Both processes reuse the same session-only directory.
struct Worker {
    child: Child,
    stdin: std::process::ChildStdin,
    recv: Receiver<Result<Packet, &'static str>>,
    _guard: OwnedHandle,
    work: Arc<Work>,
    data: PathBuf,
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Worker {
    fn send(&mut self, cmd: &CommandJob) -> Result<Finished> {
        let req = &cmd.request;
        let cwd = &self.work.path;
        if req.op == Op::Download {
            for file in ["book.txt", "book.part", "missing.json", "missing.part"] {
                let path = cwd.join(file);
                if path.is_file() {
                    fs::remove_file(path)?;
                }
            }
        }
        serde_json::to_writer(&mut self.stdin, req)?;
        self.stdin.write_all(b"\n")?;
        self.stdin.flush()?;
        let outcome = collect(req, &cmd.updates, &cmd.stop, &self.recv)?;
        ensure!(!cmd.stop.load(Ordering::Acquire), "已取消");
        match outcome {
            Outcome::Error(why) => Ok(Finished::ServerError(why)),
            Outcome::Success(page, toc, count, failed) => match req.op {
                Op::Saving => unreachable!(),
                Op::Toc => Ok(Finished::Toc(toc)),
                Op::Search | Op::Metadata => Ok(Finished::Results),
                Op::Preview => Ok(Finished::Page(page.context("该章节暂时无法试读")?)),
                Op::Download => {
                    let dest = req.destination.as_ref().context("缺少下载位置")?;
                    if failed > 0 {
                        let pending = book_merge::stage(
                            cwd,
                            &self.data,
                            &req.filename,
                            count,
                            &dest.title,
                            &dest.author,
                        )?
                        .context("缺少待补章节清单")?;
                        return Ok(Finished::Review(pending));
                    }
                    ensure!(
                        !cwd.join("missing.json").exists(),
                        "下载结果和缺章清单不匹配"
                    );
                    Ok(Finished::Download(book_merge::publish(
                        cwd,
                        &dest.folder,
                        &req.filename,
                    )?))
                }
            },
        }
    }
}
enum Outcome {
    Success(Option<Preview>, Vec<String>, usize, usize),
    Error(String),
}
struct CommandJob {
    request: Request,
    updates: Sender<Update>,
    stop: Arc<AtomicBool>,
    ctx: egui::Context,
}
pub(super) struct Queue {
    send: Option<Sender<CommandJob>>,
    join: Option<thread::JoinHandle<()>>,
}
impl Queue {
    pub(super) fn start(engine: Engine, idle_seconds: u64) -> Result<Self> {
        let (send, recv) = mpsc::channel::<CommandJob>();
        let join = thread::Builder::new()
            .name("so-novel".into())
            .spawn(move || {
                let mut worker: Option<Worker> = None;
                loop {
                    let cmd = match recv.recv_timeout(Duration::from_secs(idle_seconds)) {
                        Ok(x) => x,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            worker = None;
                            continue;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    if cmd.stop.load(Ordering::Acquire) {
                        continue;
                    }
                    let reply = (|| {
                        if worker
                            .as_mut()
                            .is_none_or(|w| !matches!(w.child.try_wait(), Ok(None)))
                        {
                            worker = Some(engine.connect(&cmd.stop)?);
                        }
                        worker.as_mut().unwrap().send(&cmd)
                    })();
                    if reply.is_err() {
                        worker = None;
                    }
                    let _ = cmd.updates.send(Update::Complete(reply));
                    cmd.ctx.request_repaint();
                }
            })?;
        Ok(Self {
            send: Some(send),
            join: Some(join),
        })
    }
    pub(super) fn task(&self, request: Request, ctx: &egui::Context) -> Result<Task> {
        let op = request.op;
        let stop = Arc::new(AtomicBool::new(false));
        let (updates, receiver) = mpsc::channel();
        self.send
            .as_ref()
            .unwrap()
            .send(CommandJob {
                request,
                updates,
                stop: stop.clone(),
                ctx: ctx.clone(),
            })
            .map_err(|_| anyhow::anyhow!("书源任务已结束"))?;
        ctx.request_repaint();
        Ok(Task { op, receiver, stop })
    }
}
impl Drop for Queue {
    fn drop(&mut self) {
        self.send.take();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn collect(
    req: &Request,
    tx: &Sender<Update>,
    stop: &AtomicBool,
    events: &Receiver<Result<Packet, &'static str>>,
) -> Result<Outcome> {
    let mut preview = None;
    let mut toc = vec![];
    let mut toc_len = 0;
    let mut written = 0;
    let mut failed = 0;
    let mut progress = (0usize, 0usize);
    let mut activity = Instant::now();
    loop {
        ensure!(!stop.load(Ordering::Acquire), "已停止");
        ensure!(
            activity.elapsed() < Duration::from_secs(85),
            "书源长时间没有响应，请稍后重试"
        );
        let packet = match events.recv_timeout(Duration::from_millis(30)) {
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => anyhow::bail!("书源服务意外退出，请确认解压完整"),
            Ok(v) => v.map_err(anyhow::Error::msg)?,
        };
        activity = Instant::now();
        match packet {
            Packet::Book(hit) if req.op == Op::Search => {
                if hit.source_id > 0 && !hit.title.trim().is_empty() && !hit.url.is_empty() {
                    tx.send(Update::Item(hit))
                        .map_err(|_| anyhow::anyhow!("已取消"))?;
                }
            }
            Packet::Preview(page) if req.op == Op::Preview => {
                ensure!(
                    page.total > page.chapter
                        && page.chapter == req.chapter
                        && !page.text.trim().is_empty(),
                    "章节内容不完整"
                );
                preview = Some(page);
            }
            Packet::Metadata(info) if req.op == Op::Metadata => {
                let _ = tx.send(Update::Info(info));
            }
            Packet::Toc {
                start,
                total,
                titles,
            } if req.op == Op::Toc => {
                ensure!(
                    total > 0
                        && total <= 50000
                        && start == toc.len()
                        && start + titles.len() <= total
                        && (toc_len == 0 || toc_len == total),
                    "章节目录顺序不一致"
                );
                toc_len = total;
                toc.extend(titles);
            }
            Packet::Progress(info) if req.op == Op::Download => {
                let (done, total) = (info.done, info.total);
                ensure!(
                    total > 0
                        && done <= total
                        && done >= progress.0
                        && info.written >= written
                        && info.written <= done
                        && info.failed >= failed
                        && info.failed <= done
                        && (progress.1 == 0 || total == progress.1),
                    "章节进度不一致"
                );
                written = info.written;
                failed = info.failed;
                progress = (done, total);
                let _ = tx.send(Update::Progress(info));
            }
            Packet::Done => {
                ensure!(
                    req.op != Op::Download
                        || progress.0 > 0 && progress.0 == progress.1 && written == progress.1,
                    "章节不完整，未加入书架"
                );
                ensure!(
                    req.op != Op::Toc || !toc.is_empty() && toc.len() == toc_len,
                    "未能读取完整目录"
                );
                return Ok(Outcome::Success(preview, toc, progress.1, failed));
            }
            Packet::Error { message } => {
                return Ok(Outcome::Error(message.chars().take(140).collect()));
            }
            _ => anyhow::bail!("书源任务与响应不一致"),
        }
    }
}
