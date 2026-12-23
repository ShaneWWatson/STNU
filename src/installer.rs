// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Install and uninstall, used by `stnu-setup.exe` (`src/bin/stnu-setup.rs`).
//!
//! The release is one file, `STNU-Setup-<ver>.exe`. It carries the signed
//! `stnu.exe`, the identity package and (for self-signed builds) the signing
//! certificate inside itself. Double-clicking it does what `install.ps1` used
//! to do, with no PowerShell:
//!
//! 1. asks "Install STNU?",
//! 2. if needed, asks Windows (one UAC prompt) to trust the dev certificate,
//! 3. stops a running STNU tray,
//! 4. writes `stnu.exe` to `%LOCALAPPDATA%\Programs\STNU`, copies itself
//!    there as `uninstall.exe`, and draws the package logos,
//! 5. registers the sparse identity package with
//!    `Windows.Management.Deployment.PackageManager` (the documented API behind
//!    `Add-AppxPackage -ExternalLocation`),
//! 6. adds Start menu and desktop shortcuts and a Settings > Apps entry,
//! 7. starts the installed `stnu.exe`, which has package identity.
//!
//! `uninstall.exe` (Settings > Apps, or the tray menu) reverses it.
//!
//! Why a separate exe: on current Windows builds every copy of `stnu.exe` gets
//! the package identity once the package is registered (wherever the copy
//! sits), and Windows will not update or remove a package while a process with
//! its identity runs (0x80073D02); removing it stops that process. The setup
//! exe has no `<msix>` element in its manifest (`setup.manifest`), so it never
//! carries the identity and can manage the package safely.
//!
//! A normal `cargo build` has no payload (`has_payload()` is false): the dev
//! `stnu-setup.exe` only explains that.

use std::ffi::c_void;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use windows::Foundation::{AsyncStatus, Uri};
use windows::Management::Deployment::{AddPackageOptions, DeploymentProgress, DeploymentResult, PackageManager};
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, LPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM};
use windows::Win32::Security::Cryptography::{
    CERT_FIND_EXISTING, CERT_OPEN_STORE_FLAGS, CERT_QUERY_ENCODING_TYPE, CERT_STORE_ADD_REPLACE_EXISTING,
    CERT_STORE_PROV_SYSTEM_W, CERT_STORE_READONLY_FLAG, CERT_SYSTEM_STORE_LOCAL_MACHINE,
    CertAddEncodedCertificateToStore, CertCloseStore, CertCreateCertificateContext, CertFindCertificateInStore,
    CertFreeCertificateContext, CertOpenStore, HCERTSTORE, X509_ASN_ENCODING,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteTreeW, RegOpenKeyExW, RegSetValueExW,
};
use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_System, IShellLinkW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    ShellExecuteExW, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION,
    MB_ICONWARNING, MB_OK, MB_YESNO, MESSAGEBOX_STYLE, PostMessageW, SW_HIDE, WM_CLOSE,
};
use windows::core::{HSTRING, Interface, PCWSTR, w};

use crate::apartment::{self, Sta};
use crate::platform::{known_folder, message_box};
use crate::tray::art::{self, IconKind};
use crate::tray::shell::TRAY_CLASS;

/// The identity package's name (`Identity Name` in `packaging/AppxManifest.xml`).
const PACKAGE_NAME: &str = "ShadowHawkX.STNU";
/// Key under `HKCU\...\Uninstall` (the Settings > Apps entry).
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ShadowHawkX.STNU";
const DISPLAY_NAME: &str = "STNU (Shut the Notifications Up)";
const PUBLISHER: &str = "ShadowHawkX Technologies";
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Package logos the manifest references, and their sizes in pixels.
const LOGOS: [(&str, u32); 3] = [("StoreLogo.png", 50), ("Square150x150Logo.png", 150), ("Square44x44Logo.png", 44)];
/// Prefix of the temporary copy the uninstaller runs from.
const UNINSTALLER_PREFIX: &str = "stnu-uninstall-";
/// The uninstaller's name in the install folder.
const UNINSTALLER: &str = "uninstall.exe";

#[cfg(stnu_payload)]
const STNU_EXE: Option<&[u8]> = Some(include_bytes!(concat!(env!("OUT_DIR"), "/stnu.exe")));
#[cfg(not(stnu_payload))]
const STNU_EXE: Option<&[u8]> = None;

#[cfg(stnu_payload)]
const IDENTITY_MSIX: Option<&[u8]> = Some(include_bytes!(concat!(env!("OUT_DIR"), "/STNU.identity.msix")));
#[cfg(not(stnu_payload))]
const IDENTITY_MSIX: Option<&[u8]> = None;

#[cfg(stnu_payload_cert)]
const TRUST_CERT: Option<&[u8]> = Some(include_bytes!(concat!(env!("OUT_DIR"), "/STNU.cer")));
#[cfg(not(stnu_payload_cert))]
const TRUST_CERT: Option<&[u8]> = None;

/// True for a release build of the setup, which carries what it installs.
#[must_use]
fn has_payload() -> bool {
    STNU_EXE.is_some() && IDENTITY_MSIX.is_some()
}

/// `%LOCALAPPDATA%\Programs\STNU`: where STNU installs (per user, no admin).
#[must_use]
fn install_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Programs").join("STNU"))
}

/// True when this process runs from the install folder.
#[must_use]
fn is_installed_copy() -> bool {
    match (install_dir(), std::env::current_exe()) {
        (Some(dir), Ok(exe)) => is_inside(&dir, &exe),
        _ => false,
    }
}

/// The installed `uninstall.exe`, when this is the installed `stnu.exe` and the
/// uninstaller is there (for the tray's "Uninstall STNU…" item).
#[must_use]
pub fn installed_uninstaller() -> Option<PathBuf> {
    let path = install_dir()?.join(UNINSTALLER);
    (is_installed_copy() && path.is_file()).then_some(path)
}

/// `stnu-setup.exe` entry point.
pub fn setup_main(args: impl Iterator<Item = String>) -> ExitCode {
    let args: Vec<String> = args.collect();
    match args.first().map(String::as_str) {
        None => {
            if !has_payload() {
                message(
                    "This is a developer build of the STNU setup, without anything to install.\n\nBuild the real setup with packaging\\build-package.ps1.",
                    MB_OK | MB_ICONINFORMATION,
                );
                return ExitCode::from(2);
            }
            // Keep the guard alive so the log is flushed.
            let _log = crate::logging::default_dir().and_then(|d| crate::logging::init_file(&d).ok());
            match Sta::init() {
                Ok(_sta) => install_main(),
                Err(e) => {
                    message(&format!("STNU setup could not start:\n\n{e:#}"), MB_OK | MB_ICONERROR);
                    ExitCode::FAILURE
                }
            }
        }
        // No file logging here: the uninstaller may delete the log folder.
        Some("--uninstall") => uninstall_main(),
        Some("--trust-cert") => trust_cert_main(),
        Some(other) => {
            message(
                &format!(
                    "Unknown option {other:?}.\n\nRun it without options to install STNU, or with --uninstall to remove it."
                ),
                MB_OK | MB_ICONERROR,
            );
            ExitCode::from(2)
        }
    }
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// `file:///` URI for an absolute Windows path, percent-encoding everything
/// except unreserved characters, `/` and the drive colon (RFC 8089 / 3986).
#[must_use]
fn file_uri(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from("file:///");
    for b in text.trim_start_matches('/').bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/:".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Case-insensitive "is `path` inside `dir`" for Windows paths (no file system access).
#[must_use]
fn is_inside(dir: &Path, path: &Path) -> bool {
    let d = crate::detector::rules::normalize_path(&dir.to_string_lossy());
    let p = crate::detector::rules::normalize_path(&path.to_string_lossy());
    if d.ends_with('\\') {
        p.len() > d.len() && p.starts_with(&d)
    } else {
        p.len() > d.len() && p.starts_with(&d) && p.as_bytes()[d.len()] == b'\\'
    }
}

/// A PNG of the app icon, `size`×`size`.
#[must_use]
fn logo_png(size: u32) -> Vec<u8> {
    crate::png::encode_rgba(size, size, &art::render_rgba(IconKind::App, size))
}

// ---------------------------------------------------------------------------
// Small Win32 helpers
// ---------------------------------------------------------------------------

fn message(text: &str, style: MESSAGEBOX_STYLE) -> bool {
    message_box("STNU Setup", text, style)
}

fn shortcut_paths() -> Vec<PathBuf> {
    [FOLDERID_Programs, FOLDERID_Desktop]
        .iter()
        .filter_map(|id| known_folder(id).ok())
        .map(|d| d.join("STNU.lnk"))
        .collect()
}

/// Asks a running STNU tray to quit and waits up to 10 s for it to exit.
fn stop_running_tray() {
    // SAFETY: window lookup, a posted message and a wait on the owning process.
    unsafe {
        let Ok(hwnd) = FindWindowW(TRAY_CLASS, None) else { return };
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&raw mut pid));
        let process = OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok();
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        if let Some(h) = process {
            let waited = WaitForSingleObject(h, 10_000);
            let _ = CloseHandle(h);
            if waited == WAIT_OBJECT_0 {
                tracing::info!(pid, "stopped the running STNU tray");
            } else {
                tracing::warn!(pid, "timed out waiting for STNU tray to exit");
            }
        } else {
            tracing::info!(pid, "requested running STNU tray to stop");
        }
    }
}

fn create_shortcut(lnk: &Path, target: &Path) -> Result<()> {
    let (t, dir, l) = (
        HSTRING::from(target.as_os_str()),
        HSTRING::from(target.parent().unwrap_or(target).as_os_str()),
        HSTRING::from(lnk.as_os_str()),
    );
    // SAFETY: COM is initialised (STA) by the caller; HSTRINGs are NUL-terminated.
    unsafe {
        let shell_link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).context("creating a ShellLink")?;
        shell_link.SetPath(&t)?;
        shell_link.SetWorkingDirectory(&dir)?;
        shell_link.SetIconLocation(&t, 0)?;
        shell_link.SetDescription(w!("Holds back notifications while you play"))?;
        shell_link.cast::<IPersistFile>()?.Save(&l, true).with_context(|| format!("saving {}", lnk.display()))?;
    }
    Ok(())
}

/// An open registry key, closed on drop.
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: key opened by RegCreateKeyExW / RegOpenKeyExW, closed once.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}
impl Key {
    fn create(path: &str) -> Result<Self> {
        let mut key = HKEY::default();
        // SAFETY: valid out pointer and NUL-terminated name.
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &HSTRING::from(path),
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &raw mut key,
                None,
            )
        }
        .ok()
        .with_context(|| format!("creating HKCU\\{path}"))?;
        Ok(Self(key))
    }
    fn set_str(&self, name: &str, value: &str) -> Result<()> {
        let bytes: Vec<u8> = value.encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes).collect();
        // SAFETY: REG_SZ data including its NUL terminator.
        unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, REG_SZ, Some(&bytes)) }
            .ok()
            .with_context(|| format!("writing {name}"))
    }
    fn set_dword(&self, name: &str, value: u32) -> Result<()> {
        // SAFETY: REG_DWORD data, 4 bytes.
        unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, REG_DWORD, Some(&value.to_le_bytes())) }
            .ok()
            .with_context(|| format!("writing {name}"))
    }
}

fn uninstall_entry_exists() -> bool {
    let mut key = HKEY::default();
    // SAFETY: read-only open; the key is closed by `Key`.
    let ok = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(UNINSTALL_KEY), None, KEY_READ, &raw mut key) }
        .is_ok();
    if ok {
        drop(Key(key));
    }
    ok
}

fn write_uninstall_entry(exe: &Path, uninstaller: &Path, dir: &Path) -> Result<()> {
    let key = Key::create(UNINSTALL_KEY)?;
    let exe_s = exe.to_string_lossy();
    key.set_str("DisplayName", DISPLAY_NAME)?;
    key.set_str("DisplayVersion", VERSION)?;
    key.set_str("Publisher", PUBLISHER)?;
    key.set_str("DisplayIcon", &format!("{exe_s},0"))?;
    key.set_str("InstallLocation", &dir.to_string_lossy())?;
    key.set_str("UninstallString", &format!("\"{}\" --uninstall", uninstaller.display()))?;
    key.set_dword("NoModify", 1)?;
    key.set_dword("NoRepair", 1)?;
    let kb = [exe, uninstaller].iter().filter_map(|p| std::fs::metadata(p).ok()).map(|m| m.len()).sum::<u64>() / 1024;
    key.set_dword("EstimatedSize", u32::try_from(kb).unwrap_or(u32::MAX))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Certificate trust (self-signed dev builds only)
// ---------------------------------------------------------------------------

/// An open certificate store, closed on drop.
struct Store(HCERTSTORE);
impl Drop for Store {
    fn drop(&mut self) {
        // SAFETY: store opened by CertOpenStore, closed once.
        unsafe {
            let _ = CertCloseStore(Some(self.0), 0);
        }
    }
}

fn open_machine_trusted_people(read_only: bool) -> Result<Store> {
    let mut flags = CERT_SYSTEM_STORE_LOCAL_MACHINE;
    if read_only {
        flags |= CERT_STORE_READONLY_FLAG.0;
    }
    // SAFETY: system-store provider with a NUL-terminated static store name.
    let h = unsafe {
        CertOpenStore(
            CERT_STORE_PROV_SYSTEM_W,
            CERT_QUERY_ENCODING_TYPE(0),
            None,
            CERT_OPEN_STORE_FLAGS(flags),
            Some(w!("TrustedPeople").as_ptr().cast()),
        )
    }
    .context("opening LocalMachine\\TrustedPeople")?;
    Ok(Store(h))
}

/// Is `der` already in `LocalMachine\TrustedPeople`? (Reading needs no admin.)
fn cert_is_trusted(der: &[u8]) -> bool {
    let Ok(store) = open_machine_trusted_people(true) else { return false };
    // SAFETY: the context made from `der` is freed below; the found one too.
    unsafe {
        let ctx = CertCreateCertificateContext(X509_ASN_ENCODING, der);
        if ctx.is_null() {
            return false;
        }
        let found = CertFindCertificateInStore(
            store.0,
            X509_ASN_ENCODING,
            0,
            CERT_FIND_EXISTING,
            Some(ctx as *const c_void),
            None,
        );
        let trusted = !found.is_null();
        if trusted {
            let _ = CertFreeCertificateContext(Some(found));
        }
        let _ = CertFreeCertificateContext(Some(ctx));
        trusted
    }
}

/// `stnu-setup.exe --trust-cert` (run elevated by [`elevate_trust`]): adds the
/// certificate built into this exe, and nothing else, to
/// `LocalMachine\TrustedPeople`.
fn trust_cert_main() -> ExitCode {
    let Some(der) = TRUST_CERT else { return ExitCode::from(2) };
    let result = open_machine_trusted_people(false).and_then(|store| {
        // SAFETY: DER bytes of an X.509 certificate.
        unsafe {
            CertAddEncodedCertificateToStore(
                Some(store.0),
                X509_ASN_ENCODING,
                der,
                CERT_STORE_ADD_REPLACE_EXISTING,
                None,
            )
        }
        .context("adding the certificate")
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            message(&format!("Could not add STNU's certificate:\n\n{e:#}"), MB_OK | MB_ICONERROR);
            ExitCode::FAILURE
        }
    }
}

/// Runs this exe elevated with `--trust-cert` (one UAC prompt) and waits.
fn elevate_trust() -> Result<()> {
    let exe = HSTRING::from(std::env::current_exe()?.as_os_str());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: u32::try_from(size_of::<SHELLEXECUTEINFOW>())?,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: w!("--trust-cert"),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `info` and its strings outlive the call; the process handle is closed below.
    unsafe {
        if let Err(e) = ShellExecuteExW(&raw mut info) {
            if e.code() == ERROR_CANCELLED.to_hresult() {
                bail!("the administrator prompt was cancelled");
            }
            return Err(e).context("starting the elevated helper");
        }
        let h: HANDLE = info.hProcess;
        if h.is_invalid() {
            bail!("ShellExecuteExW did not return a process handle for the elevated helper");
        }
        while WaitForSingleObject(h, 50) == WAIT_TIMEOUT {
            apartment::pump_for(Duration::from_millis(20));
        }
        let mut code = 1u32;
        let _ = GetExitCodeProcess(h, &raw mut code);
        let _ = CloseHandle(h);
        if code != 0 {
            bail!("the elevated helper failed (exit {code})");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Package registration (Windows.Management.Deployment)
// ---------------------------------------------------------------------------

type DeployOp = windows::Foundation::IAsyncOperationWithProgress<DeploymentResult, DeploymentProgress>;

/// Waits for a deployment operation; on failure, returns Windows' own error text.
fn finish(op: &DeployOp, what: &str) -> Result<()> {
    let status = apartment::wait_status(|| op.Status(), Duration::from_secs(180))?;
    if status == AsyncStatus::Completed {
        return Ok(());
    }
    let code = op.ErrorCode().map_or_default(|h| h.0);
    let text = op.GetResults().and_then(|r| r.ErrorText()).map_or_default(|t| t.to_string_lossy());
    Err(anyhow!("{what} failed (0x{code:08X}). {text}"))
}

fn installed_package_full_names(pm: &PackageManager) -> Vec<HSTRING> {
    let Ok(pkgs) = pm.FindPackagesByUserSecurityId(&HSTRING::new()) else { return Vec::new() };
    pkgs.into_iter()
        .filter_map(|p| p.Id().ok())
        .filter(|id| id.Name().is_ok_and(|n| n == PACKAGE_NAME))
        .filter_map(|id| id.FullName().ok())
        .collect()
}

fn remove_packages(pm: &PackageManager) -> Result<()> {
    for full in installed_package_full_names(pm) {
        tracing::info!(package = %full.to_string_lossy(), "removing package");
        finish(&pm.RemovePackageAsync(&full)?, "Removing the old STNU package")?;
    }
    Ok(())
}

fn add_package(pm: &PackageManager, msix: &Path, dir: &Path) -> Result<()> {
    let opts = AddPackageOptions::new()?;
    opts.SetExternalLocationUri(&Uri::CreateUri(&HSTRING::from(file_uri(dir)))?)?;
    opts.SetForceUpdateFromAnyVersion(true)?;
    finish(
        &pm.AddPackageByUriAsync(&Uri::CreateUri(&HSTRING::from(file_uri(msix)))?, &opts)?,
        "Registering STNU with Windows",
    )
}

/// Registers the identity package for `dir`. A same-version package registered
/// elsewhere (for example a developer registration) is replaced.
fn register(msix: &Path, dir: &Path) -> Result<()> {
    let pm = PackageManager::new()?;
    match add_package(&pm, msix, dir) {
        Ok(()) => Ok(()),
        Err(first) if !installed_package_full_names(&pm).is_empty() => {
            tracing::info!(error = %first, "add failed with a package present; removing it and retrying");
            remove_packages(&pm)?;
            add_package(&pm, msix, dir)
        }
        Err(e) => Err(e),
    }
}

// ---------------------------------------------------------------------------
// Install
// ---------------------------------------------------------------------------

/// Interactive install. Needs an initialised STA (for COM and `WinRT`).
fn install_main() -> ExitCode {
    match install() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            tracing::error!("install failed: {e:#}");
            message(&format!("STNU could not be installed:\n\n{e:#}"), MB_OK | MB_ICONERROR);
            ExitCode::FAILURE
        }
    }
}

/// Returns `Ok(false)` if the user said no.
fn install() -> Result<bool> {
    let (Some(exe_bytes), Some(msix_bytes)) = (STNU_EXE, IDENTITY_MSIX) else {
        bail!("this build has no installer payload")
    };
    let dir = install_dir().ok_or_else(|| anyhow!("LOCALAPPDATA is not set"))?;
    let target = dir.join("stnu.exe");
    let upgrading = target.exists() || uninstall_entry_exists();

    let question = if upgrading {
        format!("STNU is already installed.\n\nInstall version {VERSION} over it? Your settings are kept.")
    } else {
        format!(
            "Install {DISPLAY_NAME} {VERSION}?\n\nIt is installed for you only (no admin rights needed) in:\n    {}\n\nYou get a Start menu and a desktop shortcut. Remove it any time from Settings > Apps or the STNU tray menu.",
            dir.display()
        )
    };
    if !message(&question, MB_YESNO | MB_ICONQUESTION) {
        return Ok(false);
    }

    if let Some(der) = TRUST_CERT
        && !cert_is_trusted(der)
    {
        let explain = "Windows only gives STNU its notification permission if it trusts the certificate STNU is signed with.\n\n\
            This copy is signed with STNU's self-signed signing certificate, so Windows will now ask for administrator \
            permission once, to add it to this PC's Trusted People list.\n\nContinue?";
        if !message(explain, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) {
            return Ok(false);
        }
        elevate_trust()?;
    }

    stop_running_tray();

    let fresh = !dir.exists();
    let result = (|| -> Result<()> {
        std::fs::create_dir_all(dir.join("Assets")).with_context(|| format!("creating {}", dir.display()))?;
        std::fs::write(&target, exe_bytes).with_context(|| format!("writing {}", target.display()))?;
        let me = std::env::current_exe()?;
        let uninstaller = dir.join(UNINSTALLER);
        if !same_file(&me, &uninstaller) {
            std::fs::copy(&me, &uninstaller).with_context(|| format!("writing {}", uninstaller.display()))?;
        }
        for (name, size) in LOGOS {
            std::fs::write(dir.join("Assets").join(name), logo_png(size)).with_context(|| format!("writing {name}"))?;
        }
        let msix = dir.join("STNU.identity.msix");
        std::fs::write(&msix, msix_bytes).context("writing the identity package")?;
        register(&msix, &dir)
    })();
    if let Err(e) = result {
        if fresh {
            let _ = std::fs::remove_dir_all(&dir);
        }
        return Err(e);
    }

    for lnk in shortcut_paths() {
        if let Err(e) = create_shortcut(&lnk, &target) {
            tracing::warn!(error = %e, "shortcut not created");
        }
    }
    write_uninstall_entry(&target, &dir.join(UNINSTALLER), &dir)?;
    tracing::info!(dir = %dir.display(), version = VERSION, "installed");

    std::process::Command::new(&target)
        .current_dir(&dir)
        .spawn()
        .with_context(|| format!("starting {}", target.display()))?;
    Ok(true)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Uninstall
// ---------------------------------------------------------------------------

/// `uninstall.exe --uninstall`. A running exe cannot delete its own folder, so
/// when it runs from the install folder it first copies itself to `%TEMP%` and
/// runs that copy, which deletes itself a few seconds after it exits.
fn uninstall_main() -> ExitCode {
    let Ok(me) = std::env::current_exe() else { return ExitCode::FAILURE };
    let temp_dir = std::env::temp_dir();
    let from_temp = is_inside(&temp_dir, &me)
        && me.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().starts_with(UNINSTALLER_PREFIX));
    if is_installed_copy() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let tmp = temp_dir.join(format!("{UNINSTALLER_PREFIX}{}-{nanos}.exe", std::process::id()));
        let copied = (|| -> std::io::Result<()> {
            let mut src = std::fs::File::open(&me)?;
            let mut dst = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
            std::io::copy(&mut src, &mut dst)?;
            Ok(())
        })();
        let started = copied.is_ok()
            && std::process::Command::new(&tmp).arg("--uninstall").current_dir(&temp_dir).spawn().is_ok();
        if started {
            return ExitCode::SUCCESS;
        }
        let _ = std::fs::remove_file(&tmp);
        message("Could not start the STNU uninstaller from the temporary folder.", MB_OK | MB_ICONERROR);
        return ExitCode::FAILURE;
    }

    let code = match Sta::init().and_then(|_sta| uninstall()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            message(&format!("STNU could not be fully removed:\n\n{e:#}"), MB_OK | MB_ICONERROR);
            ExitCode::FAILURE
        }
    };
    if from_temp {
        delete_self_later(&me);
    }
    code
}

fn uninstall() -> Result<bool> {
    if !message(&format!("Remove {DISPLAY_NAME} from this PC?"), MB_YESNO | MB_ICONQUESTION) {
        return Ok(false);
    }
    let data_dirs: Vec<PathBuf> = [("APPDATA", "STNU"), ("LOCALAPPDATA", "STNU")]
        .iter()
        .filter_map(|(var, sub)| std::env::var_os(var).map(|d| PathBuf::from(d).join(sub)))
        .filter(|d| d.exists())
        .collect();
    let remove_data = !data_dirs.is_empty()
        && {
            let list: Vec<String> = data_dirs.iter().map(|d| format!("    {}", d.display())).collect();
            message(
                &format!(
                    "Also delete your STNU settings, saved held notifications and logs?\n\n{}\n\nChoose No to keep them for a later reinstall.",
                    list.join("\n")
                ),
                MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
            )
        };

    stop_running_tray();
    // Remove the identity package first so that if it fails (e.g. a process
    // still holds its identity), shortcuts, uninstall.exe, and the Settings >
    // Apps entry stay intact and the user can retry cleanly.
    PackageManager::new().map_err(anyhow::Error::from).and_then(|pm| remove_packages(&pm))?;
    let mut problems = Vec::new();
    for lnk in shortcut_paths() {
        let _ = std::fs::remove_file(lnk);
    }
    // SAFETY: deletes our own key under HKCU; a missing key is fine.
    let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(UNINSTALL_KEY)) };
    if let Some(dir) = install_dir()
        && dir.exists()
        && let Err(e) = std::fs::remove_dir_all(&dir)
    {
        problems.push(format!("{}: {e}", dir.display()));
    }
    if remove_data {
        for d in &data_dirs {
            if let Err(e) = std::fs::remove_dir_all(d) {
                problems.push(format!("{}: {e}", d.display()));
            }
        }
    }
    if !problems.is_empty() {
        bail!("{}", problems.join("\n"));
    }
    let mut done = String::from("STNU was removed.");
    if TRUST_CERT.is_some() {
        done.push_str(
            "\n\nSTNU's self-signed signing certificate is still in this PC's Trusted People list. To remove it too, open \"Manage computer certificates\" (certlm.msc) > Trusted People > Certificates.",
        );
    }
    message(&done, MB_OK | MB_ICONINFORMATION);
    Ok(true)
}

/// Deletes the temporary uninstaller after this process exits, using a hidden
/// `cmd.exe` rooted in `System32` and passing paths via environment variables.
fn delete_self_later(me: &Path) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Some(system32) = known_folder(&FOLDERID_System)
        .ok()
        .or_else(|| std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32")))
    else {
        return;
    };
    let cmd_exe = system32.join("cmd.exe");
    let ping_exe = system32.join("ping.exe");
    let _ = std::process::Command::new(&cmd_exe)
        .current_dir(&system32)
        .env("STNU_PING", &ping_exe)
        .env("STNU_DEL_TARGET", me)
        .raw_arg("/d /c \"%STNU_PING%\" -n 3 127.0.0.1 >nul & del /f /q \"%STNU_DEL_TARGET%\"")
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uri_encodes_spaces_and_unicode() {
        assert_eq!(file_uri(Path::new(r"C:\Users\A B\Programs\STNU")), "file:///C:/Users/A%20B/Programs/STNU");
        assert_eq!(file_uri(Path::new(r"D:\é#")), "file:///D:/%C3%A9%23");
    }

    #[test]
    fn inside_is_case_insensitive_and_needs_a_separator() {
        let dir = Path::new(r"C:\Users\x\AppData\Local\Programs\STNU");
        assert!(is_inside(dir, Path::new(r"c:\users\X\appdata\local\programs\stnu\stnu.exe")));
        assert!(is_inside(dir, Path::new(r"\\?\C:\Users\x\AppData\Local\Programs\STNU\stnu.exe")));
        assert!(is_inside(Path::new(r"C:\"), Path::new(r"C:\Windows\notepad.exe")));
        assert!(is_inside(Path::new(r"C:\a\"), Path::new(r"C:\a\b")));
        assert!(!is_inside(dir, Path::new(r"C:\Users\x\AppData\Local\Programs\STNU-old\stnu.exe")));
        assert!(!is_inside(dir, dir));
    }

    #[test]
    fn logos_are_pngs_of_the_right_size() {
        for (_, size) in LOGOS {
            let png = logo_png(size);
            assert_eq!(&png[1..4], b"PNG");
            assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), size);
        }
    }

    #[test]
    fn dev_builds_have_no_payload() {
        // `cargo test` never sets STNU_PAYLOAD_DIR.
        assert!(!has_payload());
    }
}
