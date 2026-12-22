//! Runs a program as the person who is logged in, and reads what it prints.
//!
//! The installed host has system rights, and programs such as Steam must not
//! get those.

use std::fs::File;
use std::io::Read;
use std::mem::{size_of, zeroed};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows_sys::Win32::System::Pipes::{CreatePipe, PeekNamedPipe};
use windows_sys::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSQueryUserToken};
use windows_sys::Win32::System::Threading::*;

/// The person's rights, or None when this program already runs as them.
fn token() -> Result<Option<OwnedHandle>> {
    unsafe {
        let (mut session, mut token) = (0, null_mut());
        ProcessIdToSessionId(GetCurrentProcessId(), &mut session);
        if WTSQueryUserToken(session, &mut token) != 0 {
            return Ok(Some(OwnedHandle::from_raw_handle(token)));
        }
        match GetLastError() {
            // Only the system may ask, so this is not the installed host.
            ERROR_PRIVILEGE_NOT_HELD => Ok(None),
            ERROR_NO_TOKEN => bail!(NotLoggedIn),
            _ => Err(std::io::Error::last_os_error().into()),
        }
    }
}

#[derive(Debug)]
pub struct NotLoggedIn;

impl std::fmt::Display for NotLoggedIn {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("nobody is logged in to Windows")
    }
}

impl std::error::Error for NotLoggedIn {}

fn check(ok: BOOL) -> Result<()> {
    if ok == 0 {
        bail!(std::io::Error::last_os_error());
    }
    Ok(())
}

pub fn run(command: &str, limit: Duration) -> Result<String> {
    let token = token()?;
    let mut line: Vec<u16> = command.encode_utf16().chain([0]).collect();
    let mut desktop: Vec<u16> = "winsta0\\default\0".encode_utf16().collect();
    unsafe {
        let inherit = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: null_mut(),
            bInheritHandle: 1,
        };
        let (mut read, mut write) = (null_mut(), null_mut());
        check(CreatePipe(&mut read, &mut write, &inherit, 0))?;
        let (mut read, write) = (File::from_raw_handle(read), OwnedHandle::from_raw_handle(write));
        check(SetHandleInformation(read.as_raw_handle(), HANDLE_FLAG_INHERIT, 0))?;

        let mut startup: STARTUPINFOW = zeroed();
        startup.cb = size_of::<STARTUPINFOW>() as u32;
        startup.lpDesktop = desktop.as_mut_ptr();
        startup.dwFlags = STARTF_USESTDHANDLES;
        startup.hStdInput = INVALID_HANDLE_VALUE;
        startup.hStdOutput = write.as_raw_handle();
        startup.hStdError = write.as_raw_handle();

        // Programs look in the person's own folders, which come from here.
        let mut environment = null_mut();
        if let Some(token) = &token {
            check(CreateEnvironmentBlock(&mut environment, token.as_raw_handle(), 0))?;
        }
        let mut started: PROCESS_INFORMATION = zeroed();
        let mut create = |flags| {
            let flags = flags | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT;
            let (line, info) = (line.as_mut_ptr(), &mut started);
            check(match &token {
                Some(token) => CreateProcessAsUserW(
                    token.as_raw_handle(),
                    null(),
                    line,
                    null(),
                    null(),
                    1,
                    flags,
                    environment,
                    null(),
                    &startup,
                    info,
                ),
                None => CreateProcessW(null(), line, null(), null(), 1, flags, null(), null(), &startup, info),
            })
        };
        // Steam must keep running when the host restarts. Leaving our group of
        // processes can be forbidden when something else started the host.
        let created = create(CREATE_BREAKAWAY_FROM_JOB).or_else(|_| create(0));
        if !environment.is_null() {
            DestroyEnvironmentBlock(environment);
        }
        created?;
        drop(write);
        CloseHandle(started.hThread);
        let process = OwnedHandle::from_raw_handle(started.hProcess);
        if WaitForSingleObject(process.as_raw_handle(), limit.as_millis() as u32) != WAIT_OBJECT_0 {
            TerminateProcess(process.as_raw_handle(), 1);
            return Err(anyhow!("it took too long"));
        }
        // Programs it started may keep the pipe open, so this can't read to
        // the end. The answer is one line, which fits in the pipe.
        let mut waiting = 0;
        if PeekNamedPipe(read.as_raw_handle(), null_mut(), 0, null_mut(), &mut waiting, null_mut()) == 0 {
            return Ok(String::new());
        }
        let mut output = vec![0; waiting as usize];
        read.read_exact(&mut output)?;
        Ok(String::from_utf8_lossy(&output).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_output_and_stops_what_takes_too_long() {
        assert_eq!(run("cmd /c echo hej", Duration::from_secs(20)).unwrap().trim(), "hej");
        assert!(run("cmd /c exit 1", Duration::from_secs(20)).unwrap().is_empty());
        assert!(run("ping -n 30 127.0.0.1", Duration::from_millis(300)).is_err());
    }
}
