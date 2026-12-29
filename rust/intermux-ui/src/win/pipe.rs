//! A client of the engine's all-users named pipe: one request per connection.

use super::{Handle, security, wide};
use crate::wincore::engine_api::{
    CLIENT_ACCESS, MAX_REPLY, PIPE_NAME, parse_response, request_line,
};
use crate::wincore::protocol::BridgeError;
use crate::wincore::trust::{answer_time, is_trusted_owner};
use serde_json::Value;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_PIPE_BUSY,
};
use windows::Win32::Security::Authorization::SE_KERNEL_OBJECT;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::WaitNamedPipeW;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::PCWSTR;

const BUSY_WAIT_MS: u32 = 2000;

fn unavailable(message: &str) -> BridgeError {
    BridgeError::new("engine_unavailable", message)
}

/// Not `engine_unavailable`: the bridge sends a request that got no engine a second time, and this
/// one may have been carried out.
fn too_slow() -> BridgeError {
    BridgeError::new("engine_timeout", "The InterMux engine did not answer.")
}

struct Pipe {
    handle: Handle,
    event: Handle,
}

/// Opens the pipe, and looks at its owner before anything is sent.
fn open(name: &str) -> Result<Pipe, BridgeError> {
    let name = wide(name);
    for attempt in 0..3 {
        // SAFETY: `name` outlives the call. The access mask is exactly FILE_GENERIC_READ |
        // FILE_WRITE_DATA | FILE_WRITE_ATTRIBUTES; the pipe's ACL refuses GENERIC_WRITE.
        let opened = unsafe {
            CreateFileW(
                PCWSTR(name.as_ptr()),
                CLIENT_ACCESS,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                // The service may see who is asking, but not act as this user.
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                None,
            )
        };
        match opened {
            Ok(handle) => {
                let handle = Handle(handle);
                let owner = security::owner(handle.0, SE_KERNEL_OBJECT);
                if !owner.is_some_and(|sid| is_trusted_owner(&sid)) {
                    return Err(BridgeError::new(
                        "engine_not_trusted",
                        "Another program answers in place of the InterMux engine, so InterMux does not talk to it. Restart the PC. If that does not help, set up InterMux again.",
                    ));
                }
                // SAFETY: a plain event without a name; it is closed by `Handle`.
                let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
                    .map_err(|e| unavailable(&format!("Could not wait for the engine: {e}")))?;
                return Ok(Pipe {
                    handle,
                    event: Handle(event),
                });
            }
            Err(error) if error.code() == ERROR_PIPE_BUSY.to_hresult() && attempt < 2 => {
                // SAFETY: `name` is NUL terminated.
                let _ = unsafe { WaitNamedPipeW(PCWSTR(name.as_ptr()), BUSY_WAIT_MS) };
            }
            Err(error) if error.code() == ERROR_FILE_NOT_FOUND.to_hresult() => {
                return Err(unavailable("The InterMux engine is not running."));
            }
            Err(error) => {
                return Err(unavailable(&format!(
                    "Could not reach the InterMux engine: {error}"
                )));
            }
        }
    }
    Err(unavailable("The InterMux engine is busy."))
}

impl Pipe {
    /// Runs one read or write and waits for it until `deadline`. `None` when the time was up.
    fn run(
        &self,
        deadline: Instant,
        start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>,
    ) -> windows::core::Result<Option<usize>> {
        let mut state = OVERLAPPED {
            hEvent: self.event.0,
            ..Default::default()
        };
        if let Err(error) = start(&mut state)
            && error.code() != ERROR_IO_PENDING.to_hresult()
        {
            return Err(error);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        // SAFETY: the event is open. Windows writes to `state` and to the caller's buffer until the
        // operation is over, so this function always waits for that before it returns.
        unsafe {
            let waited = WaitForSingleObject(self.event.0, left.as_millis() as u32);
            let late = waited.0 != 0;
            if late {
                let _ = CancelIoEx(self.handle.0, Some(&state));
            }
            let mut count = 0u32;
            match GetOverlappedResult(self.handle.0, &state, &mut count, true) {
                Ok(()) => Ok(Some(count as usize)),
                Err(_) if late => Ok(None),
                Err(error) => Err(error),
            }
        }
    }

    fn write(&self, mut data: &[u8], deadline: Instant) -> Result<(), BridgeError> {
        while !data.is_empty() {
            // SAFETY: `data` and the state outlive the operation, see `run`.
            let written = self.run(deadline, |state| unsafe {
                WriteFile(self.handle.0, Some(data), None, Some(state))
            });
            match written {
                Ok(Some(count)) if count > 0 => data = &data[count..],
                Ok(Some(_)) => return Err(unavailable("The InterMux engine took no request.")),
                Ok(None) => return Err(too_slow()),
                Err(error) => {
                    return Err(unavailable(&format!(
                        "The InterMux engine did not accept the request: {error}"
                    )));
                }
            }
        }
        Ok(())
    }

    fn read_line(&self, deadline: Instant) -> Result<Vec<u8>, BridgeError> {
        let mut line = Vec::new();
        let mut buffer = vec![0u8; 64 * 1024];
        while line.last() != Some(&b'\n') && line.len() <= MAX_REPLY {
            // SAFETY: `buffer` and the state outlive the operation, see `run`.
            let read = self.run(deadline, |state| unsafe {
                ReadFile(self.handle.0, Some(&mut buffer), None, Some(state))
            });
            match read {
                Ok(Some(0)) => break,
                Ok(Some(count)) => line.extend_from_slice(&buffer[..count]),
                Ok(None) => return Err(too_slow()),
                Err(error) if error.code() == ERROR_BROKEN_PIPE.to_hresult() => break,
                Err(error) => {
                    return Err(unavailable(&format!(
                        "The InterMux engine stopped answering: {error}"
                    )));
                }
            }
        }
        if line.is_empty() || line.len() > MAX_REPLY {
            return Err(unavailable("The InterMux engine sent no usable reply."));
        }
        Ok(line)
    }
}

/// Sends `action` and returns the reply's data, or the engine's error.
pub fn call(action: &str, params: Value) -> Result<Value, BridgeError> {
    call_at(PIPE_NAME, action, params, answer_time(action))
}

fn call_at(name: &str, action: &str, params: Value, time: Duration) -> Result<Value, BridgeError> {
    let pipe = open(name)?;
    let deadline = Instant::now() + time;
    pipe.write(&request_line(action, params), deadline)?;
    parse_response(&pipe.read_line(deadline)?).map_err(BridgeError::from)
}

/// These need Windows, and a user with administrator rights such as GitHub's runner for the
/// trusted pipe.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::security::Descriptor;
    use crate::win::token;
    use serde_json::json;
    use std::fs::File;
    use std::io::{BufRead, BufReader, Write};
    use std::os::windows::io::{FromRawHandle, RawHandle};
    use windows::Win32::Security::SECURITY_ATTRIBUTES;
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    };

    fn pipe_name(test: &str) -> String {
        format!(r"\\.\pipe\intermux-ui-test-{}-{test}", std::process::id())
    }

    /// A pipe with one instance and the owner that `sddl` names.
    fn serve(name: &str, sddl: &str) -> File {
        let descriptor = Descriptor::from_sddl(sddl).unwrap();
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.pointer().0,
            bInheritHandle: false.into(),
        };
        let name = wide(name);
        // SAFETY: the name, the attributes and the descriptor live through the call; the new
        // handle is handed to the File.
        unsafe {
            let handle = CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                65536,
                65536,
                0,
                Some(&attributes),
            );
            assert!(
                !handle.is_invalid(),
                "{}",
                windows::core::Error::from_thread()
            );
            File::from_raw_handle(handle.0 as RawHandle)
        }
    }

    fn accept(server: &File) {
        use std::os::windows::io::AsRawHandle;
        // SAFETY: the handle belongs to `server`; a client that is there already is an error here.
        let _ = unsafe {
            ConnectNamedPipe(
                windows::Win32::Foundation::HANDLE(server.as_raw_handle()),
                None,
            )
        };
    }

    #[test]
    fn a_pipe_of_another_user_is_not_asked() {
        let sid = token::current_user_sid().unwrap();
        let name = pipe_name("user");
        let server = serve(&name, &format!("O:{sid}D:P(A;;GA;;;WD)"));
        let watch = std::thread::spawn(move || {
            accept(&server);
            let mut said = String::new();
            let _ = BufReader::new(&server).read_line(&mut said);
            said
        });
        let error = call_at(&name, "ping", json!({}), Duration::from_secs(5)).unwrap_err();
        assert_eq!(error.code, "engine_not_trusted");
        assert_eq!(watch.join().unwrap(), "", "something was sent to it");
    }

    #[test]
    fn a_pipe_of_the_administrators_is_asked_and_may_not_keep_us_waiting() {
        if !token::is_elevated() {
            return;
        }
        let name = pipe_name("admin");
        let server = serve(&name, "O:BAD:P(A;;GA;;;WD)");
        let answer = std::thread::spawn(move || {
            accept(&server);
            let mut said = String::new();
            BufReader::new(&server).read_line(&mut said).unwrap();
            // Longer than one read.
            let text = "x".repeat(200_000);
            (&server)
                .write_all(format!("{{\"ok\":true,\"data\":\"{text}\"}}\n").as_bytes())
                .unwrap();
            let mut rest = String::new();
            let _ = BufReader::new(&server).read_line(&mut rest);
            said
        });
        let reply = call_at(&name, "ping", json!({}), Duration::from_secs(10)).unwrap();
        assert_eq!(reply.as_str().map(str::len), Some(200_000));
        assert!(answer.join().unwrap().contains("ping"));

        let name = pipe_name("silent");
        let server = serve(&name, "O:BAD:P(A;;GA;;;WD)");
        let started = Instant::now();
        let error = call_at(&name, "ping", json!({}), Duration::from_millis(300)).unwrap_err();
        assert_eq!(error.code, "engine_timeout");
        assert!(started.elapsed() < Duration::from_secs(5));
        drop(server);
    }
}
