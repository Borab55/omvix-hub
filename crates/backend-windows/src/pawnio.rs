use crate::paths;
use crate::security_fs::is_reparse_point;
use crate::system_info::is_process_elevated;
use omvix_core::{OmvixError, Result};
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;

const PAWNIO_DEVICE_PATH: &str = r"\\?\GLOBALROOT\Device\PawnIO";
const IOCTL_PIO_LOAD_BINARY: u32 = (41394u32 << 16) | (0x821u32 << 2);
const IOCTL_PIO_EXECUTE_FN: u32 = (41394u32 << 16) | (0x841u32 << 2);
const FN_NAME_LEN: usize = 32;

const MSR_IA32_TEMPERATURE_TARGET: u64 = 0x1A2;
const MSR_IA32_PACKAGE_THERM_STATUS: u64 = 0x1B1;

// Pinned PawnIO supply-chain metadata (verified 2026-11-21)
pub const PAWNIO_SETUP_VERSION: &str = "2.2.0";
pub const PAWNIO_SETUP_URL: &str =
    "https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe";
pub const PAWNIO_SETUP_SHA256: &str =
    "1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032";

pub const PAWNIO_SIGNER_SUBJECT: &str =
    "E=admin@namazso.eu, CN=namazso.eu, O=namazso, L=Debrecen, C=HU";
pub const PAWNIO_SIGNER_ISSUER: &str =
    "CN=GLOBALTRUST 2015 CODESIGNING 1, OU=GLOBALTRUST Certification Service, O=e-commerce monitoring GmbH, L=Wien, S=Wien, C=AT";
pub const PAWNIO_SIGNER_THUMBPRINT: &str = "F380DCC9F706E2756A5047B832FFE719E1BC35F5";

pub const PAWNIO_MODULES_VERSION: &str = "0.2.12";
pub const PAWNIO_MODULES_URL: &str =
    "https://github.com/namazso/PawnIO.Modules/releases/download/0.2.12/release_0_2_12.zip";
pub const PAWNIO_MODULES_ZIP_SHA256: &str =
    "09698897ce19b92f1043a2e322cfcf0b1fe823e0b576971b178a65244fb0af9d";
pub const INTEL_MSR_BIN_SHA256: &str =
    "30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12";
pub const AMD_FAMILY17_BIN_SHA256: &str =
    "dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91";
pub const AMD_SMN_THM_TCON_CUR_TMP: u32 = 0x0005_9800;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuVendor {
    Intel,
    Amd,
    Other,
}

/// Detects the x86/x86_64 CPU vendor via `CPUID(0)` without touching WMI or drivers.
pub fn detect_cpu_vendor() -> CpuVendor {
    #[cfg(target_arch = "x86_64")]
    {
        let res = std::arch::x86_64::__cpuid(0);
        let mut bytes = [0u8; 12];
        bytes[0..4].copy_from_slice(&res.ebx.to_le_bytes());
        bytes[4..8].copy_from_slice(&res.edx.to_le_bytes());
        bytes[8..12].copy_from_slice(&res.ecx.to_le_bytes());
        match &bytes {
            b"GenuineIntel" => CpuVendor::Intel,
            b"AuthenticAMD" => CpuVendor::Amd,
            _ => CpuVendor::Other,
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        CpuVendor::Other
    }
}

/// Decodes AMD Zen Family 17h–1Ah `THM_TCON_CUR_TMP` (`0x00059800`) into `Tctl` °C.
/// Aligned with Linux `k10temp.c` (`bits 31:21 * 0.125°C`, minus `49.0°C` if `range_sel` bit 19 is set).
pub fn decode_amd_tctl_temp(raw_cur_tmp: u32) -> Option<f32> {
    let steps = (raw_cur_tmp >> 21) & 0x7FF;
    let range_sel = ((raw_cur_tmp >> 19) & 1) != 0;
    let temp = (steps as f32 * 0.125) - if range_sel { 49.0 } else { 0.0 };
    (5.0..=115.0).contains(&temp).then_some(temp)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignerCheckResult {
    Match,
    ThumbprintChanged { actual: String },
    Rejected(String),
}

/// Validates Authenticode signer metadata against pinned Subject & Issuer (hard fail) and
/// Thumbprint (warn-only so routine cert renewal after 2027-08-05 does not break verified installs).
pub fn verify_signer_policy(
    status: &str,
    subject: &str,
    issuer: &str,
    thumbprint: &str,
) -> SignerCheckResult {
    if !status.trim().eq_ignore_ascii_case("Valid") {
        return SignerCheckResult::Rejected(format!(
            "Authenticode signature status is `{status}`, expected `Valid`"
        ));
    }
    if subject.trim() != PAWNIO_SIGNER_SUBJECT {
        return SignerCheckResult::Rejected(format!("Signer Subject mismatch: got `{subject}`"));
    }
    if issuer.trim() != PAWNIO_SIGNER_ISSUER {
        return SignerCheckResult::Rejected(format!("Signer Issuer mismatch: got `{issuer}`"));
    }
    let clean_tp = thumbprint.trim();
    if !clean_tp.eq_ignore_ascii_case(PAWNIO_SIGNER_THUMBPRINT) {
        return SignerCheckResult::ThumbprintChanged {
            actual: clean_tp.to_string(),
        };
    }
    SignerCheckResult::Match
}

/// Re-export FIPS 180-4 SHA-256 digest from `omvix_core::updater`.
pub use omvix_core::updater::sha256_hex;

/// Extracts Intel `TjMax` (°C) from `MSR_IA32_TEMPERATURE_TARGET` (`0x1A2`, bits `23:16`).
pub fn decode_intel_tjmax(msr_1a2: u64) -> i32 {
    let raw = ((msr_1a2 >> 16) & 0xFF) as i32;
    if (70..=115).contains(&raw) {
        raw
    } else {
        100
    }
}

/// Decodes Intel package die temperature (°C) from `MSR_IA32_PACKAGE_THERM_STATUS` (`0x1B1`).
pub fn decode_intel_package_temp(msr_1b1: u64, tj_max: i32) -> Option<f32> {
    if ((msr_1b1 >> 31) & 1) == 0 {
        return None;
    }
    let digital_readout = ((msr_1b1 >> 16) & 0x7F) as i32;
    let temp = (tj_max - digital_readout) as f32;
    (10.0..=115.0).contains(&temp).then_some(temp)
}

/// Median-of-3 filter suppressing single-sample MSR self-heating transients.
pub fn median3(a: f32, b: f32, c: f32) -> f32 {
    let mut vals = [a, b, c];
    vals.sort_by(|x, y| x.total_cmp(y));
    vals[1]
}

/// Checks whether the PawnIO kernel driver device is reachable or installed on this machine.
pub fn is_pawnio_driver_installed() -> bool {
    let wide_path: Vec<u16> = PAWNIO_DEVICE_PATH
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    if let Ok(handle) = unsafe {
        CreateFileW(
            PCWSTR(wide_path.as_ptr()),
            0xC000_0000u32,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0x80),
            None,
        )
    } {
        if handle != INVALID_HANDLE_VALUE && !handle.is_invalid() {
            unsafe {
                let _ = CloseHandle(handle);
            }
            return true;
        }
    }

    let pf_pawnio = paths::program_files_dir().join("PawnIO");
    pf_pawnio.join("PawnIOUtil.exe").exists()
}

/// Returns true when the verified CPU-vendor-matched PawnIO module (`IntelMSR.bin` for Intel,
/// `AMDFamily17.bin` for AMD) is present.
pub fn has_intel_msr_module() -> bool {
    match detect_cpu_vendor() {
        CpuVendor::Amd => find_named_module("AMDFamily17.bin", AMD_FAMILY17_BIN_SHA256).is_some(),
        _ => find_named_module("IntelMSR.bin", INTEL_MSR_BIN_SHA256).is_some(),
    }
}

/// Downloads and verifies pinned PawnIO (`2.2.0`) + `PawnIO.Modules` (`0.2.12`) with SHA-256 and
/// Authenticode Subject/Issuer checks into admin-protected `C:\Program Files\OmvixHub\pawnio\`.
pub fn install_pawnio_and_module() -> Result<String> {
    if !is_process_elevated() {
        return Err(OmvixError::PermissionDenied(
            "Administrator privileges are required to install PawnIO into Program Files."
                .to_string(),
        ));
    }

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let install_root = paths::install_dir();
    if is_reparse_point(&install_root) {
        return Err(OmvixError::PermissionDenied(format!(
            "Refusing to write into reparse point {}",
            install_root.display()
        )));
    }
    let dir = paths::pawnio_module_dir();
    if is_reparse_point(&dir) {
        return Err(OmvixError::PermissionDenied(format!(
            "Refusing to write into reparse point {}",
            dir.display()
        )));
    }
    fs::create_dir_all(&dir)?;

    let skip_driver = is_pawnio_driver_installed();

    let script = r#"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
try { [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 -bor 12288 } catch { [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 }
$dir = $env:OMVIX_PAWNIO_DIR
$staging = Join-Path $dir '.staging'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $staging
New-Item -ItemType Directory -Force -Path $staging | Out-Null
$headers = @{ 'User-Agent' = 'OmvixHub' }
$reboot = $false

try {
    if ($env:OMVIX_SKIP_DRIVER -ne '1') {
        $exe = Join-Path $staging 'PawnIO_setup.exe'
        Invoke-WebRequest -Uri $env:OMVIX_SETUP_URL -OutFile $exe -Headers $headers -TimeoutSec 60 -UseBasicParsing
        $actualSetupSha = (Get-FileHash -Algorithm SHA256 -Path $exe).Hash.ToLowerInvariant()
        if ($actualSetupSha -ne $env:OMVIX_SETUP_SHA256) {
            throw ('PawnIO_setup.exe SHA-256 mismatch: ' + $actualSetupSha)
        }
        $sig = Get-AuthenticodeSignature -FilePath $exe
        if ($sig.Status -ne 'Valid') {
            throw ('Invalid Authenticode signature on PawnIO_setup.exe: ' + $sig.Status)
        }
        $cert = $sig.SignerCertificate
        if (-not $cert) {
            throw 'PawnIO_setup.exe missing SignerCertificate'
        }
        if ($cert.Subject -ne $env:OMVIX_SIGNER_SUBJECT) {
            throw ('PawnIO_setup.exe Subject mismatch: ' + $cert.Subject)
        }
        if ($cert.Issuer -ne $env:OMVIX_SIGNER_ISSUER) {
            throw ('PawnIO_setup.exe Issuer mismatch: ' + $cert.Issuer)
        }
        if ($cert.Thumbprint -ne $env:OMVIX_SIGNER_THUMBPRINT) {
            Write-Output ('WARN_THUMBPRINT=' + $cert.Thumbprint)
        }
        $proc = Start-Process -FilePath $exe -ArgumentList '-install','-silent' -Wait -PassThru
        $code = $proc.ExitCode
        if ($code -notin @(0, 183, 3010)) {
            throw ('PawnIO_setup.exe failed with exit code ' + $code)
        }
        if ($code -eq 3010) { $reboot = $true }
    }

    $zip = Join-Path $staging 'modules.zip'
    $ext = Join-Path $staging 'ext'
    Invoke-WebRequest -Uri $env:OMVIX_MODULES_URL -OutFile $zip -Headers $headers -TimeoutSec 60 -UseBasicParsing
    $actualZipSha = (Get-FileHash -Algorithm SHA256 -Path $zip).Hash.ToLowerInvariant()
    if ($actualZipSha -ne $env:OMVIX_MODULES_ZIP_SHA256) {
        throw ('PawnIO.Modules zip SHA-256 mismatch: ' + $actualZipSha)
    }
    Expand-Archive -Path $zip -DestinationPath $ext -Force
    $msrFound = Get-ChildItem -Path $ext -Filter 'IntelMSR.bin' -Recurse -File | Select-Object -First 1
    if (-not $msrFound) {
        throw 'IntelMSR.bin missing inside modules archive'
    }
    $actualMsrSha = (Get-FileHash -Algorithm SHA256 -Path $msrFound.FullName).Hash.ToLowerInvariant()
    if ($actualMsrSha -ne $env:OMVIX_INTEL_MSR_SHA256) {
        throw ('IntelMSR.bin SHA-256 mismatch: ' + $actualMsrSha)
    }
    foreach ($name in @('IntelMSR.bin','AMDFamily17.bin','COPYING')) {
        $found = Get-ChildItem -Path $ext -Filter $name -Recurse -File | Select-Object -First 1
        if ($found) { Copy-Item -Force $found.FullName (Join-Path $dir $name) }
    }
    Write-Output ('OK:REBOOT=' + $reboot)
} finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $staging
}
"#;

    let out = Command::new(crate::paths::system_tool("powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("OMVIX_PAWNIO_DIR", &dir)
        .env("OMVIX_SKIP_DRIVER", if skip_driver { "1" } else { "0" })
        .env("OMVIX_SETUP_URL", PAWNIO_SETUP_URL)
        .env("OMVIX_SETUP_SHA256", PAWNIO_SETUP_SHA256)
        .env("OMVIX_SIGNER_SUBJECT", PAWNIO_SIGNER_SUBJECT)
        .env("OMVIX_SIGNER_ISSUER", PAWNIO_SIGNER_ISSUER)
        .env("OMVIX_SIGNER_THUMBPRINT", PAWNIO_SIGNER_THUMBPRINT)
        .env("OMVIX_MODULES_URL", PAWNIO_MODULES_URL)
        .env("OMVIX_MODULES_ZIP_SHA256", PAWNIO_MODULES_ZIP_SHA256)
        .env("OMVIX_INTEL_MSR_SHA256", INTEL_MSR_BIN_SHA256)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| OmvixError::DriverRequired(format!("Failed to launch PowerShell: {e}")))?;

    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    for line in stdout.lines() {
        if let Some(tp) = line.strip_prefix("WARN_THUMBPRINT=") {
            tracing::warn!(
                pinned = PAWNIO_SIGNER_THUMBPRINT,
                actual = tp.trim(),
                "PawnIO signer certificate thumbprint changed (Subject & Issuer matched pinned identity)"
            );
        }
    }

    if !out.status.success() {
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        tracing::warn!(%detail, "Pinned PawnIO installation failed");
        return Err(OmvixError::DriverRequired(format!(
            "PawnIO install failed: {detail}"
        )));
    }

    let msr_path = dir.join("IntelMSR.bin");
    let blob = fs::read(&msr_path)?;
    let digest = sha256_hex(&blob);
    if digest != INTEL_MSR_BIN_SHA256 {
        let _ = fs::remove_file(&msr_path);
        return Err(OmvixError::DriverRequired(format!(
            "Post-install IntelMSR.bin SHA-256 verification failed: {digest}"
        )));
    }
    let amd_path = dir.join("AMDFamily17.bin");
    if amd_path.exists() {
        let amd_blob = fs::read(&amd_path)?;
        let amd_digest = sha256_hex(&amd_blob);
        if amd_digest != AMD_FAMILY17_BIN_SHA256 {
            let _ = fs::remove_file(&amd_path);
            return Err(OmvixError::DriverRequired(format!(
                "Post-install AMDFamily17.bin SHA-256 verification failed: {amd_digest}"
            )));
        }
    } else if detect_cpu_vendor() == CpuVendor::Amd {
        return Err(OmvixError::DriverRequired(
            "AMDFamily17.bin missing after PawnIO.Modules extraction on AMD CPU".to_string(),
        ));
    }

    let needs_reboot = stdout.contains("REBOOT=True");
    tracing::info!(
        dir = %dir.display(),
        setup_ver = PAWNIO_SETUP_VERSION,
        modules_ver = PAWNIO_MODULES_VERSION,
        needs_reboot,
        "Pinned PawnIO & CPU sensor modules verified & installed"
    );
    if needs_reboot {
        Ok("PawnIO installed (reboot recommended if sensor stays inactive)".to_string())
    } else {
        Ok("PawnIO & CPU sensor modules verified and ready".to_string())
    }
}

const MAX_MODULE_BYTES: usize = 4 * 1024 * 1024;

fn has_reparse_ancestor(path: &Path) -> bool {
    path.ancestors()
        .any(|ancestor| ancestor.parent().is_some() && is_reparse_point(ancestor))
}

fn read_verified_module_with_sha(path: &Path, expected_sha256: &str) -> Option<Vec<u8>> {
    if has_reparse_ancestor(path) {
        tracing::warn!(
            path = %path.display(),
            "Refusing to load module with reparse point in ancestor chain"
        );
        return None;
    }

    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.is_err() {
        return None;
    }
    if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0
    {
        tracing::warn!(
            path = %path.display(),
            "Refusing to load reparse point or directory as PawnIO module"
        );
        return None;
    }

    let size = ((info.nFileSizeHigh as u64) << 32) | (info.nFileSizeLow as u64);
    if size == 0 || size > MAX_MODULE_BYTES as u64 {
        tracing::warn!(
            path = %path.display(),
            len = size,
            "Refusing to load IntelMSR.bin with invalid size"
        );
        return None;
    }

    let mut bytes = Vec::with_capacity(size as usize);
    file.take((MAX_MODULE_BYTES as u64) + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.len() > MAX_MODULE_BYTES {
        return None;
    }
    if sha256_hex(&bytes) == expected_sha256 {
        Some(bytes)
    } else {
        tracing::warn!(
            path = %path.display(),
            "Rejected PawnIO module failing pinned SHA-256 verification"
        );
        None
    }
}

fn try_migrate_legacy_module(bytes: &[u8], target: &Path) -> bool {
    if !is_process_elevated() {
        return false;
    }
    let Some(parent) = target.parent() else {
        return false;
    };
    if is_reparse_point(&paths::install_dir())
        || is_reparse_point(parent)
        || is_reparse_point(target)
    {
        return false;
    }
    if fs::create_dir_all(parent).is_err() {
        return false;
    }
    let tmp = target.with_extension("bin.tmp");
    if fs::write(&tmp, bytes).is_err() {
        return false;
    }
    if fs::rename(&tmp, target).is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    tracing::info!(
        dest = %target.display(),
        "Migrated verified IntelMSR.bin module into protected Program Files directory"
    );
    true
}

fn find_named_module(file_name: &str, expected_sha256: &str) -> Option<(PathBuf, Vec<u8>)> {
    let protected = paths::pawnio_module_dir().join(file_name);
    if let Some(bytes) = read_verified_module_with_sha(&protected, expected_sha256) {
        return Some((protected, bytes));
    }

    let system_mod = paths::program_files_dir()
        .join("PawnIO")
        .join("modules")
        .join(file_name);
    if let Some(bytes) = read_verified_module_with_sha(&system_mod, expected_sha256) {
        return Some((system_mod, bytes));
    }

    let mut legacy_candidates = Vec::new();
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        legacy_candidates.push(
            PathBuf::from(local_app_data)
                .join("OmvixHub")
                .join("pawnio")
                .join(file_name),
        );
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            legacy_candidates.push(dir.join("pawnio").join(file_name));
        }
    }

    for legacy in legacy_candidates {
        if let Some(bytes) = read_verified_module_with_sha(&legacy, expected_sha256) {
            if try_migrate_legacy_module(&bytes, &protected) {
                return Some((protected, bytes));
            }
            return Some((legacy, bytes));
        }
    }

    None
}

enum PawnIoCpuBackend {
    Intel { tj_max: i32 },
    AmdSmn,
}

/// Pure-Rust Win32 `DeviceIoControl` reader for CPU package die temperature via signed PawnIO:
/// - Intel (`GenuineIntel`): `IntelMSR.bin` (`MSR 0x1A2` / `0x1B1`)
/// - AMD (`AuthenticAMD` Family 17h–1Ah): `AMDFamily17.bin` (`ioctl_read_smn(0x00059800)`)
pub struct PawnIoCpuTempReader {
    handle: HANDLE,
    backend: PawnIoCpuBackend,
    recent: [f32; 3],
    recent_len: usize,
}

unsafe impl Send for PawnIoCpuTempReader {}

impl Drop for PawnIoCpuTempReader {
    fn drop(&mut self) {
        if !self.handle.is_invalid() && self.handle != INVALID_HANDLE_VALUE {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

impl PawnIoCpuTempReader {
    /// Opens `\Device\PawnIO` and loads the CPU-vendor-matched verified module (`IntelMSR.bin` or `AMDFamily17.bin`).
    pub fn open() -> Option<Self> {
        let vendor = detect_cpu_vendor();
        let (module_path, blob, is_amd) = match vendor {
            CpuVendor::Amd => {
                let (p, b) = find_named_module("AMDFamily17.bin", AMD_FAMILY17_BIN_SHA256)?;
                (p, b, true)
            }
            _ => {
                let (p, b) = find_named_module("IntelMSR.bin", INTEL_MSR_BIN_SHA256)?;
                (p, b, false)
            }
        };

        let wide_path: Vec<u16> = PAWNIO_DEVICE_PATH
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide_path.as_ptr()),
                0xC000_0000u32, // GENERIC_READ | GENERIC_WRITE
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0x80), // FILE_ATTRIBUTE_NORMAL
                None,
            )
        }
        .ok()?;

        if handle == INVALID_HANDLE_VALUE || handle.is_invalid() {
            return None;
        }

        let mut returned = 0u32;
        let load_ok = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_PIO_LOAD_BINARY,
                Some(blob.as_ptr().cast()),
                blob.len() as u32,
                None,
                0,
                Some(&mut returned),
                None,
            )
        }
        .is_ok();

        if !load_ok {
            tracing::debug!(
                path = %module_path.display(),
                is_amd,
                "PawnIO rejected CPU temperature module load"
            );
            unsafe {
                let _ = CloseHandle(handle);
            }
            return None;
        }

        if is_amd {
            tracing::info!(
                module = %module_path.display(),
                "Initialized PawnIO AMDFamily17 CPU Tctl temperature reader"
            );
            return Some(Self {
                handle,
                backend: PawnIoCpuBackend::AmdSmn,
                recent: [0.0; 3],
                recent_len: 0,
            });
        }

        let mut reader = Self {
            handle,
            backend: PawnIoCpuBackend::Intel { tj_max: 100 },
            recent: [0.0; 3],
            recent_len: 0,
        };

        if let Some(msr_1a2) = reader.exec_u64_fn(b"ioctl_read_msr", MSR_IA32_TEMPERATURE_TARGET) {
            reader.backend = PawnIoCpuBackend::Intel {
                tj_max: decode_intel_tjmax(msr_1a2),
            };
        }

        let tj_max = match reader.backend {
            PawnIoCpuBackend::Intel { tj_max } => tj_max,
            PawnIoCpuBackend::AmdSmn => 100,
        };
        tracing::info!(
            tj_max,
            module = %module_path.display(),
            "Initialized PawnIO IntelMSR CPU die temperature reader"
        );
        Some(reader)
    }

    pub fn temp_source(&self) -> omvix_core::CpuTempSource {
        match self.backend {
            PawnIoCpuBackend::Intel { .. } => omvix_core::CpuTempSource::PawnIoIntel,
            PawnIoCpuBackend::AmdSmn => omvix_core::CpuTempSource::PawnIoAmd,
        }
    }

    fn exec_u64_fn(&self, fn_name: &[u8], arg0: u64) -> Option<u64> {
        let mut in_buf = [0u8; FN_NAME_LEN + 8];
        let copy_len = fn_name.len().min(FN_NAME_LEN);
        in_buf[..copy_len].copy_from_slice(&fn_name[..copy_len]);
        in_buf[FN_NAME_LEN..FN_NAME_LEN + 8].copy_from_slice(&arg0.to_le_bytes());

        let mut out_buf = [0u8; 8];
        let mut returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_PIO_EXECUTE_FN,
                Some(in_buf.as_ptr().cast()),
                in_buf.len() as u32,
                Some(out_buf.as_mut_ptr().cast()),
                out_buf.len() as u32,
                Some(&mut returned),
                None,
            )
        }
        .is_ok();

        if ok && returned >= 8 {
            Some(u64::from_le_bytes(out_buf))
        } else {
            None
        }
    }

    fn read_amd_smn_u32(&self, offset: u32) -> Option<u32> {
        use windows::core::HSTRING;
        use windows::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

        struct MutexGuard(Option<HANDLE>);
        impl Drop for MutexGuard {
            fn drop(&mut self) {
                if let Some(h) = self.0.take() {
                    unsafe {
                        let _ = ReleaseMutex(h);
                        let _ = CloseHandle(h);
                    }
                }
            }
        }

        let mtx_name = HSTRING::from(r"Global\Access_PCI");
        let _guard = match unsafe { CreateMutexW(None, false, PCWSTR(mtx_name.as_ptr())) } {
            Ok(h) if !h.is_invalid() => {
                let rc = unsafe { WaitForSingleObject(h, 200) };
                if rc == WAIT_OBJECT_0 || rc == WAIT_ABANDONED {
                    Some(MutexGuard(Some(h)))
                } else {
                    tracing::debug!(
                        wait_rc = rc.0,
                        "Timed out acquiring Global\\Access_PCI mutex; skipping AMD SMN read"
                    );
                    unsafe {
                        let _ = CloseHandle(h);
                    }
                    return None;
                }
            }
            _ => None,
        };
        self.exec_u64_fn(b"ioctl_read_smn", u64::from(offset))
            .map(|v| v as u32)
    }

    /// Reads smoothed CPU package die temperature (°C) using median-of-3 filtering.
    pub fn read_package_temp_c(&mut self) -> Option<f32> {
        let temp = match self.backend {
            PawnIoCpuBackend::Intel { tj_max } => {
                let raw = self.exec_u64_fn(b"ioctl_read_msr", MSR_IA32_PACKAGE_THERM_STATUS)?;
                decode_intel_package_temp(raw, tj_max)?
            }
            PawnIoCpuBackend::AmdSmn => {
                let raw = self.read_amd_smn_u32(AMD_SMN_THM_TCON_CUR_TMP)?;
                decode_amd_tctl_temp(raw)?
            }
        };
        if self.recent_len < 3 {
            self.recent[self.recent_len] = temp;
            self.recent_len += 1;
            Some(if self.recent_len == 3 {
                median3(self.recent[0], self.recent[1], self.recent[2])
            } else {
                temp
            })
        } else {
            self.recent[0] = self.recent[1];
            self.recent[1] = self.recent[2];
            self.recent[2] = temp;
            Some(median3(self.recent[0], self.recent[1], self.recent[2]))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_tjmax_and_package_temp() {
        // TjMax = 100 (0x64) in bits 23:16
        let msr_1a2 = 0x64u64 << 16;
        assert_eq!(decode_intel_tjmax(msr_1a2), 100);
        assert_eq!(decode_intel_tjmax(0), 100);

        // Valid bit 31 = 1, readout = 32 -> 100 - 32 = 68°C
        let msr_1b1 = (1u64 << 31) | (32u64 << 16);
        assert_eq!(decode_intel_package_temp(msr_1b1, 100), Some(68.0));

        // Invalid bit 31 = 0
        assert_eq!(decode_intel_package_temp(32u64 << 16, 100), None);
    }

    #[test]
    fn median3_filters_spikes() {
        assert_eq!(median3(55.0, 99.0, 56.0), 56.0);
        assert_eq!(median3(68.0, 67.0, 69.0), 68.0);
    }

    #[test]
    fn sha256_matches_nist_vectors_and_pinned_hashes_valid() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(PAWNIO_SETUP_SHA256.len(), 64);
        assert_eq!(PAWNIO_MODULES_ZIP_SHA256.len(), 64);
        assert_eq!(INTEL_MSR_BIN_SHA256.len(), 64);
        assert_eq!(AMD_FAMILY17_BIN_SHA256.len(), 64);
    }

    #[test]
    fn decodes_amd_tctl_temp_standard_and_range_sel() {
        // 65.0°C = 520 * 0.125 (range_sel = 0)
        assert_eq!(decode_amd_tctl_temp(520u32 << 21), Some(65.0));
        // range_sel = 1 -> raw 114.0°C - 49.0°C = 65.0°C (912 * 0.125 = 114.0)
        let shifted = (912u32 << 21) | (1u32 << 19);
        assert_eq!(decode_amd_tctl_temp(shifted), Some(65.0));
        // Out of range values rejected
        assert_eq!(decode_amd_tctl_temp(0), None);
        assert_eq!(decode_amd_tctl_temp(1200u32 << 21), None);
    }

    #[test]
    fn signer_policy_rejects_bad_subject_issuer_and_warns_only_on_thumbprint() {
        assert_eq!(
            verify_signer_policy(
                "Valid",
                PAWNIO_SIGNER_SUBJECT,
                PAWNIO_SIGNER_ISSUER,
                PAWNIO_SIGNER_THUMBPRINT
            ),
            SignerCheckResult::Match
        );

        assert_eq!(
            verify_signer_policy(
                "Valid",
                PAWNIO_SIGNER_SUBJECT,
                PAWNIO_SIGNER_ISSUER,
                "0000111122223333444455556666777788889999"
            ),
            SignerCheckResult::ThumbprintChanged {
                actual: "0000111122223333444455556666777788889999".to_string()
            }
        );

        assert!(matches!(
            verify_signer_policy(
                "NotSigned",
                PAWNIO_SIGNER_SUBJECT,
                PAWNIO_SIGNER_ISSUER,
                PAWNIO_SIGNER_THUMBPRINT
            ),
            SignerCheckResult::Rejected(_)
        ));
        assert!(matches!(
            verify_signer_policy(
                "Valid",
                "CN=Evil",
                PAWNIO_SIGNER_ISSUER,
                PAWNIO_SIGNER_THUMBPRINT
            ),
            SignerCheckResult::Rejected(_)
        ));
        assert!(matches!(
            verify_signer_policy(
                "Valid",
                PAWNIO_SIGNER_SUBJECT,
                "CN=Untrusted CA",
                PAWNIO_SIGNER_THUMBPRINT
            ),
            SignerCheckResult::Rejected(_)
        ));
    }

    #[test]
    fn read_verified_module_with_sha_enforces_hash_and_non_empty() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omvix_pawnio_mod_test_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let mod_path = dir.join("IntelMSR.bin");

        let payload = b"verified-pawnio-module-bytes";
        fs::write(&mod_path, payload).unwrap();
        let good_sha = sha256_hex(payload);

        assert_eq!(
            read_verified_module_with_sha(&mod_path, &good_sha).as_deref(),
            Some(payload.as_slice())
        );
        assert!(read_verified_module_with_sha(&mod_path, &"0".repeat(64)).is_none());

        fs::write(&mod_path, b"").unwrap();
        assert!(read_verified_module_with_sha(&mod_path, &sha256_hex(b"")).is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
