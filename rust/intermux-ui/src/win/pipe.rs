//! A client of the engine's all-users named pipe: one request per connection.

use super::wide;
use crate::wincore::engine_api::{
    CLIENT_ACCESS, MAX_REPLY, PIPE_NAME, parse_response, request_line,
};
use crate::wincore::protocol::BridgeError;
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::io::{FromRawHandle, RawHandle};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Pipes::WaitNamedPipeW;
use windows::core::PCWSTR;

const BUSY_WAIT_MS: u32 = 2000;

fn unavailable(message: &str) -> BridgeError {
    BridgeError::new("engine_unavailable", message)
}

fn open() -> Result<File, BridgeError> {
    let name = wide(PIPE_NAME);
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
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        };
        match opened {
            Ok(handle) => {
                // SAFETY: the handle is new, owned here and handed to the File.
                return Ok(unsafe { File::from_raw_handle(handle.0 as RawHandle) });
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

/// Sends `action` and returns the reply's data, or the engine's error.
pub fn call(action: &str, params: Value) -> Result<Value, BridgeError> {
    let mut pipe = open()?;
    pipe.write_all(&request_line(action, params)).map_err(|e| {
        unavailable(&format!(
            "The InterMux engine did not accept the request: {e}"
        ))
    })?;
    let mut line = Vec::new();
    BufReader::new(Read::by_ref(&mut pipe).take(MAX_REPLY as u64 + 1))
        .read_until(b'\n', &mut line)
        .map_err(|e| unavailable(&format!("The InterMux engine stopped answering: {e}")))?;
    if line.is_empty() || line.len() > MAX_REPLY {
        return Err(unavailable("The InterMux engine sent no usable reply."));
    }
    parse_response(&line).map_err(BridgeError::from)
}
