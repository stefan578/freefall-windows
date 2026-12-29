//! Installed Codex lookup. Never installs or invokes a candidate here.
//! The Windows trust policy mirrors providers/winacl.py.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
type AliasReader<'a> = &'a mut dyn FnMut(&Path) -> Result<Option<Vec<u8>>, String>;

const APPEXECLINK: u32 = 0x8000_001b;
const WRITE_RIGHTS: u32 =
    0x2 | 0x4 | 0x10 | 0x40 | 0x100 | 0x10000 | 0x40000 | 0x80000 | 0x10000000 | 0x40000000;
const SYSTEM: &str = "S-1-5-18";
const ADMINISTRATORS: &str = "S-1-5-32-544";
const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
const OWNER_RIGHTS: &str = "S-1-3-4";
const CREATOR_OWNER: &str = "S-1-3-0";

#[derive(Debug, Clone)]
struct Ace {
    kind: u8,
    flags: u8,
    mask: u32,
    sid: String,
}

fn trusted_acl(owner: &str, aces: Option<&[Ace]>, user: &str, folder: bool) -> Result<(), String> {
    let trusted =
        |sid: &str| sid == user || [SYSTEM, ADMINISTRATORS, TRUSTED_INSTALLER].contains(&sid);
    if !trusted(owner) {
        return Err(format!("is owned by another account ({owner})"));
    }
    let aces = aces.ok_or("has no access list, so every account may change it")?;
    for ace in aces {
        let inherit_only = ace.flags & 8 != 0;
        if inherit_only && !folder || [1, 10].contains(&ace.kind) {
            continue;
        }
        if ![0, 9].contains(&ace.kind) {
            return Err(format!("has an unchecked access entry type {}", ace.kind));
        }
        let owner = ace.sid == OWNER_RIGHTS || inherit_only && ace.sid == CREATOR_OWNER;
        if ace.mask & WRITE_RIGHTS != 0 && !trusted(&ace.sid) && !owner {
            return Err(format!("lets account {} change or replace it", ace.sid));
        }
    }
    Ok(())
}

fn alias_target(bytes: &[u8]) -> Option<PathBuf> {
    if bytes.len() < 12
        || u32::from_le_bytes(bytes[..4].try_into().ok()?) != APPEXECLINK
        || u32::from_le_bytes(bytes[8..12].try_into().ok()?) != 3
    {
        return None;
    }
    let length = usize::from(u16::from_le_bytes(bytes[4..6].try_into().ok()?));
    let end = 8usize.checked_add(length)?;
    if length < 4 || end > bytes.len() || !(end - 12).is_multiple_of(2) {
        return None;
    }
    let wide: Vec<u16> = bytes[12..end]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let decoded = String::from_utf16(&wide).ok()?;
    let parts: Vec<&str> = decoded.split('\0').collect();
    let path = PathBuf::from(*parts.get(2)?);
    (parts.len() > 3 && path.is_absolute()).then_some(path)
}

#[derive(Clone)]
struct Locations {
    home: PathBuf,
    local: PathBuf,
    roaming: PathBuf,
    path: Vec<PathBuf>,
    cwd: Option<PathBuf>,
    arch: &'static str,
}
impl Locations {
    fn current() -> Self {
        let home = crate::config::home();
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Local"));
        let roaming = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Roaming"));
        let path = std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect())
            .unwrap_or_default();
        Self {
            home,
            local,
            roaming,
            path,
            cwd: std::env::current_dir()
                .ok()
                .and_then(|path| path.canonicalize().ok()),
            arch: if cfg!(target_arch = "aarch64") {
                "aarch64-pc-windows-msvc"
            } else {
                "x86_64-pc-windows-msvc"
            },
        }
    }
    fn folders(&self) -> Vec<PathBuf> {
        let bin = self.local.join("OpenAI/Codex/bin");
        let mut versions = directories(&bin);
        versions.sort_by_key(|path| {
            std::cmp::Reverse(std::fs::metadata(path).ok().and_then(|m| m.modified().ok()))
        });
        let mut out = versions;
        out.extend([
            bin,
            self.roaming.join("npm"),
            self.home.join(".local/bin"),
            self.home.join(".cargo/bin"),
            self.local.join("Microsoft/WindowsApps"),
        ]);
        out.extend(
            self.path
                .iter()
                .filter(|path| {
                    path.is_absolute()
                        && self
                            .cwd
                            .as_ref()
                            .is_none_or(|cwd| path.canonicalize().ok().as_ref() != Some(cwd))
                })
                .cloned(),
        );
        let mut seen = BTreeSet::new();
        out.retain(|path| path.is_absolute() && seen.insert(path.to_string_lossy().to_lowercase()));
        out
    }
}

fn directories(path: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(path)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            entry
                .file_type()
                .ok()
                .filter(|kind| kind.is_dir())
                .map(|_| entry.path())
        })
        .take(256)
        .collect()
}

fn npm_candidates(folder: &Path, arch: &str) -> Vec<PathBuf> {
    let package = folder.join("node_modules/@openai/codex");
    let platform = if arch.starts_with("aarch64") {
        "codex-win32-arm64"
    } else {
        "codex-win32-x64"
    };
    [
        package.join("node_modules/@openai").join(platform),
        folder.join("node_modules/@openai").join(platform),
        package,
    ]
    .into_iter()
    .map(|root| root.join("vendor").join(arch).join("codex/codex.exe"))
    .collect()
}

fn trusted_executable(
    path: &Path,
    trust: &mut dyn FnMut(&Path, bool) -> Result<(), String>,
    read_alias: AliasReader<'_>,
) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err("is not an absolute executable path".into());
    }
    if cfg!(windows)
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_none_or(|extension| !extension.eq_ignore_ascii_case("exe"))
    {
        return Err("must name codex.exe directly".into());
    }
    let parent = path.parent().ok_or("has no parent directory")?;
    trust(parent, true)?;
    if let Some(bytes) = read_alias(path)? {
        trust(path, false)?;
        let target = alias_target(&bytes).ok_or("is a Store alias whose target cannot be read")?;
        if read_alias(&target)?.is_some() {
            return Err("is a Store alias to another alias".into());
        }
        return trusted_executable(&target, trust, &mut |_| Ok(None));
    }
    let real = path
        .canonicalize()
        .map_err(|_| "cannot be resolved to an executable file")?;
    if !real.is_file() {
        return Err("is not a regular executable file".into());
    }
    trust(&real, false)?;
    trust(
        real.parent().ok_or("resolved executable has no folder")?,
        true,
    )?;
    Ok(real)
}

fn candidates_with(
    explicit: &str,
    locations: &Locations,
    trust: &mut dyn FnMut(&Path, bool) -> Result<(), String>,
    read_alias: AliasReader<'_>,
) -> Result<Vec<PathBuf>, String> {
    if !explicit.is_empty() {
        let path = PathBuf::from(explicit);
        return trusted_executable(&path, trust, read_alias)
            .map(|path| vec![path])
            .map_err(|error| format!("codex_bin {} {error}", path.display()));
    }
    let mut found = Vec::new();
    let mut seen = BTreeSet::new();
    let mut refusal = None;
    for folder in locations.folders() {
        if let Err(error) = trust(&folder, true) {
            if folder.join("codex.exe").exists() {
                refusal = Some(format!("{} {error}", folder.display()));
            }
            continue;
        }
        let mut paths = vec![folder.join(if cfg!(windows) { "codex.exe" } else { "codex" })];
        paths.extend(npm_candidates(&folder, locations.arch));
        for path in paths {
            if !path.exists() && read_alias(&path).ok().flatten().is_none() {
                continue;
            }
            match trusted_executable(&path, trust, read_alias) {
                Ok(path) => {
                    // Direct npm binaries bypass JavaScript/module resolution;
                    // check every containing package directory to the npm root.
                    if path
                        .to_string_lossy()
                        .to_lowercase()
                        .contains("node_modules")
                    {
                        let mut safe = true;
                        let folder = folder.canonicalize().ok();
                        for parent in path.ancestors().skip(1).take(20) {
                            if let Err(error) = trust(parent, true) {
                                refusal = Some(format!("{} {error}", parent.display()));
                                safe = false;
                                break;
                            }
                            if folder.as_deref() == Some(parent) {
                                break;
                            }
                        }
                        if !safe {
                            continue;
                        }
                    }
                    if seen.insert(path.to_string_lossy().to_lowercase()) {
                        found.push(path);
                    }
                }
                Err(error) => refusal = Some(format!("{} {error}", path.display())),
            }
        }
    }
    if found.is_empty() {
        return Err(refusal.unwrap_or_else(||"ChatGPT requires your installed Codex CLI. Install Codex or set codex_bin to its absolute executable path, then run codex login".into()));
    }
    Ok(found)
}

pub(super) fn candidates(explicit: &str) -> Result<Vec<PathBuf>, String> {
    let locations = Locations::current();
    #[cfg(windows)]
    {
        let user = native::current_user()?;
        candidates_with(
            explicit,
            &locations,
            &mut |path, folder| native::trust(path, folder, &user),
            &mut native::alias_data,
        )
    }
    #[cfg(not(windows))]
    {
        candidates_with(
            explicit,
            &locations,
            &mut |path, _| {
                use std::os::unix::fs::MetadataExt;
                let metadata = std::fs::metadata(path).map_err(|_| "cannot read file ownership")?;
                if metadata.mode() & 0o022 != 0 {
                    return Err("is writable by another account".into());
                }
                Ok(())
            },
            &mut |_| Ok(None),
        )
    }
}

pub(super) fn child_path(executable: &Path) -> std::ffi::OsString {
    let mut folders = executable
        .parent()
        .map(Path::to_path_buf)
        .into_iter()
        .collect::<Vec<_>>();
    folders.extend(Locations::current().folders());
    if let Some(root) = std::env::var_os("SystemRoot") {
        folders.extend([PathBuf::from(&root).join("System32"), PathBuf::from(root)]);
    }
    #[cfg(windows)]
    {
        let Ok(user) = native::current_user() else {
            return std::ffi::OsString::new();
        };
        folders.retain(|path| path.is_dir() && native::trust(path, true, &user).is_ok());
    }
    #[cfg(not(windows))]
    folders.retain(|path| path.is_dir());
    let mut seen = BTreeSet::new();
    folders.retain(|path| seen.insert(path.to_string_lossy().to_lowercase()));
    std::env::join_paths(folders).unwrap_or_default()
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, GetSecurityInfo, SE_FILE_OBJECT,
    };
    use windows::Win32::Security::*;
    use windows::Win32::Storage::FileSystem::*;
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{PCWSTR, PWSTR};
    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
    struct Local(*mut c_void);
    impl Drop for Local {
        fn drop(&mut self) {
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0)));
            }
        }
    }
    fn open(path: &Path, reparse: bool) -> Result<Handle, String> {
        let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let flags = FILE_FLAG_BACKUP_SEMANTICS
            | if reparse {
                FILE_FLAG_OPEN_REPARSE_POINT
            } else {
                FILE_FLAGS_AND_ATTRIBUTES(0)
            };
        unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                0x0002_0080,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                flags,
                None,
            )
            .map(Handle)
            .map_err(|_| "cannot read file security".into())
        }
    }
    fn sid_string(sid: PSID) -> Result<String, String> {
        unsafe {
            if sid.0.is_null() || !IsValidSid(sid).as_bool() {
                return Err("invalid security identifier".into());
            }
            let mut string = PWSTR::null();
            ConvertSidToStringSidW(sid, &mut string)
                .map_err(|_| "cannot read account identifier")?;
            let _storage = Local(string.0.cast());
            string
                .to_string()
                .map_err(|_| "invalid account identifier".into())
        }
    }
    pub(super) fn current_user() -> Result<String, String> {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
                .map_err(|_| "cannot read this Windows account's identity")?;
            let token = Handle(token);
            let mut size = 0;
            let _ = GetTokenInformation(token.0, TokenUser, None, 0, &mut size);
            if size < size_of::<TOKEN_USER>() as u32 || size > 65536 {
                return Err("invalid Windows account descriptor".into());
            }
            let mut buffer = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
            GetTokenInformation(
                token.0,
                TokenUser,
                Some(buffer.as_mut_ptr().cast()),
                size,
                &mut size,
            )
            .map_err(|_| "cannot read Windows account descriptor")?;
            sid_string((*(buffer.as_ptr().cast::<TOKEN_USER>())).User.Sid)
        }
    }
    pub(super) fn trust(path: &Path, folder: bool, user: &str) -> Result<(), String> {
        unsafe {
            let handle = open(path, true)?;
            let mut owner = PSID::default();
            let mut dacl = std::ptr::null_mut();
            let mut descriptor = PSECURITY_DESCRIPTOR::default();
            let status = GetSecurityInfo(
                handle.0,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                Some(&mut owner),
                None,
                Some(&mut dacl),
                None,
                Some(&mut descriptor),
            );
            if status.0 != 0 {
                return Err("cannot read who may change this file".into());
            }
            let _descriptor = Local(descriptor.0);
            let owner = sid_string(owner)?;
            if dacl.is_null() {
                return trusted_acl(&owner, None, user, folder);
            }
            if !IsValidAcl(dacl).as_bool() {
                return Err("invalid access list".into());
            }
            let mut size = ACL_SIZE_INFORMATION::default();
            GetAclInformation(
                dacl,
                (&mut size as *mut ACL_SIZE_INFORMATION).cast(),
                size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            )
            .map_err(|_| "cannot read access list")?;
            if size.AceCount > 65535 {
                return Err("access list has too many entries".into());
            }
            let mut aces = Vec::new();
            for index in 0..size.AceCount {
                let mut pointer: *mut c_void = std::ptr::null_mut();
                GetAce(dacl, index, &mut pointer).map_err(|_| "cannot read access entry")?;
                let header = &*pointer.cast::<ACE_HEADER>();
                if usize::from(header.AceSize) < size_of::<ACE_HEADER>() {
                    return Err("invalid access entry length".into());
                }
                let (mask, sid) = if [0, 1, 9, 10].contains(&header.AceType) {
                    if header.AceSize < 16 {
                        return Err("invalid access entry".into());
                    }
                    (
                        std::ptr::read_unaligned(pointer.cast::<u8>().add(4).cast::<u32>()),
                        sid_string(PSID(pointer.cast::<u8>().add(8).cast()))?,
                    )
                } else {
                    (0, String::new())
                };
                aces.push(Ace {
                    kind: header.AceType,
                    flags: header.AceFlags,
                    mask,
                    sid,
                });
            }
            trusted_acl(&owner, Some(&aces), user, folder)
        }
    }
    pub(super) fn alias_data(path: &Path) -> Result<Option<Vec<u8>>, String> {
        use std::os::windows::fs::MetadataExt;
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("cannot inspect executable path".into()),
        };
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 {
            return Ok(None);
        }
        let handle = open(path, true)?;
        let mut buffer = vec![0u8; 16384];
        let mut size = 0;
        unsafe {
            DeviceIoControl(
                handle.0,
                0x0009_00a8,
                None,
                0,
                Some(buffer.as_mut_ptr().cast()),
                buffer.len() as u32,
                Some(&mut size),
                None,
            )
            .map_err(|_| "cannot read executable reparse data")?;
        }
        buffer.truncate(size as usize);
        if buffer.len() >= 4
            && u32::from_le_bytes(buffer[..4].try_into().map_err(|_| "invalid reparse data")?)
                == APPEXECLINK
        {
            Ok(Some(buffer))
        } else {
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ace(kind: u8, flags: u8, mask: u32, sid: &str) -> Ace {
        Ace {
            kind,
            flags,
            mask,
            sid: sid.into(),
        }
    }
    #[test]
    fn acl_policy_matches_the_reference_for_owners_writes_inheritance_and_unknown_entries() {
        let user = "S-1-5-21-123";
        let other = "S-1-5-32-545";
        assert!(trusted_acl(user, Some(&[]), user, false).is_ok());
        assert!(trusted_acl(other, Some(&[]), user, false).is_err());
        assert!(trusted_acl(user, None, user, false).is_err());
        for owner in [user, SYSTEM, ADMINISTRATORS, TRUSTED_INSTALLER] {
            assert!(
                trusted_acl(owner, Some(&[ace(0, 0, WRITE_RIGHTS, owner)]), user, false).is_ok()
            );
        }
        for bit in 0..32 {
            let mask = 1u32 << bit;
            assert_eq!(
                trusted_acl(user, Some(&[ace(0, 0, mask, other)]), user, false).is_err(),
                mask & WRITE_RIGHTS != 0
            );
        }
        assert!(trusted_acl(user, Some(&[ace(1, 0, WRITE_RIGHTS, other)]), user, false).is_ok());
        assert!(trusted_acl(user, Some(&[ace(5, 0, 0, other)]), user, false).is_err());
        assert!(trusted_acl(user, Some(&[ace(0, 8, WRITE_RIGHTS, other)]), user, false).is_ok());
        assert!(trusted_acl(user, Some(&[ace(0, 8, WRITE_RIGHTS, other)]), user, true).is_err());
        assert!(
            trusted_acl(
                user,
                Some(&[ace(0, 8, WRITE_RIGHTS, CREATOR_OWNER)]),
                user,
                true
            )
            .is_ok()
        );
        assert!(
            trusted_acl(
                user,
                Some(&[ace(0, 0, WRITE_RIGHTS, CREATOR_OWNER)]),
                user,
                true
            )
            .is_err()
        );
    }
    fn temporary() -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("freefall-codex-discovery-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }
    fn fixture(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"fixture only; never executable").unwrap();
    }
    fn locations(root: &Path) -> Locations {
        Locations {
            home: root.join("home"),
            local: root.join("local"),
            roaming: root.join("roaming"),
            path: Vec::new(),
            cwd: None,
            arch: "x86_64-pc-windows-msvc",
        }
    }
    #[test]
    fn installer_and_npm_native_binaries_precede_path_and_explicit_never_falls_back() {
        let root = temporary();
        let mut locations = locations(&root);
        let installer = locations.local.join("OpenAI/Codex/bin/1.0/codex.exe");
        fixture(&installer);
        let npm = npm_candidates(&locations.roaming.join("npm"), locations.arch)[1].clone();
        fixture(&npm);
        let path = root.join("path/codex.exe");
        fixture(&path);
        locations.path.push(path.parent().unwrap().into());
        let candidates =
            candidates_with("", &locations, &mut |_, _| Ok(()), &mut |_| Ok(None)).unwrap();
        assert_eq!(candidates[0], installer.canonicalize().unwrap());
        assert_eq!(candidates[1], npm.canonicalize().unwrap());
        assert_eq!(candidates[2], path.canonicalize().unwrap());
        assert_eq!(
            candidates_with(
                path.to_str().unwrap(),
                &locations,
                &mut |_, _| Ok(()),
                &mut |_| Ok(None)
            )
            .unwrap(),
            [path.canonicalize().unwrap()]
        );
        assert!(
            candidates_with("relative.exe", &locations, &mut |_, _| Ok(()), &mut |_| Ok(
                None
            ))
            .is_err()
        );
        assert!(
            candidates_with(
                root.join("missing.exe").to_str().unwrap(),
                &locations,
                &mut |_, _| Ok(()),
                &mut |_| Ok(None)
            )
            .is_err()
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn path_ignores_relative_current_and_untrusted_directories() {
        let root = temporary();
        let mut locations = locations(&root);
        let cwd = root.join("cwd");
        let good = root.join("good");
        let bad = root.join("bad");
        for folder in [&cwd, &good, &bad] {
            fixture(&folder.join("codex.exe"));
        }
        locations.cwd = Some(cwd.canonicalize().unwrap());
        locations.path = vec![
            PathBuf::new(),
            PathBuf::from("relative"),
            cwd,
            bad.clone(),
            good.clone(),
            good.clone(),
        ];
        assert_eq!(
            candidates_with(
                "",
                &locations,
                &mut |path, _| if path == bad {
                    Err("untrusted".into())
                } else {
                    Ok(())
                },
                &mut |_| Ok(None)
            )
            .unwrap(),
            [good.join("codex.exe").canonicalize().unwrap()]
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    fn alias(path: &Path) -> Vec<u8> {
        let strings = format!("package\0app\0{}\0desktop\0", path.display()).replace("\0", "\0");
        let payload: Vec<u8> = strings.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut data = APPEXECLINK.to_le_bytes().to_vec();
        data.extend_from_slice(&u16::try_from(payload.len() + 4).unwrap().to_le_bytes());
        data.extend_from_slice(&[0, 0]);
        data.extend_from_slice(&3u32.to_le_bytes());
        data.extend(payload);
        data
    }
    #[test]
    fn store_alias_target_is_bounded_validated_and_not_another_alias() {
        let root = temporary();
        let target = root.join("installed/codex.exe");
        fixture(&target);
        let path = root.join("alias/codex.exe");
        fixture(&path);
        let data = alias(&target);
        assert_eq!(alias_target(&data), Some(target.clone()));
        for end in 0..data.len() {
            assert!(alias_target(&data[..end]).is_none());
        }
        let found = trusted_executable(&path, &mut |_, _| Ok(()), &mut |candidate| {
            Ok((candidate == path).then(|| data.clone()))
        })
        .unwrap();
        assert_eq!(found, target.canonicalize().unwrap());
        assert!(
            trusted_executable(&path, &mut |_, _| Ok(()), &mut |_| Ok(Some(data.clone()))).is_err()
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn actual_windows_descriptors_are_read_without_running_any_program() {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_FILE_OBJECT,
            SetNamedSecurityInfoW,
        };
        use windows::Win32::Security::*;
        use windows::core::PCWSTR;
        let root = temporary();
        let file = root.join("fixture.exe");
        fixture(&file);
        let user = native::current_user().unwrap();
        // Test only the fixture's ACL, never the user's existing folders.
        unsafe {
            let sddl: Vec<u16> = format!("D:P(A;;FA;;;{user})(A;;FA;;;SY)(A;;FA;;;BA)")
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let mut descriptor = PSECURITY_DESCRIPTOR::default();
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
            .unwrap();
            let mut present = windows::core::BOOL(0);
            let mut defaulted = windows::core::BOOL(0);
            let mut dacl = std::ptr::null_mut();
            GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted).unwrap();
            for path in [&root, &file] {
                let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
                SetNamedSecurityInfoW(
                    PCWSTR(path.as_ptr()),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    None,
                    None,
                    Some(dacl),
                    None,
                )
                .ok()
                .unwrap();
            }
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        }
        native::trust(&root, true, &user).unwrap();
        native::trust(&file, false, &user).unwrap();
        assert!(native::alias_data(&file).unwrap().is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
}
