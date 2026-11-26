use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Path, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
#[cfg(windows)]
use std::collections::HashSet;
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    net::SocketAddr,
    path::{Path as FsPath, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::net::TcpListener;
use uuid::Uuid;
#[cfg(windows)]
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle,
    RawWindowHandle, Win32WindowHandle, WindowHandle, WindowsDisplayHandle,
};
#[cfg(windows)]
use std::num::NonZeroIsize;

const MAX_FILE_BYTES: usize = 50 * 1024 * 1024;
const MAX_BATCH_FILES: usize = 100;
const MAX_BATCH_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_JSON_BODY_BYTES: usize = 1024 * 1024;

#[derive(Clone)]
struct AppState {
    data_dir: Arc<PathBuf>,
    files_dir: Arc<PathBuf>,
    trash_dir: Arc<PathBuf>,
    db: Arc<Mutex<Connection>>,
    pending_imports: Arc<Mutex<HashMap<String, PendingImportBatch>>>,
    last_decision: Arc<Mutex<Option<(String, String)>>>,
    decision_clock: Arc<Mutex<Option<Instant>>>,
}

#[derive(Serialize)]
struct FileItem {
    id: String,
    name: String,
    extension: String,
    kind: String,
    bytes: u64,
    state: String,
    trash_location: String,
    previewable: bool,
    source_deletable: bool,
    original_deleted: bool,
}

struct SelectedSource {
    path: PathBuf,
    name: String,
    bytes: u64,
}

struct PendingImportBatch {
    created_at: Instant,
    files: Vec<Option<SelectedSource>>,
}

#[cfg(windows)]
struct ForegroundWindowParent {
    hwnd: NonZeroIsize,
}

#[cfg(windows)]
impl HasWindowHandle for ForegroundWindowParent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let handle = Win32WindowHandle::new(self.hwnd);
        // SAFETY: The native file dialog is opened immediately and uses this
        // foreground HWND as its owner for the duration of the dialog call.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(handle)) })
    }
}

#[cfg(windows)]
impl HasDisplayHandle for ForegroundWindowParent {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        // SAFETY: Windows has a process-wide display handle; no borrowed data is used.
        Ok(unsafe {
            DisplayHandle::borrow_raw(RawDisplayHandle::Windows(
                WindowsDisplayHandle::new(),
            ))
        })
    }
}

#[cfg(windows)]
fn foreground_window_parent() -> Option<ForegroundWindowParent> {
    let hwnd = unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow()
    };
    NonZeroIsize::new(hwnd as isize).map(|hwnd| ForegroundWindowParent { hwnd })
}

#[derive(Serialize)]
struct SelectedFileInfo {
    name: String,
    bytes: u64,
}

#[derive(Serialize)]
struct ImportSelection {
    token: Option<String>,
    files: Vec<SelectedFileInfo>,
}

#[derive(Serialize)]
struct Session {
    items: Vec<FileItem>,
    current: Option<FileItem>,
    marked: Vec<FileItem>,
    trash: Vec<FileItem>,
    total: usize,
    done: usize,
    used_bytes: u64,
    data_location: String,
    trash_mode: &'static str,
}

#[derive(Serialize)]
struct Message {
    message: &'static str,
}

fn fail(status: StatusCode, message: &'static str) -> Response {
    (status, Json(Message { message })).into_response()
}

fn data_location() -> Result<PathBuf, Box<dyn std::error::Error>> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(target_os = "windows"))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    let base = base.ok_or("A user data directory is not configured")?;
    if !base.is_absolute() { return Err("The user data directory must be absolute".into()); }
    Ok(base.join("Baleen"))
}

#[cfg(unix)]
fn set_private_dir(path: &FsPath) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn set_private_dir(_path: &FsPath) -> std::io::Result<()> { Ok(()) }

#[cfg(unix)]
fn private_file_options() -> OpenOptions {
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options.mode(0o600);
    options
}

#[cfg(not(unix))]
fn private_file_options() -> OpenOptions { OpenOptions::new() }

#[cfg(unix)]
fn set_private_file(path: &FsPath) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn set_private_file(_path: &FsPath) -> std::io::Result<()> { Ok(()) }

fn open_private_file(path: &FsPath, create_new: bool) -> std::io::Result<fs::File> {
    let mut options = private_file_options();
    options.write(true);
    if create_new { options.create_new(true); }
    options.open(path)
}

fn read_file_limited(path: &FsPath, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(max_bytes as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "file exceeds Baleen's size limit"));
    }
    Ok(bytes)
}

fn initialize() -> Result<AppState, Box<dyn std::error::Error>> {
    let root = data_location()?;
    fs::create_dir_all(&root)?;
    if fs::symlink_metadata(&root)?.file_type().is_symlink() {
        return Err("Baleen storage cannot be a symbolic link".into());
    }
    set_private_dir(&root)?;
    let root = fs::canonicalize(root)?;
    let files_path = root.join("files");
    if files_path.exists() && fs::symlink_metadata(&files_path)?.file_type().is_symlink() {
        return Err("Baleen files directory cannot be a symbolic link".into());
    }
    fs::create_dir_all(&files_path)?;
    set_private_dir(&files_path)?;
    let files_dir = fs::canonicalize(&files_path)?;
    if !files_dir.starts_with(&root) {
        return Err("managed file directory escaped Baleen storage".into());
    }

    let trash_path = root.join("trash");
    if trash_path.exists() && fs::symlink_metadata(&trash_path)?.file_type().is_symlink() {
        return Err("Baleen Trash directory cannot be a symbolic link".into());
    }
    fs::create_dir_all(&trash_path)?;
    set_private_dir(&trash_path)?;
    let trash_dir = fs::canonicalize(&trash_path)?;
    if !trash_dir.starts_with(&root) { return Err("Baleen Trash escaped managed storage".into()); }

    let db_path = root.join("baleen.sqlite3");
    if db_path.exists() && fs::symlink_metadata(&db_path)?.file_type().is_symlink() {
        return Err("Baleen database cannot be a symbolic link".into());
    }
    if !db_path.exists() { drop(open_private_file(&db_path, true)?); }
    set_private_file(&db_path)?;
    let db = Connection::open(db_path)?;
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA foreign_keys = ON;
         PRAGMA secure_delete = ON;
         CREATE TABLE IF NOT EXISTS files (
           id TEXT PRIMARY KEY,
           name TEXT NOT NULL,
           stored_name TEXT NOT NULL UNIQUE,
           extension TEXT NOT NULL,
           kind TEXT NOT NULL,
           mime TEXT NOT NULL,
           bytes INTEGER NOT NULL,
           state TEXT NOT NULL CHECK(state IN ('pending','kept','marked','trash')),
           trash_location TEXT NOT NULL DEFAULT 'app',
           source_path TEXT,
           source_hash TEXT,
           original_deleted INTEGER NOT NULL DEFAULT 0,
           created_at INTEGER NOT NULL DEFAULT (unixepoch())
         );",
    )?;
    let columns = {
        let mut stmt = db.prepare("PRAGMA table_info(files)")?;
        let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
        columns.collect::<Result<Vec<_>, _>>()?
    };
    if !columns.iter().any(|name| name == "trash_location") {
        db.execute_batch("ALTER TABLE files ADD COLUMN trash_location TEXT NOT NULL DEFAULT 'app';")?;
    }
    if !columns.iter().any(|name| name == "source_path") {
        db.execute_batch("ALTER TABLE files ADD COLUMN source_path TEXT;")?;
    }
    if !columns.iter().any(|name| name == "source_hash") {
        db.execute_batch("ALTER TABLE files ADD COLUMN source_hash TEXT;")?;
    }
    if !columns.iter().any(|name| name == "original_deleted") {
        db.execute_batch("ALTER TABLE files ADD COLUMN original_deleted INTEGER NOT NULL DEFAULT 0;")?;
    }
    let state=AppState {
        data_dir: Arc::new(root),
        files_dir: Arc::new(files_dir),
        trash_dir: Arc::new(trash_dir),
        db: Arc::new(Mutex::new(db)),
        pending_imports: Arc::new(Mutex::new(HashMap::new())),
        last_decision: Arc::new(Mutex::new(None)),
        decision_clock: Arc::new(Mutex::new(None)),
    };
    Ok(state)
}

fn check_local_origin(headers: &HeaderMap) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else { return false };
    if host != "127.0.0.1:7331" && host != "localhost:7331" { return false; }
    let expected = format!("http://{host}");
    headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) == Some(expected.as_str())
}

fn safe_name(raw: &str) -> Option<(String, String)> {
    let basename = FsPath::new(raw).file_name()?.to_string_lossy();
    let mut cleaned = String::new();
    for c in basename.chars().take(140) {
        if c.is_control() || matches!(c, '/' | '\\' | ':' ) { continue; }
        cleaned.push(c);
    }
    let cleaned = cleaned.trim().trim_matches('.').to_string();
    if cleaned.is_empty() { return None; }
    let extension = FsPath::new(&cleaned)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(12)
        .collect::<String>()
        .to_ascii_lowercase();
    Some((cleaned, extension))
}

fn detect_type(bytes: &[u8]) -> (&'static str, &'static str, bool) {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") { return ("image/png", "Image", true); }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) { return ("image/jpeg", "Image", true); }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") { return ("image/gif", "Image", true); }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" { return ("image/webp", "Image", true); }
    if bytes.starts_with(b"%PDF-") { return ("application/pdf", "PDF document", false); }
    ("application/octet-stream", "File", false)
}

fn row_to_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<FileItem> {
    let mime: String = row.get(5)?;
    let source_path: Option<String> = row.get(9)?;
    let source_hash: Option<String> = row.get(10)?;
    let original_deleted: bool = row.get(11)?;
    Ok(FileItem {
        id: row.get(0)?, name: row.get(1)?, extension: row.get(3)?, kind: row.get(4)?,
        bytes: row.get::<_, i64>(6)?.max(0) as u64, state: row.get(7)?,
        trash_location: row.get(8)?,
        previewable: mime.starts_with("image/"),
        source_deletable: source_path.is_some() && source_hash.is_some() && !original_deleted,
        original_deleted,
    })
}

fn items_for(state: &AppState, filter: &str) -> Result<Vec<FileItem>, ()> {
    let db = state.db.lock().map_err(|_| ())?;
    let mut stmt = db.prepare(
        "SELECT id,name,stored_name,extension,kind,mime,bytes,state,trash_location,source_path,source_hash,original_deleted FROM files WHERE state=?1 ORDER BY created_at,id",
    ).map_err(|_| ())?;
    let rows = stmt.query_map([filter], row_to_item).map_err(|_| ())?;
    let items = rows.collect::<Result<Vec<_>, _>>().map_err(|_| ());
    items
}

async fn startup() -> Response {
    let html = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/web/startup.html"));
    let mut response = Response::new(Body::from(html));
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    response.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'self'; img-src 'self' data:; style-src 'self'; script-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'"));
    response.headers_mut().insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response.headers_mut().insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    response
}

async fn home() -> Response {
    let html = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/web/index.html"));
    let mut response = Response::new(Body::from(html));
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    response.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'self'; img-src 'self' data:; style-src 'self'; script-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'"));
    response.headers_mut().insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response.headers_mut().insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    response
}

async fn style() -> Response {
    let mut response = Response::new(Body::from(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/web/style.css"))));
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/css; charset=utf-8"));
    response
}

async fn script() -> Response {
    let mut response = Response::new(Body::from(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/web/app.js"))));
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/javascript; charset=utf-8"));
    response.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response
}

async fn startup_script() -> Response {
    let mut response = Response::new(Body::from(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/web/startup.js"))));
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/javascript; charset=utf-8"));
    response.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response
}

async fn get_session(State(state): State<AppState>) -> Response {
    #[cfg(windows)]
    sync_system_trash(&state);
    let pending = match items_for(&state, "pending") { Ok(v) => v, Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "Could not read local library.") };
    let marked = match items_for(&state, "marked") { Ok(v) => v, Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "Could not read marked items.") };
    let trash = match items_for(&state, "trash") { Ok(v) => v, Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "Could not read Baleen Trash.") };
    let kept = match items_for(&state, "kept") { Ok(v) => v, Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "Could not read kept items.") };
    let used_bytes = pending.iter().chain(marked.iter()).chain(trash.iter()).chain(kept.iter()).map(|i| i.bytes).sum();
    let total = pending.len() + marked.len() + kept.len() + trash.len();
    let done = marked.len() + kept.len() + trash.len();
    let trash_mode = if trash.iter().any(|item| item.trash_location == "system") { "system" } else { "app" };
    let payload = Session { current: pending.first().map(|i| FileItem { state: "pending".into(), ..clone_item(i) }), items: pending, marked, trash, total, done, used_bytes, data_location: state.data_dir.display().to_string(), trash_mode };
    let mut response=Json(payload).into_response();
    response.headers_mut().insert(header::CACHE_CONTROL,HeaderValue::from_static("no-store"));
    response
}

fn clone_item(i: &FileItem) -> FileItem {
    FileItem { id:i.id.clone(), name:i.name.clone(), extension:i.extension.clone(), kind:i.kind.clone(), bytes:i.bytes, state:i.state.clone(), trash_location:i.trash_location.clone(), previewable:i.previewable, source_deletable:i.source_deletable, original_deleted:i.original_deleted }
}

fn valid_stored_name(stored_name: &str) -> bool {
    let Some((id, suffix)) = stored_name.split_once('.') else { return false; };
    suffix == "blob" && id.len() == 36 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

fn managed_file_path(state: &AppState, stored_name: &str) -> Option<PathBuf> {
    if !managed_dir_ok(state) { return None; }
    if !valid_stored_name(stored_name) { return None; }
    let candidate = state.files_dir.join(stored_name);
    if fs::symlink_metadata(&candidate).ok()?.file_type().is_symlink() { return None; }
    let canonical = fs::canonicalize(candidate).ok()?;
    if !canonical.starts_with(state.files_dir.as_path()) || !canonical.is_file() { return None; }
    Some(canonical)
}

fn managed_trash_file_path(state: &AppState, stored_name: &str) -> Option<PathBuf> {
    if !valid_stored_name(stored_name) { return None; }
    let metadata=fs::symlink_metadata(state.trash_dir.join(stored_name)).ok()?;
    if metadata.file_type().is_symlink() { return None; }
    let path=fs::canonicalize(state.trash_dir.join(stored_name)).ok()?;
    if !path.starts_with(state.trash_dir.as_path()) || !path.is_file() { return None; }
    Some(path)
}

#[cfg(windows)]
fn restore_from_system_trash(original_path: &FsPath) -> Result<(), ()> {
    let items=trash::os_limited::list().map_err(|_| ())?;
    let item=items.into_iter().find(|item| item.original_path().as_path()==original_path).ok_or(())?;
    trash::os_limited::restore_all(std::iter::once(item)).map_err(|_| ())
}

#[cfg(windows)]
fn purge_system_trash_paths(paths: &[PathBuf]) -> Result<(), ()> {
    let items=trash::os_limited::list().map_err(|_| ())?;
    let selected=items.into_iter().filter(|item| {
        let original_path=item.original_path();
        paths.iter().any(|path| original_path.as_path()==path.as_path())
    }).collect::<Vec<_>>();
    trash::os_limited::purge_all(selected).map_err(|_| ())
}

#[cfg(windows)]
fn sync_system_trash(state: &AppState) {
    let rows=state.db.lock().ok().and_then(|db| {
        let mut stmt=db.prepare("SELECT id,stored_name FROM files WHERE state='trash' AND trash_location='system'").ok()?;
        let mapped = stmt.query_map([],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?))).ok()?;
        let collected = mapped.collect::<Result<Vec<_>,_>>().ok();
        collected
    });
    let Some(rows)=rows else{return};
    let Ok(items)=trash::os_limited::list() else{return};
    let paths=items.into_iter().map(|item|item.original_path()).collect::<HashSet<_>>();
    for (id,stored_name) in rows {
        let expected=state.files_dir.join(&stored_name);
        if paths.contains(&expected) { continue; }
        if managed_file_path(state,&stored_name).is_some() {
            if let Ok(db)=state.db.lock() { let _=db.execute("UPDATE files SET state='pending',trash_location='app' WHERE id=?1 AND state='trash' AND trash_location='system'",[&id]); }
        } else if let Ok(db)=state.db.lock() {
            let _=db.execute("DELETE FROM files WHERE id=?1 AND state='trash' AND trash_location='system'",[&id]);
        }
    }
}

fn managed_dir_ok(state: &AppState) -> bool {
    let Ok(metadata) = fs::symlink_metadata(state.files_dir.as_path()) else { return false; };
    if metadata.file_type().is_symlink() || !metadata.is_dir() { return false; }
    fs::canonicalize(state.files_dir.as_path()).map(|path| path == *state.files_dir).unwrap_or(false)
}

async fn pick_import(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !check_local_origin(&headers) { return fail(StatusCode::FORBIDDEN, "This local request was not accepted."); }
    let selected = match tokio::task::spawn_blocking(|| {
        let dialog = rfd::FileDialog::new().set_title("Choose files to review in Baleen");
        #[cfg(windows)]
        let dialog = match foreground_window_parent() {
            Some(parent) => dialog.set_parent(&parent),
            None => dialog,
        };
        dialog.pick_files()
    }).await {
        Ok(Some(paths)) => paths,
        Ok(None) => return Json(ImportSelection { token: None, files: Vec::new() }).into_response(),
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "Could not open the computer’s file picker."),
    };
    if selected.len() > MAX_BATCH_FILES {
        return fail(StatusCode::PAYLOAD_TOO_LARGE, "Choose no more than 100 files in one batch.");
    }

    let mut total_bytes = 0u64;
    let mut sources = Vec::with_capacity(selected.len());
    for path in selected {
        let Ok(link_metadata) = fs::symlink_metadata(&path) else { return fail(StatusCode::BAD_REQUEST, "A selected file is no longer available."); };
        if link_metadata.file_type().is_symlink() || !link_metadata.is_file() {
            return fail(StatusCode::BAD_REQUEST, "Select regular files only; symbolic links and folders are not accepted.");
        }
        let Ok(canonical_path) = fs::canonicalize(&path) else { return fail(StatusCode::BAD_REQUEST, "A selected file could not be resolved safely."); };
        let Ok(metadata) = fs::metadata(&canonical_path) else { return fail(StatusCode::BAD_REQUEST, "A selected file is no longer available."); };
        if metadata.len() > MAX_FILE_BYTES as u64 { return fail(StatusCode::PAYLOAD_TOO_LARGE, "Choose files up to 50 MB each."); }
        total_bytes = match total_bytes.checked_add(metadata.len()) {
            Some(total) if total <= MAX_BATCH_BYTES => total,
            _ => return fail(StatusCode::PAYLOAD_TOO_LARGE, "Keep each batch under 1 GB total.")
        };
        let Some(raw_name) = canonical_path.file_name().and_then(|name| name.to_str()) else {
            return fail(StatusCode::BAD_REQUEST, "A selected filename is not supported on this computer.");
        };
        let Some((name, _)) = safe_name(raw_name) else { return fail(StatusCode::BAD_REQUEST, "A selected filename is not valid."); };
        if canonical_path.to_str().is_none() { return fail(StatusCode::BAD_REQUEST, "A selected file path cannot be stored safely."); }
        sources.push(SelectedSource { path: canonical_path, name, bytes: metadata.len() });
    }
    if sources.is_empty() { return Json(ImportSelection { token: None, files: Vec::new() }).into_response(); }

    let files = sources.iter().map(|source| SelectedFileInfo { name: source.name.clone(), bytes: source.bytes }).collect();
    let token = Uuid::new_v4().to_string();
    let mut pending = match state.pending_imports.lock() {
        Ok(pending) => pending,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "Baleen could not prepare this import."),
    };
    pending.retain(|_, batch| batch.created_at.elapsed() < Duration::from_secs(30 * 60));
    if pending.len() >= 4 { return fail(StatusCode::TOO_MANY_REQUESTS, "Finish or cancel the current imports before starting another batch."); }
    pending.insert(token.clone(), PendingImportBatch { created_at: Instant::now(), files: sources.into_iter().map(Some).collect() });
    Json(ImportSelection { token: Some(token), files }).into_response()
}

async fn import_selected(Path((token, index)): Path<(String, usize)>, State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !check_local_origin(&headers) { return fail(StatusCode::FORBIDDEN, "This local request was not accepted."); }
    let source = {
        let Ok(mut pending) = state.pending_imports.lock() else { return fail(StatusCode::INTERNAL_SERVER_ERROR, "Baleen could not access the selected batch."); };
        if pending.get(&token).map(|batch| batch.created_at.elapsed() >= Duration::from_secs(30 * 60)).unwrap_or(false) {
            pending.remove(&token);
            return fail(StatusCode::NOT_FOUND, "This import selection expired. Choose the files again.");
        }
        let (source, selection_complete) = {
            let Some(batch) = pending.get_mut(&token) else { return fail(StatusCode::NOT_FOUND, "This import selection has expired. Choose the files again."); };
            let Some(source) = batch.files.get_mut(index).and_then(Option::take) else { return fail(StatusCode::NOT_FOUND, "That selected file was already imported or cancelled."); };
            (source, batch.files.iter().all(Option::is_none))
        };
        if selection_complete { pending.remove(&token); }
        source
    };
    let state_for_import = state.clone();
    match tokio::task::spawn_blocking(move || import_selected_source(&state_for_import, source)).await {
        Ok(Ok(id)) => Json(id).into_response(),
        Ok(Err((status, message))) => fail(status, message),
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "Baleen could not finish importing this file."),
    }
}

async fn cancel_import(Path(token): Path<String>, State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !check_local_origin(&headers) { return fail(StatusCode::FORBIDDEN, "This local request was not accepted."); }
    if let Ok(mut pending) = state.pending_imports.lock() { pending.remove(&token); }
    StatusCode::NO_CONTENT.into_response()
}

fn import_selected_source(state: &AppState, source: SelectedSource) -> Result<String, (StatusCode, &'static str)> {
    if !managed_dir_ok(state) { return Err((StatusCode::INTERNAL_SERVER_ERROR, "Baleen storage is unavailable.")); }
    let link_metadata = fs::symlink_metadata(&source.path).map_err(|_| (StatusCode::CONFLICT, "A selected file is no longer available."))?;
    if link_metadata.file_type().is_symlink() || !link_metadata.is_file() {
        return Err((StatusCode::CONFLICT, "A selected file changed into a symbolic link or folder."));
    }
    let canonical = fs::canonicalize(&source.path).map_err(|_| (StatusCode::CONFLICT, "A selected file could not be resolved safely."))?;
    if canonical != source.path { return Err((StatusCode::CONFLICT, "A selected file changed location after selection.")); }
    let metadata = fs::metadata(&canonical).map_err(|_| (StatusCode::CONFLICT, "A selected file is no longer available."))?;
    if metadata.len() != source.bytes { return Err((StatusCode::CONFLICT, "A selected file changed after selection. Choose it again to import the new version.")); }
    if metadata.len() > MAX_FILE_BYTES as u64 { return Err((StatusCode::PAYLOAD_TOO_LARGE, "Choose files up to 50 MB each.")); }
    let bytes = match read_file_limited(&canonical, MAX_FILE_BYTES) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => return Err((StatusCode::PAYLOAD_TOO_LARGE, "Choose files up to 50 MB each.")),
        Err(_) => return Err((StatusCode::FORBIDDEN, "Baleen could not read a selected file.")),
    };
    if bytes.len() != metadata.len() as usize { return Err((StatusCode::CONFLICT, "A selected file changed while Baleen was importing it.")); }
    let source_hash = format!("{:x}", Sha256::digest(&bytes));
    let source_path = canonical.to_str().ok_or((StatusCode::BAD_REQUEST, "A selected file path cannot be stored safely."))?;
    let (_, extension) = safe_name(&source.name).ok_or((StatusCode::BAD_REQUEST, "A selected filename is not valid."))?;
    let (mime, kind, _) = detect_type(&bytes);
    let id = Uuid::new_v4().to_string();
    let stored_name = format!("{id}.blob");
    let copy_path = state.files_dir.join(&stored_name);
    let mut output = open_private_file(&copy_path, true).map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Baleen could not store this copy."))?;
    if output.write_all(&bytes).is_err() { let _ = fs::remove_file(&copy_path); return Err((StatusCode::INTERNAL_SERVER_ERROR, "Baleen could not store this copy.")); }
    drop(output);
    let db = state.db.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Baleen’s local database is unavailable."))?;
    let result = db.execute(
        "INSERT INTO files (id,name,stored_name,extension,kind,mime,bytes,state,source_path,source_hash) VALUES (?1,?2,?3,?4,?5,?6,?7,'pending',?8,?9)",
        params![id, source.name, stored_name, extension, kind, mime, bytes.len() as i64, source_path, source_hash],
    );
    if result.is_err() { let _ = fs::remove_file(copy_path); return Err((StatusCode::INTERNAL_SERVER_ERROR, "Baleen could not record this copy.")); }
    Ok(id)
}

#[derive(serde::Deserialize)]
struct DecisionBody { decision: String }

async fn decision(Path(id): Path<String>, State(state): State<AppState>, headers: HeaderMap, Json(body): Json<DecisionBody>) -> Response {
    if !check_local_origin(&headers) { return fail(StatusCode::FORBIDDEN, "This local request was not accepted."); }
    let is_remove = body.decision == "mark";
    let is_keep = body.decision == "keep";
    if !is_remove && !is_keep { return fail(StatusCode::BAD_REQUEST, "Choose Keep or Mark for removal."); }
    let now = Instant::now();
    if let Ok(mut clock) = state.decision_clock.lock() {
        if clock.map(|t| now.duration_since(t) < Duration::from_millis(250)).unwrap_or(false) { return fail(StatusCode::TOO_MANY_REQUESTS, "Please wait a moment before the next decision."); }
        *clock = Some(now);
    }
    let next = if is_remove { "marked" } else { "kept" };
    let result = state.db.lock().map_err(|_| ()).and_then(|db| {
        let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM files WHERE id=?1 AND state='pending')", [&id], |r| r.get(0)).map_err(|_| ())?;
        if !exists { return Err(()); }
        db.execute("UPDATE files SET state=?1 WHERE id=?2 AND state='pending'", params![next,id]).map_err(|_| ())?;
        Ok(next.to_string())
    });
    match result { Ok(new_state) => { if let Ok(mut undo)=state.last_decision.lock(){*undo=Some((id,new_state));} get_session(State(state)).await }, Err(_) => fail(StatusCode::NOT_FOUND,"That review item is no longer available.") }
}

async fn undo(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !check_local_origin(&headers) { return fail(StatusCode::FORBIDDEN, "This local request was not accepted."); }
    let decision = state.last_decision.lock().ok().and_then(|mut d| d.take());
    let Some((id, old)) = decision else { return fail(StatusCode::CONFLICT, "There is no recent decision to undo."); };
    let result = state.db.lock().map_err(|_| ()).and_then(|db| {
        let changed=db.execute("UPDATE files SET state='pending' WHERE id=?1 AND state=?2", params![id, old]).map_err(|_| ())?;
        if changed==1 { Ok(()) } else { Err(()) }
    });
    if result.is_err() { return fail(StatusCode::CONFLICT, "That decision could not be undone."); }
    get_session(State(state)).await
}

async fn review_marked(State(state): State<AppState>) -> Response {
    match items_for(&state,"marked") { Ok(items)=>Json(items).into_response(), Err(_)=>fail(StatusCode::INTERNAL_SERVER_ERROR,"Could not read marked items.") }
}

#[derive(serde::Deserialize)]
struct Confirm { confirmation: String }

#[derive(serde::Deserialize)]
struct PermanentDeleteRequest { confirmation: String, ids: Vec<String> }

#[derive(Serialize)]
struct PermanentDeleteResult { deleted: Vec<String>, failed: Vec<String> }

async fn permanent_delete(State(state): State<AppState>, headers: HeaderMap, Json(request): Json<PermanentDeleteRequest>) -> Response {
    if !check_local_origin(&headers) { return fail(StatusCode::FORBIDDEN, "This local request was not accepted."); }
    if request.confirmation != "DELETE SELECTED ORIGINALS" && request.confirmation != "FINISH BALEEN CLEANUP" {
        return fail(StatusCode::BAD_REQUEST, "The confirmation text did not match.");
    }
    if request.ids.is_empty() || request.ids.len() > MAX_BATCH_FILES || request.ids.iter().any(|id| id.len() != 36 || !id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')) {
        return fail(StatusCode::BAD_REQUEST, "Select one or more reviewed items first.");
    }
    let state_for_delete = state.clone();
    let result = match tokio::task::spawn_blocking(move || permanently_delete_marked(&state_for_delete, request.ids, request.confirmation)).await {
        Ok(result) => result,
        Err(_) => return fail(StatusCode::INTERNAL_SERVER_ERROR, "Baleen could not finish this deletion batch."),
    };
    if !result.deleted.is_empty() {
        if let Ok(mut undo) = state.last_decision.lock() { *undo = None; }
    }
    Json(result).into_response()
}

fn permanently_delete_marked(state: &AppState, ids: Vec<String>, confirmation: String) -> PermanentDeleteResult {
    let mut deleted = Vec::new();
    let mut failed = Vec::new();
    for id in ids {
        let stored = state.db.lock().ok().and_then(|db| db.query_row(
            "SELECT stored_name,source_path,source_hash,original_deleted FROM files WHERE id=?1 AND state='marked'", [&id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, Option<String>>(2)?, row.get::<_, bool>(3)?)),
        ).optional().ok().flatten());
        let Some((stored_name, source_path, source_hash, original_deleted)) = stored else { failed.push(id); continue; };

        if confirmation == "FINISH BALEEN CLEANUP" && !original_deleted {
            failed.push(id);
            continue;
        }

        if !original_deleted {
            let (Some(source_path_text), Some(expected_hash)) = (source_path, source_hash) else { failed.push(id); continue; };
            if expected_hash.len() != 64 || !expected_hash.chars().all(|c| c.is_ascii_hexdigit()) { failed.push(id); continue; }
            let source_path = PathBuf::from(&source_path_text);
            let Ok(link_metadata) = fs::symlink_metadata(&source_path) else { failed.push(id); continue; };
            if link_metadata.file_type().is_symlink() || !link_metadata.is_file() { failed.push(id); continue; }
            let Ok(canonical) = fs::canonicalize(&source_path) else { failed.push(id); continue; };
            if canonical != source_path { failed.push(id); continue; }
            let Ok(metadata) = fs::metadata(&canonical) else { failed.push(id); continue; };
            if metadata.len() > MAX_FILE_BYTES as u64 { failed.push(id); continue; }
            let Ok(bytes) = read_file_limited(&canonical, MAX_FILE_BYTES) else { failed.push(id); continue; };
            if format!("{:x}", Sha256::digest(&bytes)) != expected_hash { failed.push(id); continue; }
            if fs::remove_file(&canonical).is_err() { failed.push(id); continue; }
            let recorded = state.db.lock().ok().and_then(|db| db.execute(
                "UPDATE files SET original_deleted=1 WHERE source_path=?1 AND source_hash=?2", params![source_path_text, expected_hash],
            ).ok()).unwrap_or(0);
            if recorded == 0 { failed.push(id); continue; }
        }

        let Some(copy_path) = managed_file_path(state, &stored_name) else {
            let candidate = state.files_dir.join(&stored_name);
            if fs::symlink_metadata(candidate).is_ok() { failed.push(id); continue; }
            // The app copy may already have been removed by a prior interrupted attempt.
            let removed = state.db.lock().ok().and_then(|db| db.execute(
                "DELETE FROM files WHERE id=?1 AND state='marked' AND original_deleted=1", [&id],
            ).ok()).unwrap_or(0);
            if removed == 1 { deleted.push(id); } else { failed.push(id); }
            continue;
        };
        if fs::remove_file(copy_path).is_err() { failed.push(id); continue; }
        let removed = state.db.lock().ok().and_then(|db| db.execute(
            "DELETE FROM files WHERE id=?1 AND state='marked' AND original_deleted=1", [&id],
        ).ok()).unwrap_or(0);
        if removed == 1 { deleted.push(id); } else { failed.push(id); }
    }
    PermanentDeleteResult { deleted, failed }
}

async fn restore(Path(id): Path<String>, State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !check_local_origin(&headers) { return fail(StatusCode::FORBIDDEN, "This local request was not accepted."); }
    let stored = state.db.lock().ok().and_then(|db| db.query_row(
        "SELECT stored_name,trash_location FROM files WHERE id=?1 AND state='trash'", [&id],
        |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?)),
    ).optional().ok().flatten());
    let Some((stored_name,location))=stored else{return fail(StatusCode::NOT_FOUND,"That item is no longer in Baleen Trash.")};
    let destination=state.files_dir.join(&stored_name);
    if location == "system" {
        #[cfg(windows)]
        if restore_from_system_trash(&destination).is_err() && managed_file_path(&state,&stored_name).is_none() {
            return fail(StatusCode::NOT_FOUND,"That copy is no longer in the system Recycle Bin.");
        }
        #[cfg(not(windows))]
        return fail(StatusCode::CONFLICT,"This system Trash item can only be restored on the computer that sent it there.");
    } else {
        let Some(source)=managed_trash_file_path(&state,&stored_name) else {
            // Older Baleen versions left in-app Trash copies in the active files directory.
            if managed_file_path(&state,&stored_name).is_none() { return fail(StatusCode::NOT_FOUND,"That Baleen copy is unavailable."); }
            let updated=state.db.lock().map_err(|_|()).and_then(|db|db.execute("UPDATE files SET state='pending',trash_location='app' WHERE id=?1 AND state='trash'",[&id]).map_err(|_|()));
            return match updated {Ok(1)=>get_session(State(state)).await,_=>fail(StatusCode::CONFLICT,"Could not restore that Baleen copy.")};
        };
        if destination.exists() || fs::rename(source,destination).is_err() { return fail(StatusCode::CONFLICT,"Could not restore that Baleen copy to its review folder."); }
    }
    let updated=state.db.lock().map_err(|_|()).and_then(|db|db.execute("UPDATE files SET state='pending',trash_location='app' WHERE id=?1 AND state='trash'",[&id]).map_err(|_|()));
    match updated {Ok(1)=>get_session(State(state)).await,_=>fail(StatusCode::CONFLICT,"The copy was restored, but Baleen could not update its local index. Refresh the page.")}
}

async fn preview(Path(id): Path<String>, State(state): State<AppState>) -> Response {
    let entry = state.db.lock().ok().and_then(|db| db.query_row("SELECT stored_name,mime FROM files WHERE id=?1 AND state!='trash'",[id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional().ok().flatten());
    let Some((stored_name,mime))=entry else {return fail(StatusCode::NOT_FOUND,"Preview is unavailable.")};
    if !matches!(mime.as_str(),"image/jpeg"|"image/png"|"image/gif"|"image/webp") {return fail(StatusCode::UNSUPPORTED_MEDIA_TYPE,"This file type uses a safe file card instead of an inline preview.")}
    let Some(path)=managed_file_path(&state,&stored_name) else {return fail(StatusCode::NOT_FOUND,"Preview is unavailable.")};
    let Ok(bytes)=fs::read(path) else{return fail(StatusCode::NOT_FOUND,"Preview is unavailable.")};
    let mut response=Response::new(Body::from(bytes));
    response.headers_mut().insert(header::CONTENT_TYPE,HeaderValue::from_str(&mime).unwrap_or(HeaderValue::from_static("application/octet-stream")));
    response.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS,HeaderValue::from_static("nosniff"));
    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY,HeaderValue::from_static("default-src 'none'; sandbox"));
    response.headers_mut().insert(header::CACHE_CONTROL,HeaderValue::from_static("no-store"));
    response
}

async fn download(Path(id): Path<String>, State(state): State<AppState>) -> Response {
    let entry=state.db.lock().ok().and_then(|db|db.query_row("SELECT stored_name,name FROM files WHERE id=?1",[id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional().ok().flatten());
    let Some((stored_name,name))=entry else{return fail(StatusCode::NOT_FOUND,"This Baleen copy is unavailable.")};
    let Some(path)=managed_file_path(&state,&stored_name) else{return fail(StatusCode::NOT_FOUND,"This Baleen copy is unavailable.")};
    let Ok(bytes)=fs::read(path) else{return fail(StatusCode::NOT_FOUND,"This Baleen copy is unavailable.")};
    let safe_header_name=name.replace('"', "").replace('\r', "").replace('\n', "");
    let mut response=Response::new(Body::from(bytes));
    response.headers_mut().insert(header::CONTENT_TYPE,HeaderValue::from_static("application/octet-stream"));
    response.headers_mut().insert(header::CONTENT_DISPOSITION,HeaderValue::from_str(&format!("attachment; filename=\"{safe_header_name}\"")).unwrap_or(HeaderValue::from_static("attachment")));
    response.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS,HeaderValue::from_static("nosniff"));
    response.headers_mut().insert(header::CACHE_CONTROL,HeaderValue::from_static("no-store"));
    response
}

async fn clear(State(state): State<AppState>, headers: HeaderMap, Json(confirm): Json<Confirm>) -> Response {
    if !check_local_origin(&headers) { return fail(StatusCode::FORBIDDEN, "This local request was not accepted."); }
    if confirm.confirmation != "CLEAR BALEEN DATA" { return fail(StatusCode::BAD_REQUEST,"The confirmation text did not match."); }
    if !managed_dir_ok(&state) { return fail(StatusCode::INTERNAL_SERVER_ERROR,"Baleen storage is unavailable."); }
    let system_names=state.db.lock().ok().and_then(|db| {
        let mut stmt=db.prepare("SELECT stored_name FROM files WHERE state='trash' AND trash_location='system'").ok()?;
        let mapped = stmt.query_map([],|row|row.get::<_,String>(0)).ok()?;
        let collected = mapped.collect::<Result<Vec<_>,_>>().ok();
        collected
    });
    let Some(system_names)=system_names else{return fail(StatusCode::INTERNAL_SERVER_ERROR,"Could not inspect Baleen’s Recycle Bin items.")};
    let mut system_paths=Vec::new();
    for name in system_names {
        if !valid_stored_name(&name) { return fail(StatusCode::INTERNAL_SERVER_ERROR,"Baleen’s local index contains an invalid stored filename."); }
        system_paths.push(state.files_dir.join(name));
    }
    #[cfg(windows)]
    if purge_system_trash_paths(&system_paths).is_err() { return fail(StatusCode::INTERNAL_SERVER_ERROR,"Could not permanently remove Baleen copies from the Windows Recycle Bin."); }
    #[cfg(not(windows))]
    if !system_paths.is_empty() { return fail(StatusCode::CONFLICT,"Some Baleen copies are in another computer’s system Trash. Clear them there first."); }
    if clear_managed_directory(&state.files_dir,&state.data_dir).is_err()
        || clear_managed_directory(&state.trash_dir,&state.data_dir).is_err() {
        return fail(StatusCode::INTERNAL_SERVER_ERROR,"Could not remove every Baleen copy from managed storage.");
    }
    let clear_db=state.db.lock().map_err(|_|()).and_then(|db|{
        db.execute("DELETE FROM files",[]).map_err(|_|())?;
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;").map_err(|_|())
    });
    if clear_db.is_err() { return fail(StatusCode::INTERNAL_SERVER_ERROR,"Baleen could not finish clearing its local index."); }
    if let Ok(mut undo)=state.last_decision.lock() {*undo=None;}
    get_session(State(state)).await
}

fn clear_managed_directory(directory: &FsPath, root: &FsPath) -> Result<(), ()> {
    let metadata=fs::symlink_metadata(directory).map_err(|_|())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() { return Err(()); }
    let canonical=fs::canonicalize(directory).map_err(|_|())?;
    if !canonical.starts_with(root) { return Err(()); }
    let entries=fs::read_dir(canonical).map_err(|_|())?;
    for entry in entries {
        let path=entry.map_err(|_|())?.path();
        let metadata=fs::symlink_metadata(&path).map_err(|_|())?;
        let result=if metadata.file_type().is_symlink() || metadata.is_file() { fs::remove_file(path) }
            else if metadata.is_dir() { fs::remove_dir_all(path) }
            else { continue };
        result.map_err(|_|())?;
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let state=initialize()?;
    let app=Router::new()
        .route("/",get(startup))
        .route("/index.html",get(home))
        .route("/style.css",get(style))
        .route("/app.js",get(script))
        .route("/startup.js",get(startup_script))
        .route("/api/session",get(get_session))
        .route("/api/import/pick",post(pick_import))
        .route("/api/import/{token}/file/{index}",post(import_selected))
        .route("/api/import/{token}/cancel",post(cancel_import))
        .route("/api/files/{id}/decision",post(decision))
        .route("/api/undo",post(undo))
        .route("/api/marked",get(review_marked))
        .route("/api/permanent-delete",post(permanent_delete))
        .route("/api/trash/{id}/restore",post(restore))
        .route("/api/files/{id}/preview",get(preview))
        .route("/api/files/{id}/download",get(download))
        .route("/api/clear",post(clear))
        .layer(DefaultBodyLimit::max(MAX_JSON_BODY_BYTES))
        .with_state(state);
    let address=SocketAddr::from(([127,0,0,1],7331));
    let listener=TcpListener::bind(address).await?;
    println!("Baleen is available at http://127.0.0.1:7331");
    axum::serve(listener,app).await?;
    Ok(())
}