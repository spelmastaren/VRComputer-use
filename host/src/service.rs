//! The Windows service, which makes the host work from the login screen, before
//! anyone has logged in. A computer started by the SwitchBot stops there.
//!
//! Services can't see the screen. So the service starts the host inside the
//! session that is on the screen, and again when Windows changes session.

use std::ffi::OsString;
use std::mem::{size_of, zeroed};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use windows_service::service::{
    ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl, ServiceExitCode, ServiceInfo,
    ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Security::*;
use windows_sys::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
use windows_sys::Win32::System::Threading::*;

use crate::app::data_dirs;
use crate::steamvr::SCRIPT;
use crate::store::write_atomic;

const NAME: &str = "VRComputerUseHost";
const FIREWALL_RULE: &str = "VR Computer Use";
const NO_SESSION: u32 = u32::MAX;

define_windows_service!(ffi_main, service_main);

pub fn run() -> Result<()> {
    Ok(service_dispatcher::start(NAME, ffi_main)?)
}

fn service_main(_: Vec<OsString>) {
    // There is no window or console to report to.
    let _ = supervise();
}

fn supervise() -> Result<()> {
    let (stop, stopped) = mpsc::channel();
    let control = service_control_handler::register(NAME, move |event| match event {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = stop.send(());
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })?;
    let report = |state| {
        control.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::ZERO,
            process_id: None,
        })
    };
    report(ServiceState::Running)?;
    let mut host: Option<Host> = None;
    loop {
        let session = unsafe { WTSGetActiveConsoleSessionId() };
        if host.as_ref().is_none_or(|h| h.session != session || h.has_exited()) {
            // Stops the old one first, since both would want the same ports.
            drop(host.take());
            if session != NO_SESSION {
                host = Host::start(session).ok();
            }
        }
        if stopped.recv_timeout(Duration::from_secs(1)) != Err(mpsc::RecvTimeoutError::Timeout) {
            break;
        }
    }
    drop(host);
    report(ServiceState::Stopped)?;
    Ok(())
}

struct Host {
    process: HANDLE,
    session: u32,
}

impl Host {
    fn start(session: u32) -> Result<Self> {
        let exe = std::env::current_exe()?;
        let mut command: Vec<u16> = format!("\"{}\" run --service-data\0", exe.display()).encode_utf16().collect();
        let mut desktop: Vec<u16> = "winsta0\\default\0".encode_utf16().collect();
        unsafe {
            let (mut own, mut token) = (null_mut(), null_mut());
            check(OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE, &mut own))?;
            let copied =
                check(DuplicateTokenEx(own, TOKEN_ALL_ACCESS, null(), SecurityImpersonation, TokenPrimary, &mut token));
            CloseHandle(own);
            copied?;
            let mut started: PROCESS_INFORMATION = zeroed();
            let result =
                check(SetTokenInformation(token, TokenSessionId, (&raw const session).cast(), size_of::<u32>() as u32))
                    .and_then(|()| {
                        let mut startup: STARTUPINFOW = zeroed();
                        startup.cb = size_of::<STARTUPINFOW>() as u32;
                        startup.lpDesktop = desktop.as_mut_ptr();
                        check(CreateProcessAsUserW(
                            token,
                            null(),
                            command.as_mut_ptr(),
                            null(),
                            null(),
                            0,
                            CREATE_NO_WINDOW,
                            null(),
                            null(),
                            &startup,
                            &mut started,
                        ))
                    });
            CloseHandle(token);
            result?;
            CloseHandle(started.hThread);
            Ok(Self { process: started.hProcess, session })
        }
    }

    fn has_exited(&self) -> bool {
        unsafe { WaitForSingleObject(self.process, 0) == 0 }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        unsafe {
            TerminateProcess(self.process, 0);
            WaitForSingleObject(self.process, 5000);
            CloseHandle(self.process);
        }
    }
}

fn check(ok: i32) -> Result<()> {
    ensure!(ok != 0, "{}", std::io::Error::last_os_error());
    Ok(())
}

fn tool(program: &str, arguments: &[&str]) -> Result<()> {
    let output = Command::new(program).args(arguments).output().with_context(|| format!("running {program}"))?;
    if !output.status.success() {
        bail!("{program} {}: {}", arguments.join(" "), String::from_utf8_lossy(&output.stdout).trim());
    }
    Ok(())
}

/// ALVR, which shows SteamVR in the headset, has a control page without a
/// password. This closes it for other computers, or removes that rule.
fn protect_alvr(change: &str, script: &Path) -> Result<()> {
    std::fs::write(script, SCRIPT)?;
    let script = script.display().to_string();
    tool("powershell", &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", &script, change])
}

/// What the power button did before, when plugged in and on battery.
fn power_button_file() -> PathBuf {
    data_dirs()[0].join("power-button.json")
}

fn set_power_button(actions: [u32; 2]) -> Result<()> {
    for (command, action) in ["/setacvalueindex", "/setdcvalueindex"].into_iter().zip(actions) {
        tool("powercfg", &[command, "SCHEME_CURRENT", "SUB_BUTTONS", "PBUTTONACTION", &action.to_string()])?;
    }
    tool("powercfg", &["/setactive", "SCHEME_CURRENT"])
}

/// The SwitchBot presses the power button. If the computer turns out to be on
/// already, a press must not shut it down. Holding the button still does.
fn ignore_power_button() -> Result<()> {
    let file = power_button_file();
    if !file.exists() {
        let output =
            Command::new("powercfg").args(["/qh", "SCHEME_CURRENT", "SUB_BUTTONS", "PBUTTONACTION"]).output()?;
        let before =
            power_actions(&String::from_utf8_lossy(&output.stdout)).context("reading the power button setting")?;
        write_atomic(&file, &serde_json::to_vec(&before)?)?;
    }
    set_power_button([0, 0])
}

/// The text is translated, but the last two numbers are always the settings
/// for mains power and battery.
fn power_actions(output: &str) -> Option<[u32; 2]> {
    let mut numbers =
        output.split_whitespace().rev().filter_map(|w| u32::from_str_radix(w.strip_prefix("0x")?, 16).ok());
    let battery = numbers.next()?;
    Some([numbers.next()?, battery])
}

fn restore_power_button() -> Result<()> {
    let file = power_button_file();
    if file.exists() {
        set_power_button(serde_json::from_slice(&std::fs::read(&file)?)?)?;
        std::fs::remove_file(file)?;
    }
    Ok(())
}

fn program_dir() -> PathBuf {
    std::env::var_os("ProgramFiles").map_or_else(|| r"C:\Program Files".into(), PathBuf::from).join("VRComputerUse")
}

/// Private to the system and administrators, except the window's access file.
fn protect(data: &Path) -> Result<()> {
    let ui = data.join("ui");
    std::fs::create_dir_all(&ui)?;
    let (data, ui) = (data.display().to_string(), ui.display().to_string());
    // By number, since the names of the groups are translated in Windows.
    let (system, admins, logged_in) = ("*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F", "*S-1-5-4:(OI)(CI)R");
    tool("icacls", &[&data, "/setowner", "*S-1-5-32-544", "/T", "/Q"])?;
    tool("icacls", &[&data, "/reset", "/T", "/Q"])?;
    tool("icacls", &[&data, "/inheritance:r", "/grant:r", system, admins, "/Q"])?;
    tool("icacls", &[&ui, "/grant:r", logged_in, "/Q"])
}

pub fn install(keep_power_button: bool) -> Result<()> {
    let manager = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .context("run this as administrator")?;
    // Replaces an older version, whose files are in use while it runs.
    if manager.open_service(NAME, ServiceAccess::QUERY_STATUS).is_ok() {
        uninstall()?;
    }
    // The service has full rights, so it must not run from a folder where
    // ordinary programs can replace it.
    let dir = program_dir();
    std::fs::create_dir_all(&dir)?;
    let from = std::env::current_exe()?;
    let exe = dir.join("vrcu-host.exe");
    if from != exe {
        std::fs::copy(&from, &exe).context("copying the program")?;
        let window = from.with_file_name("vrcu-host-ui.exe");
        if window.exists() {
            std::fs::copy(window, dir.join("vrcu-host-ui.exe")).context("copying the window")?;
        }
    }
    protect(&data_dirs()[0])?;
    // Only for direct connections between devices, which know each other's keys.
    // Sunshine and the control channel can't be reached from the network.
    let program = format!("program={}", exe.display());
    let rule = format!("name={FIREWALL_RULE}");
    tool(
        "netsh",
        &["advfirewall", "firewall", "add", "rule", &rule, "dir=in", "action=allow", "protocol=udp", &program],
    )?;
    protect_alvr("-ProtectAlvr", &exe.with_file_name("steamvr.ps1"))?;
    if !keep_power_button {
        ignore_power_button()?;
    }
    let service = manager.create_service(
        &ServiceInfo {
            name: NAME.into(),
            display_name: "VR Computer Use".into(),
            service_type: ServiceType::OWN_PROCESS,
            start_type: ServiceStartType::AutoStart,
            error_control: ServiceErrorControl::Normal,
            executable_path: exe,
            launch_arguments: vec!["service".into()],
            dependencies: vec![],
            account_name: None,
            account_password: None,
        },
        ServiceAccess::START,
    )?;
    service.start::<&str>(&[])?;
    Ok(())
}

/// Leaves pairings in place, so that installing again keeps them.
pub fn uninstall() -> Result<()> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .context("run this as administrator")?;
    let access = ServiceAccess::STOP | ServiceAccess::QUERY_STATUS | ServiceAccess::DELETE;
    let service =
        manager.open_service(NAME, access).context("the service is not installed, or you are not administrator")?;
    if service.query_status()?.current_state != ServiceState::Stopped {
        service.stop()?;
        for _ in 0..100 {
            if service.query_status()?.current_state == ServiceState::Stopped {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    service.delete()?;
    drop(service);
    // Fails when there are no rules, which is what we want.
    let _ = tool("netsh", &["advfirewall", "firewall", "delete", "rule", &format!("name={FIREWALL_RULE}")]);
    if let Err(e) = protect_alvr("-RemoveProtection", &program_dir().join("steamvr.ps1")) {
        println!("Kunde inte ta bort skyddet för ALVR: {e:#}");
    }
    if let Err(e) = restore_power_button() {
        println!("Kunde inte återställa strömknappen: {e:#}");
    }
    // Windows removes the service once nothing uses it.
    for _ in 0..50 {
        if manager.open_service(NAME, ServiceAccess::QUERY_STATUS).is_err() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    bail!("Windows has not removed the old service yet; try again after a restart")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_power_button_setting_in_any_language() {
        let output = "    Möjligt inställningsindex: 003\n    Aktuellt index för nätström: 0x00000003\n    Aktuellt index för batteri: 0x00000001\n\n";
        assert_eq!(power_actions(output), Some([3, 1]));
        assert_eq!(power_actions("fel"), None);
    }
}
