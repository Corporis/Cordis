//! Transactional, paged session archives. Paths and retention belong to the
//! caller; SQLite owns atomic updates, crash recovery, and bounded disk pages.
use cordis_terminal::{HistoryEvent, HistoryRow};
use rusqlite::{Connection, OpenFlags, params};
use std::{
    fs, io,
    path::Path,
    sync::{Arc, Condvar, Mutex, Weak},
};

const VERSION: i64 = 1;

/// Rows waiting for the disk at which whoever produces them writes them
/// itself, so a flood of output is held back rather than held in memory.
const BACKLOG: usize = 4096;

/// What a session recorded, and its database. A session hands rows over
/// without waiting for the disk ([`Self::enqueue`]); a thread of the
/// archive's own commits them, and the last handle commits what is left.
#[derive(Clone, Debug)]
pub struct HistoryArchive(Arc<Archive>);

#[derive(Debug)]
struct Archive {
    writer: Mutex<Writer>,
    queue: Arc<Queue>,
    /// Apart from the writer, which is held while the disk is written: the
    /// thread that draws asks for it on every frame.
    error: Mutex<Option<String>>,
}

#[derive(Debug, Default)]
struct Queue {
    waiting: Mutex<Waiting>,
    arrived: Condvar,
}

#[derive(Debug, Default)]
struct Waiting {
    events: Vec<HistoryEvent>,
    /// The screen after every event waiting. Rows are committed only with
    /// the screen that follows them, or a crash between the two would
    /// restore lines twice.
    screen: Option<Vec<HistoryRow>>,
    /// The archive is gone, and with it the thread.
    closed: bool,
}

#[derive(Debug)]
struct Writer {
    db: Connection,
    limit: Option<u64>,
}

fn failure(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().expect("history lock poisoned")
}

impl HistoryArchive {
    pub fn create(directory: impl AsRef<Path>, limit: Option<u64>) -> io::Result<Self> {
        let directory = directory.as_ref();
        fs::create_dir(directory)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
        }
        let path = directory.join("history.sqlite");
        let db = Connection::open(&path).map_err(failure)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        }
        db.execute_batch(
            "PRAGMA auto_vacuum = FULL;
            PRAGMA secure_delete = ON;
            PRAGMA user_version = 1;
            CREATE TABLE lines (id INTEGER PRIMARY KEY, content BLOB NOT NULL);
            CREATE TABLE screen (id INTEGER PRIMARY KEY CHECK (id = 1), content BLOB NOT NULL);
            INSERT INTO screen VALUES (1, '[]');",
        )
        .map_err(failure)?;
        Self::writer(db, limit)
    }

    fn writer(db: Connection, limit: Option<u64>) -> io::Result<Self> {
        db.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;
            PRAGMA secure_delete = ON; PRAGMA cache_size = -1024;",
        )
        .map_err(failure)?;
        let archive = Arc::new(Archive {
            writer: Mutex::new(Writer { db, limit }),
            queue: Arc::default(),
            error: Mutex::new(None),
        });
        let (weak, queue) = (Arc::downgrade(&archive), Arc::clone(&archive.queue));
        std::thread::Builder::new()
            .name("cordis-history".into())
            .spawn(move || commit_as_it_arrives(&weak, &queue))?;
        Ok(Self(archive))
    }

    /// The saved screen becomes completed output when a new shell takes over.
    pub fn reopen(directory: impl AsRef<Path>, limit: Option<u64>) -> io::Result<Self> {
        let db = open_existing(directory.as_ref(), false)?;
        Self::writer(db, limit)
    }

    pub fn begin_session(&self) -> io::Result<()> {
        let mut writer = self.0.settled();
        let data: Vec<u8> = writer
            .db
            .query_row("SELECT CAST(content AS BLOB) FROM screen WHERE id = 1", [], |row| {
                row.get(0)
            })
            .map_err(failure)?;
        let screen = decode_screen(&data)?;
        let end = screen
            .iter()
            .rposition(|row| row.cells.iter().any(|cell| !cell.is_blank()))
            .map_or(0, |i| i + 1);
        let rows = screen.into_iter().take(end).map(HistoryEvent::Row).collect();
        writer.append(rows, &[])
    }

    /// Commits `events` and `screen`, behind whatever was handed over first.
    pub fn write(&self, events: Vec<HistoryEvent>, screen: Vec<HistoryRow>) {
        self.enqueue(events, Some(screen));
        self.settle();
    }

    /// Hands `events` to the archive's thread, which commits them once the
    /// screen after them is handed over too. Never waits for the disk.
    pub(crate) fn enqueue(&self, events: Vec<HistoryEvent>, screen: Option<Vec<HistoryRow>>) {
        let mut waiting = lock(&self.0.queue.waiting);
        waiting.events.extend(events);
        waiting.screen = screen;
        drop(waiting);
        self.0.queue.arrived.notify_one();
    }

    /// Waits until everything handed over is committed.
    pub(crate) fn settle(&self) {
        drop(self.0.settled());
    }

    /// Whether so much waits that whoever produces output should settle it.
    pub(crate) fn behind(&self) -> bool {
        lock(&self.0.queue.waiting).events.len() >= BACKLOG
    }

    pub fn record_error(&self, error: String) {
        *lock(&self.0.error) = Some(error);
    }

    pub fn error(&self) -> Option<String> {
        lock(&self.0.error).clone()
    }

    pub fn tail(&self, count: usize) -> io::Result<Vec<HistoryRow>> {
        let writer = self.0.settled();
        let mut statement = writer.db.prepare("SELECT content FROM (SELECT id, content FROM lines ORDER BY id DESC LIMIT ?1) ORDER BY id").map_err(failure)?;
        decode_rows(&mut statement, [count.min(100_000) as i64])
    }

    pub fn flush(&self) {
        let writer = self.0.settled();
        if let Err(error) = writer.db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)") {
            self.record_error(error.to_string());
        }
    }
}

impl Archive {
    /// The writer, with everything handed over before this call committed.
    /// Taken in that order — writer, then queue — so commits keep the order
    /// rows were handed over in. Once one fails, nothing after it is written.
    fn settled(&self) -> std::sync::MutexGuard<'_, Writer> {
        let mut writer = lock(&self.writer);
        let mut waiting = lock(&self.queue.waiting);
        let Some(screen) = waiting.screen.take() else { return writer };
        let events = std::mem::take(&mut waiting.events);
        drop(waiting);
        if lock(&self.error).is_some() {
            return writer;
        }
        if let Err(error) = writer.append(events, &screen) {
            *lock(&self.error) = Some(error.to_string());
        }
        writer
    }
}

impl Drop for Archive {
    fn drop(&mut self) {
        drop(self.settled());
        lock(&self.queue.waiting).closed = true;
        self.queue.arrived.notify_one();
    }
}

/// The archive's thread. Holds the archive only while it commits, so the
/// last handle a consumer drops is what closes it.
fn commit_as_it_arrives(archive: &Weak<Archive>, queue: &Queue) {
    loop {
        let waiting = queue
            .arrived
            .wait_while(lock(&queue.waiting), |waiting| waiting.screen.is_none() && !waiting.closed)
            .expect("history lock poisoned");
        let closed = waiting.closed;
        drop(waiting);
        match archive.upgrade() {
            Some(archive) if !closed => drop(archive.settled()),
            _ => return,
        }
    }
}

fn open_existing(directory: &Path, readonly: bool) -> io::Result<Connection> {
    let flags =
        if readonly { OpenFlags::SQLITE_OPEN_READ_ONLY } else { OpenFlags::SQLITE_OPEN_READ_WRITE };
    let db =
        Connection::open_with_flags(directory.join("history.sqlite"), flags).map_err(failure)?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(failure)?;
    if version != VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsupported session history version",
        ));
    }
    Ok(db)
}

/// Read a bounded page by row ID (not OFFSET, which would scan older rows).
/// Returns the next ID with each row so callers can page through Unlimited
/// histories without loading or counting the whole archive. IDs describe the
/// current snapshot; a viewer must restart pagination after a clear/reflow.
pub fn read_history(
    directory: impl AsRef<Path>,
    after: i64,
    count: usize,
) -> io::Result<Vec<(i64, HistoryRow)>> {
    let db = open_existing(directory.as_ref(), true)?;
    let mut query = db
        .prepare("SELECT id, content FROM lines WHERE id > ?1 ORDER BY id LIMIT ?2")
        .map_err(failure)?;
    let rows = query
        .query_map(params![after, count.min(10_000) as i64], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
        })
        .map_err(failure)?;
    rows.map(|r| {
        let (id, data) = r.map_err(failure)?;
        Ok((id, serde_json::from_slice::<StoredRow>(&data)?.unpack()?))
    })
    .collect()
}

pub fn read_screen(directory: impl AsRef<Path>) -> io::Result<Vec<HistoryRow>> {
    let db = open_existing(directory.as_ref(), true)?;
    let data: Vec<u8> = db
        .query_row("SELECT CAST(content AS BLOB) FROM screen WHERE id = 1", [], |r| r.get(0))
        .map_err(failure)?;
    decode_screen(&data)
}

fn decode_rows(
    statement: &mut rusqlite::Statement<'_>,
    parameters: impl rusqlite::Params,
) -> io::Result<Vec<HistoryRow>> {
    let rows = statement.query_map(parameters, |r| r.get::<_, Vec<u8>>(0)).map_err(failure)?;
    rows.map(|r| serde_json::from_slice::<StoredRow>(&r.map_err(failure)?)?.unpack()).collect()
}

impl Writer {
    fn append(&mut self, events: Vec<HistoryEvent>, screen: &[HistoryRow]) -> io::Result<()> {
        let transaction = self.db.transaction().map_err(failure)?;
        {
            let mut insert = transaction
                .prepare_cached("INSERT INTO lines(content) VALUES (?1)")
                .map_err(failure)?;
            for event in events {
                match event {
                    HistoryEvent::Clear => {
                        transaction.execute("DELETE FROM lines", []).map_err(failure)?;
                    }
                    HistoryEvent::Truncate(count) => {
                        transaction.execute("DELETE FROM lines WHERE id IN (SELECT id FROM lines ORDER BY id DESC LIMIT ?1)", [count as i64]).map_err(failure)?;
                    }
                    HistoryEvent::Row(row) => {
                        insert
                            .execute([serde_json::to_vec(&StoredRow::from(&row))?])
                            .map_err(failure)?;
                    }
                }
            }
        }
        if let Some(limit) = self.limit {
            transaction.execute("DELETE FROM lines WHERE id <= COALESCE((SELECT id FROM lines ORDER BY id DESC LIMIT 1 OFFSET ?1), -1)", [limit.min(i64::MAX as u64) as i64]).map_err(failure)?;
        }
        transaction
            .execute("UPDATE screen SET content = ?1 WHERE id = 1", [encode_screen(screen)?])
            .map_err(failure)?;
        transaction.commit().map_err(failure)
    }
}

// Store style runs, not a copy of the same style for every terminal cell.
// Trailing default blanks are implied by `columns`, making idle screen
// checkpoints small while retaining coloured backgrounds and soft wraps.
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredRow {
    columns: u16,
    wrapped: bool,
    runs: Vec<StoredRun>,
}
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredRun {
    style: cordis_terminal::Style,
    glyphs: Vec<(String, u8)>,
}
impl From<&HistoryRow> for StoredRow {
    fn from(row: &HistoryRow) -> Self {
        let end = row
            .cells
            .iter()
            .rposition(|c| c.style != cordis_terminal::Style::default() || c.text != " ")
            .map_or(0, |i| i + 1);
        let mut runs: Vec<StoredRun> = Vec::new();
        for cell in &row.cells[..end] {
            if runs.last().is_none_or(|r| r.style != cell.style) {
                runs.push(StoredRun { style: cell.style, glyphs: Vec::new() });
            }
            runs.last_mut().unwrap().glyphs.push((cell.text.clone(), cell.width));
        }
        Self { columns: row.columns, wrapped: row.wrapped, runs }
    }
}
impl StoredRow {
    fn unpack(self) -> io::Result<HistoryRow> {
        let mut cells = Vec::new();
        let mut width = 0usize;
        for run in self.runs {
            for (text, w) in run.glyphs {
                if !(1..=2).contains(&w) || text.chars().any(char::is_control) {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid history cell"));
                }
                width += w as usize;
                if width > self.columns as usize {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Invalid history row width",
                    ));
                }
                cells.push(cordis_terminal::Cell { text, width: w, style: run.style });
            }
        }
        cells.extend((width..self.columns as usize).map(|_| cordis_terminal::Cell::blank()));
        Ok(HistoryRow { columns: self.columns, wrapped: self.wrapped, cells })
    }
}
fn encode_screen(rows: &[HistoryRow]) -> io::Result<Vec<u8>> {
    Ok(serde_json::to_vec(&rows.iter().map(StoredRow::from).collect::<Vec<_>>())?)
}
fn decode_screen(bytes: &[u8]) -> io::Result<Vec<HistoryRow>> {
    serde_json::from_slice::<Vec<StoredRow>>(bytes)?.into_iter().map(StoredRow::unpack).collect()
}
