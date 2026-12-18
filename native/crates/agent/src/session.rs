use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const VERSION: u32 = 1;
const MAX_ID_BYTES: usize = 128;
const MAX_TITLE_BYTES: usize = 512;
const MAX_MESSAGES: usize = 10_000;
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub title: String,
    pub messages: Vec<serde_json::Value>,
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    version: u32,
    session: Session,
}

#[derive(Serialize)]
struct EnvelopeRef<'a> {
    version: u32,
    session: &'a Session,
}

fn safe_id(id: &str) -> io::Result<()> {
    let ok = !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !ok {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid session id",
        ));
    }
    Ok(())
}

fn validate(s: &Session) -> io::Result<()> {
    if s.title.len() > MAX_TITLE_BYTES
        || s.title.chars().any(char::is_control)
        || s.messages.len() > MAX_MESSAGES
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "session exceeds bounds",
        ));
    }
    Ok(())
}

fn path_for(root: &Path, id: &str) -> io::Result<PathBuf> {
    safe_id(id)?;
    Ok(root.join(format!("{id}.json")))
}

pub fn save(root: &Path, id: &str, session: &Session) -> io::Result<()> {
    let path = path_for(root, id)?;
    validate(session)?;
    fs::create_dir_all(root)?;
    let data = serde_json::to_vec(&EnvelopeRef {
        version: VERSION,
        session,
    })
    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if data.len() as u64 > MAX_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "session too large",
        ));
    }
    let tmp = root.join(format!(
        ".{id}.{}.{}.tmp",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let mut created = false;
    let result: io::Result<()> = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        created = true;
        file.write_all(&data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, &path)?;
        Ok(())
    })();
    if result.is_err() && created {
        let _ = fs::remove_file(&tmp);
    }
    result
}

pub fn load(root: &Path, id: &str) -> io::Result<Session> {
    let path = path_for(root, id)?;
    if fs::metadata(&path)?.len() > MAX_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "session too large",
        ));
    }
    let env: Envelope = serde_json::from_slice(&fs::read(&path)?)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if env.version != VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported session version",
        ));
    }
    validate(&env.session)?;
    Ok(env.session)
}

#[cfg(test)]
mod tests {
    use super::*;

    static NEXT: AtomicU64 = AtomicU64::new(0);
    fn temp_root() -> PathBuf {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("rc-agent-session-{}-{n}", std::process::id()))
    }
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn saves_and_loads_with_safe_id() {
        let root = temp_root();
        let _clean = Cleanup(root.clone());
        let session = Session {
            title: "hello".into(),
            messages: vec![serde_json::json!({"role":"user","content":"hi"})],
        };
        save(&root, "abc-123", &session).unwrap();
        assert_eq!(load(&root, "abc-123").unwrap(), session);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(root.join("abc-123.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn rejects_bad_ids_and_corrupt_files() {
        let root = temp_root();
        let _clean = Cleanup(root.clone());
        let session = Session {
            title: "t".into(),
            messages: vec![],
        };
        for id in ["", ".", "..", "a/b", "a\\b", "a.b", "a..b", "x\0y"] {
            assert!(save(&root, id, &session).is_err(), "id {id:?} accepted");
        }
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("bad.json"), b"{not json").unwrap();
        assert_eq!(
            load(&root, "bad").unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        fs::write(
            root.join("future.json"),
            br#"{"version":99,"session":{"title":"","messages":[]}}"#,
        )
        .unwrap();
        assert_eq!(
            load(&root, "future").unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
