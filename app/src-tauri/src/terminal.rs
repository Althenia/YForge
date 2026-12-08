use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use portable_pty::{native_pty_system, Child, ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde::Serialize;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Manager, Runtime, State};
use yforge_core::{load_settings, ErrorKind, ErrorPayload};

use crate::DataDir;

const MAX_SESSIONS: usize = 16;
const READ_CHUNK: usize = 64 * 1024;
const DEFAULT_SHELL: &str = "/bin/zsh";

#[derive(Clone, Serialize)]
pub struct TerminalExit {
    pub code: Option<u32>,
}

struct Session {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.killer.kill();
    }
}

#[derive(Default)]
pub struct Terminals(Arc<Mutex<HashMap<String, Session>>>);

fn invalid(message: impl Into<String>) -> ErrorPayload {
    ErrorPayload {
        kind: ErrorKind::InvalidRequest,
        message: message.into(),
        output: None,
    }
}

fn internal(context: &str, error: impl std::fmt::Display) -> ErrorPayload {
    ErrorPayload::internal(format!("{context}: {error}"))
}

pub fn shell_command(
    configured: &str,
    login_shell: Option<&str>,
) -> Result<(String, Vec<String>), ErrorPayload> {
    let configured = configured.trim();
    if configured.is_empty() {
        let shell = login_shell
            .map(str::trim)
            .filter(|shell| !shell.is_empty())
            .unwrap_or(DEFAULT_SHELL);
        return Ok((shell.to_owned(), vec!["-l".to_owned()]));
    }
    let mut words = shlex::split(configured)
        .filter(|words| !words.is_empty())
        .ok_or_else(|| invalid("The terminal shell command has invalid quoting"))?;
    let program = words.remove(0);
    Ok((program, words))
}

fn size(cols: u16, rows: u16) -> Result<PtySize, ErrorPayload> {
    if cols == 0 || rows == 0 {
        return Err(invalid(
            "The terminal needs at least one column and one row",
        ));
    }
    Ok(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    })
}

struct Spawned {
    session: Session,
    reader: Box<dyn Read + Send>,
    child: Box<dyn Child + Send + Sync>,
}

fn spawn(
    root: &Path,
    program: &str,
    args: &[String],
    pty_size: PtySize,
) -> Result<Spawned, ErrorPayload> {
    let pair = native_pty_system()
        .openpty(pty_size)
        .map_err(|error| internal("Could not open a terminal", error))?;
    let mut command = CommandBuilder::new(program);
    command.args(args);
    command.cwd(root);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    command.env("TERM_PROGRAM", "YForge");
    if std::env::var_os("LANG").is_none() {
        command.env("LANG", "en_US.UTF-8");
    }
    let child = pair
        .slave
        .spawn_command(command)
        .map_err(|error| internal(&format!("Could not start {program}"), error))?;
    drop(pair.slave);
    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|error| internal("Could not read the terminal", error))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|error| internal("Could not write to the terminal", error))?;
    let killer = child.clone_killer();
    Ok(Spawned {
        session: Session {
            master: pair.master,
            writer,
            killer,
        },
        reader,
        child,
    })
}

#[tauri::command]
pub async fn terminal_start<R: Runtime>(
    app: AppHandle<R>,
    terminals: State<'_, Terminals>,
    path: String,
    cols: u16,
    rows: u16,
    output: Channel<InvokeResponseBody>,
    exit: Channel<TerminalExit>,
) -> Result<String, ErrorPayload> {
    let root = Path::new(&path);
    if !root.is_dir() {
        return Err(invalid(format!("There is no folder at {path}")));
    }
    let settings = load_settings(&app.state::<DataDir>().0)?;
    let login_shell = std::env::var("SHELL").ok();
    let (program, args) = shell_command(&settings.terminal_shell, login_shell.as_deref())?;
    let pty_size = size(cols, rows)?;
    let sessions = Arc::clone(&terminals.0);
    if sessions
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .len()
        >= MAX_SESSIONS
    {
        return Err(invalid("Close a terminal before starting another one"));
    }
    let Spawned {
        session,
        mut reader,
        mut child,
    } = spawn(root, &program, &args, pty_size)?;
    let id = uuid::Uuid::new_v4().to_string();
    sessions
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(id.clone(), session);
    let owner = id.clone();
    thread::spawn(move || {
        let mut buffer = vec![0; READ_CHUNK];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    if output
                        .send(InvokeResponseBody::Raw(buffer[..count].to_vec()))
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
        let code = child.wait().ok().map(|status| status.exit_code());
        sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&owner);
        let _ = exit.send(TerminalExit { code });
    });
    Ok(id)
}

fn with_session<T>(
    terminals: &Terminals,
    id: &str,
    run: impl FnOnce(&mut Session) -> Result<T, ErrorPayload>,
) -> Result<T, ErrorPayload> {
    let mut sessions = terminals.0.lock().unwrap_or_else(PoisonError::into_inner);
    let session = sessions
        .get_mut(id)
        .ok_or_else(|| invalid("This terminal has exited"))?;
    run(session)
}

#[tauri::command]
pub async fn terminal_write(
    terminals: State<'_, Terminals>,
    id: String,
    data: String,
) -> Result<(), ErrorPayload> {
    with_session(&terminals, &id, |session| {
        session
            .writer
            .write_all(data.as_bytes())
            .and_then(|()| session.writer.flush())
            .map_err(|error| internal("Could not write to the terminal", error))
    })
}

#[tauri::command]
pub async fn terminal_resize(
    terminals: State<'_, Terminals>,
    id: String,
    cols: u16,
    rows: u16,
) -> Result<(), ErrorPayload> {
    let pty_size = size(cols, rows)?;
    with_session(&terminals, &id, |session| {
        session
            .master
            .resize(pty_size)
            .map_err(|error| internal("Could not resize the terminal", error))
    })
}

#[tauri::command]
pub async fn terminal_stop(
    terminals: State<'_, Terminals>,
    id: String,
) -> Result<(), ErrorPayload> {
    terminals
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_setting_starts_the_login_shell_as_a_login_shell() {
        assert_eq!(
            shell_command("  ", Some("/opt/homebrew/bin/fish")).unwrap(),
            ("/opt/homebrew/bin/fish".to_owned(), vec!["-l".to_owned()])
        );
        assert_eq!(
            shell_command("", None).unwrap(),
            ("/bin/zsh".to_owned(), vec!["-l".to_owned()])
        );
        assert_eq!(
            shell_command("", Some(" ")).unwrap(),
            ("/bin/zsh".to_owned(), vec!["-l".to_owned()])
        );
    }

    #[test]
    fn a_configured_shell_runs_exactly_as_written_with_its_quoted_arguments() {
        assert_eq!(
            shell_command("/bin/bash --login -o 'vi mode'", Some("/bin/zsh")).unwrap(),
            (
                "/bin/bash".to_owned(),
                vec!["--login".to_owned(), "-o".to_owned(), "vi mode".to_owned()]
            )
        );
    }

    #[test]
    fn a_configured_shell_with_broken_quoting_is_refused() {
        let error = shell_command("/bin/bash 'open", None).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidRequest);
        assert!(error.message.contains("invalid quoting"));
    }

    #[test]
    fn a_shell_runs_in_the_repository_folder_and_reports_its_exit_code() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let Spawned {
            session,
            mut reader,
            mut child,
        } = spawn(
            &root,
            "/bin/sh",
            &["-c".to_owned(), "pwd; exit 3".to_owned()],
            size(80, 24).unwrap(),
        )
        .unwrap();
        let waited = thread::spawn(move || child.wait().unwrap().exit_code());
        let mut text = Vec::new();
        let mut buffer = [0; 1024];
        while let Ok(count) = reader.read(&mut buffer) {
            if count == 0 {
                break;
            }
            text.extend_from_slice(&buffer[..count]);
            if String::from_utf8_lossy(&text).contains(root.to_str().unwrap()) {
                break;
            }
        }
        assert!(String::from_utf8_lossy(&text).contains(root.to_str().unwrap()));
        assert_eq!(waited.join().unwrap(), 3);
        drop(session);
    }

    #[test]
    fn a_terminal_needs_a_visible_size() {
        assert!(size(0, 24).is_err());
        assert!(size(80, 0).is_err());
        assert_eq!(size(80, 24).unwrap().cols, 80);
    }
}
