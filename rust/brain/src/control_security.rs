use std::path::Path;

pub fn plain(path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("control path: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err("control paths must not be symbolic links".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err("control paths must not be reparse points".into());
        }
    }
    Ok(())
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;
    use windows::Win32::Foundation::{CloseHandle, GENERIC_WRITE, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::*;
    use windows::Win32::Security::*;
    use windows::Win32::Storage::FileSystem::{
        CREATE_NEW, CreateDirectoryW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{PCWSTR, PWSTR};

    struct Local(*mut c_void);
    impl Drop for Local {
        fn drop(&mut self) {
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0)));
            }
        }
    }

    fn user() -> Result<Vec<usize>, String> {
        let mut handle = HANDLE::default();
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle) }
            .map_err(|_| "cannot open current Windows token")?;
        struct Token(HANDLE);
        impl Drop for Token {
            fn drop(&mut self) {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
        let token = Token(handle);
        let mut needed = 0;
        unsafe {
            let _ = GetTokenInformation(token.0, TokenUser, None, 0, &mut needed);
        }
        if needed == 0 || needed > 65536 {
            return Err("invalid Windows token size".into());
        }
        let mut data = vec![0usize; (needed as usize).div_ceil(std::mem::size_of::<usize>())];
        unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                Some(data.as_mut_ptr().cast()),
                needed,
                &mut needed,
            )
        }
        .map_err(|_| "cannot read current Windows SID")?;
        Ok(data)
    }

    fn sid(data: &[usize]) -> PSID {
        unsafe { (*(data.as_ptr().cast::<TOKEN_USER>())).User.Sid }
    }
    fn wide(path: &Path) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    fn private_descriptor() -> Result<Local, String> {
        let data = user()?;
        let mut text = PWSTR::null();
        unsafe { ConvertSidToStringSidW(sid(&data), &mut text) }
            .map_err(|_| "cannot format current SID")?;
        let _text = Local(text.0.cast());
        let user = unsafe { text.to_string() }.map_err(|_| "invalid current SID")?;
        // Elevated tokens may default new objects to the Administrators group.
        // Set TokenUser explicitly when creating our objects, rather than
        // trusting or changing an existing object's owner.
        let sddl: Vec<u16> = format!("O:{user}D:P(A;;FA;;;{user})(A;;FA;;;SY)")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
        }
        .map_err(|_| "cannot prepare private control security descriptor")?;
        Ok(Local(sd.0))
    }

    pub fn create_dir_all(path: &Path) -> Result<(), String> {
        if path.exists() {
            return owned(path, false);
        }
        let mut missing = Vec::new();
        let mut ancestor = path;
        while !ancestor.exists() {
            missing.push(ancestor.to_path_buf());
            ancestor = ancestor
                .parent()
                .ok_or("control directory has no existing parent")?;
        }
        plain(ancestor)?;
        let descriptor = private_descriptor()?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        for directory in missing.into_iter().rev() {
            let name = wide(&directory);
            unsafe { CreateDirectoryW(PCWSTR(name.as_ptr()), Some(&attributes)) }
                .map_err(|_| "cannot create private control directory")?;
            owned(&directory, true)?;
        }
        Ok(())
    }

    pub fn create_new_file(path: &Path) -> Result<std::fs::File, String> {
        use std::os::windows::io::FromRawHandle;
        let descriptor = private_descriptor()?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let name = wide(path);
        let handle = unsafe {
            CreateFileW(
                PCWSTR(name.as_ptr()),
                GENERIC_WRITE.0,
                FILE_SHARE_READ,
                Some(&attributes),
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .map_err(|_| "cannot create private control descriptor")?;
        // SAFETY: CreateFileW returned a new owned handle. File closes it once.
        let file = unsafe { std::fs::File::from_raw_handle(handle.0) };
        owned(path, true)?;
        Ok(file)
    }

    pub fn owned(path: &Path, restricted: bool) -> Result<(), String> {
        plain(path)?;
        let data = user()?;
        let path = wide(path);
        let mut owner = PSID::default();
        let mut acl = std::ptr::null_mut();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let status = unsafe {
            GetNamedSecurityInfoW(
                PCWSTR(path.as_ptr()),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                Some(&mut owner),
                None,
                Some(&mut acl),
                None,
                &mut sd,
            )
        };
        if status.0 != 0 {
            return Err("cannot inspect control path permissions".into());
        }
        let _sd = Local(sd.0);
        unsafe { EqualSid(owner, sid(&data)) }
            .map_err(|_| "control path is not owned by the current user")?;
        if !restricted {
            return Ok(());
        }
        if acl.is_null() {
            return Err("control path has no restricted DACL".into());
        }
        let mut flags = SECURITY_DESCRIPTOR_CONTROL::default();
        let mut revision = 0;
        unsafe { GetSecurityDescriptorControl(sd, &mut flags.0, &mut revision) }
            .map_err(|_| "cannot inspect control DACL flags")?;
        if flags.0 & SE_DACL_PROTECTED.0 == 0 {
            return Err("control DACL permits inherited access".into());
        }
        let mut system = [0u8; SECURITY_MAX_SID_SIZE as usize];
        let mut system_len = system.len() as u32;
        unsafe {
            CreateWellKnownSid(
                WinLocalSystemSid,
                None,
                Some(PSID(system.as_mut_ptr().cast())),
                &mut system_len,
            )
        }
        .map_err(|_| "cannot create SYSTEM SID")?;
        let count = unsafe { (*acl).AceCount };
        if count != 2 {
            return Err("control DACL contains unexpected entries".into());
        }
        let mut seen_user = false;
        let mut seen_system = false;
        for n in 0..u32::from(count) {
            let mut raw = std::ptr::null_mut();
            unsafe { GetAce(acl, n, &mut raw) }.map_err(|_| "cannot inspect control ACE")?;
            if raw.is_null() {
                return Err("empty control ACE".into());
            }
            let ace = unsafe { &*raw.cast::<ACCESS_ALLOWED_ACE>() };
            if ace.Header.AceType != 0
                || ace.Header.AceSize < std::mem::size_of::<ACCESS_ALLOWED_ACE>() as u16
            {
                return Err("unexpected control ACE type".into());
            }
            let trustee = PSID((&ace.SidStart as *const u32).cast_mut().cast());
            if unsafe { EqualSid(trustee, sid(&data)) }.is_ok() {
                seen_user = true;
            } else if unsafe { EqualSid(trustee, PSID(system.as_mut_ptr().cast())) }.is_ok() {
                seen_system = true;
            } else {
                return Err("control DACL permits another account".into());
            }
        }
        if !seen_user || !seen_system {
            return Err("control DACL is incomplete".into());
        }
        Ok(())
    }

    pub fn secure(path: &Path) -> Result<(), String> {
        owned(path, false)?;
        let data = user()?;
        let mut text = PWSTR::null();
        unsafe { ConvertSidToStringSidW(sid(&data), &mut text) }
            .map_err(|_| "cannot format current SID")?;
        let _text = Local(text.0.cast());
        let user = unsafe { text.to_string() }.map_err(|_| "invalid current SID")?;
        let sddl: Vec<u16> = format!("D:P(A;;FA;;;{user})(A;;FA;;;SY)")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
        }
        .map_err(|_| "cannot prepare control DACL")?;
        let _sd = Local(sd.0);
        let name = wide(path);
        unsafe {
            SetFileSecurityW(
                PCWSTR(name.as_ptr()),
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                sd,
            )
        }
        .ok()
        .map_err(|_| "cannot restrict control path permissions")?;
        owned(path, true)
    }
}

#[cfg(windows)]
pub use win::{create_dir_all, create_new_file, owned, secure};

#[cfg(unix)]
pub fn create_dir_all(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|e| format!("control directory: {e}"))?;
    owned(path, false)
}

#[cfg(unix)]
pub fn create_new_file(path: &Path) -> Result<std::fs::File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("create control descriptor: {e}"))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn created_control_paths_have_exact_user_owner_and_protected_acl() {
        let root = std::env::temp_dir().join(format!(
            "freefall-acl-{}",
            freefall_client_core::owner::random_hex().unwrap()
        ));
        let dir = root.join("native");
        create_dir_all(&dir).unwrap();
        owned(&root, true).unwrap();
        owned(&dir, true).unwrap();
        let path = dir.join("control.json");
        let mut file = create_new_file(&path).unwrap();
        file.write_all(b"{}\n").unwrap();
        owned(&path, true).unwrap();
        drop(file);
        assert!(create_new_file(&path).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(unix)]
pub fn owned(path: &Path, restricted: bool) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    plain(path)?;
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    let own_uid = std::fs::metadata(home).map_err(|e| e.to_string())?.uid();
    if meta.uid() != own_uid || restricted && meta.mode() & 0o077 != 0 {
        return Err("control path permissions are not private to the current user".into());
    }
    Ok(())
}

#[cfg(unix)]
pub fn secure(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    owned(path, false)?;
    let mode = if path.is_dir() { 0o700 } else { 0o600 };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|e| e.to_string())?;
    owned(path, true)
}
