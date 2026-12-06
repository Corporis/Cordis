//! What a Shortcut asks of the app, and what it is answered (Decisions/0037).
//!
//! The Apple services hold each request until the desktop takes it
//! (`takeIntents`) and answers it (`intentResult`): a command's output, a
//! file sent to a host, a file fetched from one. Nothing here dials; this
//! is the request read, checked and answered.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::destination::{self, Destination};

/// What a person is told when a login would have to ask them something
/// and nobody is looking: the app has to be opened for it.
pub fn open_cordis(place: &str) -> String {
    format!("Open Cordis to log in to {place}.")
}

/// One request, as the services hand it over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub id: String,
    pub host: Destination,
    pub job: Job,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    /// A command line run once, without a terminal; its output comes back.
    Run { command: String },
    /// A file on this device copied into `folder` on the host, under its
    /// own name. A file already there is not replaced.
    Upload { source: PathBuf, folder: String },
    /// A file on the host copied to this device, into `into`.
    Download { path: String, into: PathBuf },
}

/// What a request came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The command ran: what it printed, and how it ended.
    Output { stdout: String, stderr: String, status: Option<i32> },
    /// The file is on the host, at this path.
    Sent { path: String },
    /// The file is on this device, at this path.
    Fetched { file: PathBuf },
}

/// The requests in `value`, each read or refused: a refusal carries its id,
/// so the Shortcut that sent it hears why.
pub fn requests(value: &Value) -> Vec<Result<Request, (String, String)>> {
    value.as_array().map(Vec::as_slice).unwrap_or_default().iter().map(request).collect()
}

fn request(value: &Value) -> Result<Request, (String, String)> {
    let text = |name: &str| value[name].as_str().map(str::trim).filter(|text| !text.is_empty());
    let id = text("id").ok_or_else(|| (String::new(), "No request id.".to_owned()))?.to_owned();
    let refuse = |reason: &str| (id.clone(), reason.to_owned());
    let host = text("host").and_then(destination::named).ok_or_else(|| refuse("No host."))?;
    let job = match text("kind") {
        Some("run") => {
            Job::Run { command: text("command").ok_or_else(|| refuse("No command."))?.to_owned() }
        }
        Some("upload") => Job::Upload {
            source: text("file").map(PathBuf::from).ok_or_else(|| refuse("No file."))?,
            folder: text("folder").unwrap_or(".").to_owned(),
        },
        Some("download") => Job::Download {
            path: text("path").ok_or_else(|| refuse("No path."))?.to_owned(),
            into: text("into").map(PathBuf::from).ok_or_else(|| refuse("No folder."))?,
        },
        _ => return Err(refuse("Not something Cordis does.")),
    };
    Ok(Request { id, host, job })
}

/// Where an upload of `source` lands in `folder`: the file's own name,
/// under the folder as the person wrote it (relative is the home's).
pub fn upload_path(source: &std::path::Path, folder: &str) -> Option<String> {
    let name = source.file_name()?.to_str()?;
    let folder = folder.trim().trim_end_matches('/');
    Some(match folder {
        "" | "." => name.to_owned(),
        "~" => name.to_owned(),
        folder => format!("{}/{name}", folder.strip_prefix("~/").unwrap_or(folder)),
    })
}

/// Where a download of `path` lands in `into`: the file's own name.
pub fn download_path(path: &str, into: &std::path::Path) -> Option<PathBuf> {
    let name = path.trim_end_matches('/').rsplit('/').next().filter(|name| !name.is_empty())?;
    (name != "." && name != "..").then(|| into.join(name))
}

/// The answer to `id`, as the services take it (`intentResult`).
pub fn answer(id: &str, outcome: Result<Answer, String>) -> Value {
    match outcome {
        Ok(Answer::Output { stdout, stderr, status }) => json!({
            "action": "intentResult", "id": id,
            "value": { "stdout": stdout, "stderr": stderr, "status": status },
        }),
        Ok(Answer::Sent { path }) => {
            json!({ "action": "intentResult", "id": id, "value": { "path": path } })
        }
        Ok(Answer::Fetched { file }) => json!({
            "action": "intentResult", "id": id,
            "value": { "file": file.to_string_lossy() },
        }),
        Err(error) => json!({ "action": "intentResult", "id": id, "error": error }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_read_or_refused_with_its_id() {
        let read = requests(&json!([
            {"id": "1", "kind": "run", "host": "ada@lab", "command": " uptime "},
            {"id": "2", "kind": "upload", "host": "lab", "file": "/tmp/a.txt"},
            {"id": "3", "kind": "download", "host": "lab:2222", "path": "logs/x.log", "into": "/tmp/in"},
            {"id": "4", "kind": "run", "host": "lab"},
            {"id": "5", "kind": "dance", "host": "lab"},
            {"kind": "run"},
        ]));
        let Ok(first) = &read[0] else { panic!("{:?}", read[0]) };
        assert_eq!(first.host.user.as_deref(), Some("ada"));
        assert_eq!(first.job, Job::Run { command: "uptime".into() });
        let Ok(second) = &read[1] else { panic!() };
        assert_eq!(second.job, Job::Upload { source: "/tmp/a.txt".into(), folder: ".".into() });
        let Ok(third) = &read[2] else { panic!() };
        assert_eq!(third.host.port, Some(2222));
        assert_eq!(read[3], Err(("4".into(), "No command.".into())));
        assert_eq!(read[4], Err(("5".into(), "Not something Cordis does.".into())));
        assert_eq!(read[5], Err((String::new(), "No request id.".into())));
    }

    #[test]
    fn a_file_keeps_its_name_where_it_lands() {
        let source = std::path::Path::new("/private/var/tmp/report.pdf");
        assert_eq!(upload_path(source, ".").as_deref(), Some("report.pdf"));
        assert_eq!(upload_path(source, "~/inbox/").as_deref(), Some("inbox/report.pdf"));
        assert_eq!(upload_path(source, "/srv/drop").as_deref(), Some("/srv/drop/report.pdf"));
        let into = std::path::Path::new("/tmp/in");
        assert_eq!(download_path("logs/run.log", into), Some(into.join("run.log")));
        assert_eq!(download_path("..", into), None);
        assert_eq!(download_path("/", into), None);
    }

    #[test]
    fn an_answer_carries_its_id_and_either_a_value_or_an_error() {
        let ran = Answer::Output { stdout: "up".into(), stderr: String::new(), status: Some(0) };
        let value = answer("7", Ok(ran));
        assert_eq!(value["id"], "7");
        assert_eq!(value["value"]["status"], 0);
        assert_eq!(answer("8", Err("No such host.".into()))["error"], "No such host.");
    }
}
