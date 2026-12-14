use omvix_core::{OmvixError, Result};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, LocalFree, BOOL, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HANDLE, HLOCAL,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SetSecurityInfo, SDDL_REVISION_1,
    SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
    LookupPrivilegeValueW, ACL, DACL_SECURITY_INFORMATION, LUID_AND_ATTRIBUTES,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, SE_BACKUP_NAME, SE_PRIVILEGE_ENABLED, SE_RESTORE_NAME,
    SE_TAKE_OWNERSHIP_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::Storage::FileSystem::{
    CreateDirectoryW, CreateFileW, DeleteFileW, GetFileAttributesW, GetFileInformationByHandle,
    MoveFileExW, RemoveDirectoryW, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, INVALID_FILE_ATTRIBUTES,
    MOVEFILE_DELAY_UNTIL_REBOOT, OPEN_EXISTING,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// Owner: `BUILTIN\Administrators` (`BA`).
/// Protected DACL (`D:P`): `SYSTEM` full (`FA`), `Administrators` full (`FA`), `Users` read-only (`FR`) with inheritance (`OICI`).
pub const PROGRAM_DATA_SDDL: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FR;;;BU)";

struct LocalFreeSdGuard(PSECURITY_DESCRIPTOR);

impl Drop for LocalFreeSdGuard {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            unsafe {
                let _ = LocalFree(HLOCAL(self.0 .0));
            }
        }
    }
}

struct HandleGuard(HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Returns `true` if `path` exists and carries `FILE_ATTRIBUTE_REPARSE_POINT` (junction, symlink, etc.).
pub fn is_reparse_point(path: &Path) -> bool {
    let wide = HSTRING::from(path.as_os_str());
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
}

/// Returns `true` if `path` itself OR any existing ancestor component is a symlink / reparse point.
pub fn has_reparse_ancestor(path: &Path) -> bool {
    let mut cur = Some(path);
    while let Some(p) = cur {
        if p.as_os_str().is_empty() {
            break;
        }
        if is_reparse_point(p) {
            return true;
        }
        cur = p.parent();
    }
    false
}

fn enable_privilege(token: HANDLE, name: PCWSTR) {
    let mut luid = Default::default();
    if unsafe { LookupPrivilegeValueW(PCWSTR::null(), name, &mut luid) }.is_err() {
        return;
    }
    let tp = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    let _ = unsafe { AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None) };
}

fn enable_ownership_privileges() {
    let mut token = HANDLE::default();
    if unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
    }
    .is_err()
    {
        return;
    }
    let _guard = HandleGuard(token);
    enable_privilege(token, SE_TAKE_OWNERSHIP_NAME);
    enable_privilege(token, SE_RESTORE_NAME);
    enable_privilege(token, SE_BACKUP_NAME);
}

fn parse_program_data_sd() -> Result<(LocalFreeSdGuard, PSID, *const ACL)> {
    let sddl = HSTRING::from(PROGRAM_DATA_SDDL);
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
    }
    .map_err(|e| OmvixError::PermissionDenied(format!("Failed parsing ProgramData SDDL: {e}")))?;

    let guard = LocalFreeSdGuard(sd);
    let mut owner_sid = PSID::default();
    let mut owner_defaulted = BOOL::default();
    unsafe { GetSecurityDescriptorOwner(guard.0, &mut owner_sid, &mut owner_defaulted) }.map_err(
        |e| OmvixError::PermissionDenied(format!("GetSecurityDescriptorOwner failed: {e}")),
    )?;

    let mut dacl_present = BOOL::default();
    let mut dacl_ptr: *mut ACL = std::ptr::null_mut();
    let mut dacl_defaulted = BOOL::default();
    unsafe {
        GetSecurityDescriptorDacl(
            guard.0,
            &mut dacl_present,
            &mut dacl_ptr,
            &mut dacl_defaulted,
        )
    }
    .map_err(|e| OmvixError::PermissionDenied(format!("GetSecurityDescriptorDacl failed: {e}")))?;

    if !dacl_present.as_bool() || dacl_ptr.is_null() {
        return Err(OmvixError::PermissionDenied(
            "Parsed ProgramData SDDL missing DACL".to_string(),
        ));
    }

    Ok((guard, owner_sid, dacl_ptr.cast_const()))
}

fn remove_single_reparse_or_file(path: &Path, attrs: u32) -> Result<()> {
    let wide = HSTRING::from(path.as_os_str());
    let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
    let res = unsafe {
        if is_dir {
            RemoveDirectoryW(PCWSTR(wide.as_ptr()))
        } else {
            DeleteFileW(PCWSTR(wide.as_ptr()))
        }
    };
    res.map_err(|e| {
        OmvixError::PermissionDenied(format!(
            "Failed removing untrusted path {}: {e}",
            path.display()
        ))
    })
}

fn create_dir_with_sd(dir: &Path, sd: PSECURITY_DESCRIPTOR) -> Result<()> {
    if let Some(parent) = dir.parent() {
        if is_reparse_point(parent) {
            return Err(OmvixError::PermissionDenied(format!(
                "Refusing to create hardened folder inside reparse parent: {}",
                parent.display()
            )));
        }
        if !parent.as_os_str().is_empty() && !parent.exists() {
            fs::create_dir_all(parent)?;
        }
    }
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    let wide = HSTRING::from(dir.as_os_str());
    match unsafe { CreateDirectoryW(PCWSTR(wide.as_ptr()), Some(&sa)) } {
        Ok(()) => Ok(()),
        Err(e) if e.code() == ERROR_ALREADY_EXISTS.into() => Ok(()),
        Err(e) => Err(OmvixError::PermissionDenied(format!(
            "CreateDirectoryW({}) with hardened ACL failed: {e}",
            dir.display()
        ))),
    }
}

/// Opens a file or directory handle with `FILE_FLAG_OPEN_REPARSE_POINT` and verifies via handle
/// metadata that it is not a reparse point and matches `expect_dir`.
fn open_non_reparse_handle(path: &Path, expect_dir: bool, access: u32) -> Result<HandleGuard> {
    let wide = HSTRING::from(path.as_os_str());
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }
    .map_err(|e| {
        OmvixError::PermissionDenied(format!(
            "CreateFileW({}) failed while securing object: {e}",
            path.display()
        ))
    })?;

    let guard = HandleGuard(handle);
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(guard.0, &mut info) }.map_err(|e| {
        OmvixError::PermissionDenied(format!(
            "GetFileInformationByHandle({}) failed: {e}",
            path.display()
        ))
    })?;

    if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
        return Err(OmvixError::PermissionDenied(format!(
            "Refusing to apply security descriptor to reparse point {}",
            path.display()
        )));
    }
    let is_dir = (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
    if is_dir != expect_dir {
        return Err(OmvixError::PermissionDenied(format!(
            "Unexpected filesystem object kind at {} (expected dir={expect_dir}, got dir={is_dir})",
            path.display()
        )));
    }

    Ok(guard)
}

fn apply_owner_and_protected_dacl(
    path: &Path,
    expect_dir: bool,
    owner_sid: PSID,
    dacl: *const ACL,
) -> Result<()> {
    // READ_CONTROL (0x0002_0000) | WRITE_DAC (0x0004_0000) | WRITE_OWNER (0x0008_0000)
    const ACL_HANDLE_ACCESS: u32 = 0x0002_0000 | 0x0004_0000 | 0x0008_0000;
    let handle = open_non_reparse_handle(path, expect_dir, ACL_HANDLE_ACCESS)?;
    let err = unsafe {
        SetSecurityInfo(
            handle.0,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION
                | DACL_SECURITY_INFORMATION
                | PROTECTED_DACL_SECURITY_INFORMATION,
            owner_sid,
            PSID::default(),
            Some(dacl),
            None,
        )
    };
    if err != ERROR_SUCCESS {
        return Err(OmvixError::PermissionDenied(format!(
            "SetSecurityInfo({}) failed with Win32 error {}",
            path.display(),
            err.0
        )));
    }
    Ok(())
}

/// Ensures `C:\ProgramData\OmvixHub` exists, is not a junction/reparse point, is owned by
/// `BUILTIN\Administrators`, and enforces the hardened protected DACL `O:BAD:P(...)`.
///
/// - If `dir` is a reparse point (e.g., attacker-planted junction): removes only the reparse link
///   and recreates the directory atomically with `SECURITY_ATTRIBUTES`.
/// - If `dir` already exists with wrong owner/ACL: repairs owner and resets the protected DACL via
///   an open non-reparse handle (`SetSecurityInfo`).
/// - Also inspects/repairs known service files inside `dir`.
pub fn ensure_secure_program_data_dir(dir: &Path) -> Result<()> {
    enable_ownership_privileges();
    let (sd_guard, owner_sid, dacl) = parse_program_data_sd()?;

    let wide = HSTRING::from(dir.as_os_str());
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };

    if attrs == INVALID_FILE_ATTRIBUTES {
        create_dir_with_sd(dir, sd_guard.0)?;
    } else if (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
        tracing::warn!(
            path = %dir.display(),
            "Reparse point detected at ProgramData folder; removing link and recreating securely"
        );
        remove_single_reparse_or_file(dir, attrs)?;
        create_dir_with_sd(dir, sd_guard.0)?;
    } else if (attrs & FILE_ATTRIBUTE_DIRECTORY.0) == 0 {
        tracing::warn!(
            path = %dir.display(),
            "Unexpected file instead of directory at ProgramData path; replacing securely"
        );
        remove_single_reparse_or_file(dir, attrs)?;
        create_dir_with_sd(dir, sd_guard.0)?;
    }
    apply_owner_and_protected_dacl(dir, true, owner_sid, dacl)?;

    for child_name in [
        "battery-service.toml",
        "battery-service.toml.tmp",
        "battery-service.log",
        "battery-service.log.old",
    ] {
        let child = dir.join(child_name);
        let child_wide = HSTRING::from(child.as_os_str());
        let child_attrs = unsafe { GetFileAttributesW(PCWSTR(child_wide.as_ptr())) };
        if child_attrs == INVALID_FILE_ATTRIBUTES {
            continue;
        }
        if (child_attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
            || (child_attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0
        {
            tracing::warn!(
                path = %child.display(),
                "Removing untrusted reparse point or unexpected directory inside ProgramData folder"
            );
            if (child_attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                remove_single_reparse_or_file(&child, child_attrs).map_err(|e| {
                    OmvixError::PermissionDenied(format!(
                        "Failed removing untrusted reparse point {}: {e}",
                        child.display()
                    ))
                })?;
            } else {
                remove_dir_tree_no_reparse(&child).map_err(|e| {
                    OmvixError::PermissionDenied(format!(
                        "Failed removing unexpected directory {}: {e}",
                        child.display()
                    ))
                })?;
            }
        } else {
            apply_owner_and_protected_dacl(&child, false, owner_sid, dacl)?;
        }
    }

    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let child = entry.path();
            if is_reparse_point(&child) {
                return Err(OmvixError::PermissionDenied(format!(
                    "Refusing unexpected reparse point inside ProgramData folder: {}",
                    child.display()
                )));
            }
            let is_dir = entry.file_type().is_ok_and(|ft| ft.is_dir());
            apply_owner_and_protected_dacl(&child, is_dir, owner_sid, dacl)?;
        }
    }

    Ok(())
}

/// Opens or creates a log file for appending while refusing to follow symlinks or reparse points
/// both on the parent folder and on the target handle itself (`FILE_FLAG_OPEN_REPARSE_POINT`).
pub fn open_log_no_reparse(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() && is_reparse_point(parent) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "Refusing to write log inside reparse point directory {}",
                    parent.display()
                ),
            ));
        }
    }
    if is_reparse_point(path) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("Refusing to follow reparse point at {}", path.display()),
        ));
    }

    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;

    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if let Err(err) = unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "Failed verifying handle attributes for {}: {err}",
                path.display()
            ),
        ));
    }
    if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "Opened handle resolved to reparse point at {}",
                path.display()
            ),
        ));
    }

    Ok(file)
}

/// Recursively removes a directory tree without ever traversing junctions or symlinks.
/// Any reparse point encountered is unlinked directly via `RemoveDirectoryW` / `DeleteFileW`.
pub(crate) fn remove_dir_tree_no_reparse(dir: &Path) -> io::Result<()> {
    let wide = HSTRING::from(dir.as_os_str());
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    if attrs == INVALID_FILE_ATTRIBUTES {
        return Ok(());
    }
    if (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
        return unsafe {
            if (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
                RemoveDirectoryW(PCWSTR(wide.as_ptr()))
            } else {
                DeleteFileW(PCWSTR(wide.as_ptr()))
            }
        }
        .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, format!("{e}")));
    }
    if (attrs & FILE_ATTRIBUTE_DIRECTORY.0) == 0 {
        return fs::remove_file(dir);
    }

    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let child = entry.path();
        let child_wide = HSTRING::from(child.as_os_str());
        let child_attrs = unsafe { GetFileAttributesW(PCWSTR(child_wide.as_ptr())) };
        if child_attrs == INVALID_FILE_ATTRIBUTES {
            continue;
        }
        if (child_attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
            unsafe {
                if (child_attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
                    RemoveDirectoryW(PCWSTR(child_wide.as_ptr()))
                } else {
                    DeleteFileW(PCWSTR(child_wide.as_ptr()))
                }
            }
            .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, format!("{e}")))?;
        } else if (child_attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
            remove_dir_tree_no_reparse(&child)?;
        } else {
            fs::remove_file(&child)?;
        }
    }
    fs::remove_dir(dir)
}

pub(crate) fn schedule_delete_on_reboot(path: &Path) -> bool {
    let install_dir = crate::paths::install_dir();
    let program_data_dir = crate::paths::omvix_program_data_dir();
    if !path_starts_with_dir(path, &install_dir) && !path_starts_with_dir(path, &program_data_dir) {
        tracing::warn!(
            path = %path.display(),
            "Refusing to schedule MoveFileExW delete-on-reboot outside admin-protected directories"
        );
        return false;
    }
    if is_reparse_point(path) || has_reparse_ancestor(path) {
        tracing::warn!(
            path = %path.display(),
            "Refusing to schedule MoveFileExW delete-on-reboot on reparse point or reparse ancestor"
        );
        return false;
    }
    let wide = HSTRING::from(path.as_os_str());
    unsafe {
        MoveFileExW(
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            MOVEFILE_DELAY_UNTIL_REBOOT,
        )
    }
    .is_ok()
}

pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    matches!(
        (fs::canonicalize(a), fs::canonicalize(b)),
        (Ok(ca), Ok(cb)) if ca == cb
    )
}

/// Case-insensitive Windows path prefix check that enforces a directory component boundary.
pub(crate) fn path_starts_with_dir(path: &Path, dir: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    };
    let p_str = norm(path);
    let d_str = norm(dir);
    if d_str.is_empty() {
        return false;
    }
    p_str == d_str
        || (p_str.starts_with(&d_str) && p_str.as_bytes().get(d_str.len()) == Some(&b'\\'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;

    #[test]
    fn program_data_sddl_parses_with_admin_owner_and_dacl() {
        let (_guard, owner_sid, dacl) =
            parse_program_data_sd().expect("PROGRAM_DATA_SDDL must parse cleanly");
        assert!(!owner_sid.0.is_null());
        assert!(!dacl.is_null());
    }

    #[test]
    fn open_log_no_reparse_writes_regular_file() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir: PathBuf = std::env::temp_dir().join(format!("omvix_secfs_test_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("test.log");

        assert!(!is_reparse_point(&dir));
        let mut f = open_log_no_reparse(&log_path).expect("regular log opens");
        writeln!(f, "safe log entry").unwrap();
        drop(f);
        assert!(!is_reparse_point(&log_path));
        assert!(fs::read_to_string(&log_path)
            .unwrap()
            .contains("safe log entry"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn path_starts_with_dir_enforces_directory_boundary() {
        assert!(path_starts_with_dir(
            Path::new(r"C:\Program Files\OmvixHub\omvix-hub.exe"),
            Path::new(r"c:\program files\omvixhub")
        ));
        assert!(path_starts_with_dir(
            Path::new(r"C:\Program Files\OmvixHub\"),
            Path::new(r"C:\Program Files\OmvixHub")
        ));
        assert!(!path_starts_with_dir(
            Path::new(r"C:\Program Files\OmvixHub2\omvix-hub.exe"),
            Path::new(r"C:\Program Files\OmvixHub")
        ));
    }

    #[test]
    fn remove_dir_tree_no_reparse_cleans_nested_tree_cleanly() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("omvix_rmtree_test_{nanos}"));
        let nested = root.join("sub").join("deep");
        fs::create_dir_all(&nested).unwrap();
        fs::write(root.join("a.txt"), b"hello").unwrap();
        fs::write(nested.join("b.txt"), b"world").unwrap();

        remove_dir_tree_no_reparse(&root).expect("tree removal succeeds");
        assert!(!root.exists());
    }

    #[test]
    fn has_reparse_ancestor_and_schedule_delete_on_reboot_enforce_boundaries() {
        let user_temp_file = std::env::temp_dir().join("omvix_not_protected.txt");
        assert!(!schedule_delete_on_reboot(&user_temp_file));
        assert!(!has_reparse_ancestor(Path::new(
            r"C:\OmvixNonExistentPath\child\file.txt"
        )));
    }
}
