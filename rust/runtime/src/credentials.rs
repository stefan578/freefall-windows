//! Per-user API keys in Windows Credential Manager. No plaintext file fallback.

fn target(vendor: &str) -> Result<String, String> {
    let vendor = crate::config::canonical_vendor(vendor);
    if vendor.is_empty()
        || vendor.len() > 64
        || !vendor
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        return Err("invalid credential vendor".into());
    }
    Ok(format!("Freefall/API/{vendor}"))
}

#[cfg(windows)]
pub fn read(vendor: &str) -> Result<Option<String>, String> {
    use windows::Win32::Security::Credentials::{
        CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
    };
    use windows::core::PCWSTR;
    let name: Vec<u16> = target(vendor)?.encode_utf16().chain(Some(0)).collect();
    let mut raw: *mut CREDENTIALW = std::ptr::null_mut();
    let result = unsafe { CredReadW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None, &mut raw) };
    if let Err(error) = result {
        if error.code().0 as u32 == 0x8007_0490 {
            return Ok(None);
        }
        return Err("cannot read Windows Credential Manager".into());
    }
    struct Credential(*mut CREDENTIALW);
    impl Drop for Credential {
        fn drop(&mut self) {
            unsafe { CredFree(self.0.cast()) }
        }
    }
    let entry = Credential(raw);
    if entry.0.is_null() {
        return Err("Credential Manager returned an empty credential".into());
    }
    let credential = unsafe { &*entry.0 };
    let length = credential.CredentialBlobSize as usize;
    if length > 5120 || (length != 0 && credential.CredentialBlob.is_null()) {
        return Err("Credential Manager returned an invalid credential".into());
    }
    if length == 0 {
        return Ok(None);
    }
    let bytes = unsafe { std::slice::from_raw_parts(credential.CredentialBlob, length) };
    String::from_utf8(bytes.to_vec())
        .map(Some)
        .map_err(|_| "saved API key is not UTF-8".into())
}

#[cfg(windows)]
pub fn write(vendor: &str, key: &str) -> Result<(), String> {
    use windows::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW,
    };
    use windows::core::PWSTR;
    if key.trim().is_empty() || key.len() > 5120 || key.contains(['\r', '\n', '\0']) {
        return Err(
            "API key must be nonblank, at most 5120 bytes, and contain no control separators"
                .into(),
        );
    }
    let mut name: Vec<u16> = target(vendor)?.encode_utf16().chain(Some(0)).collect();
    let mut user: Vec<u16> = "Freefall".encode_utf16().chain(Some(0)).collect();
    let mut bytes = key.as_bytes().to_vec();
    let entry = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_mut_ptr()),
        CredentialBlobSize: bytes.len() as u32,
        CredentialBlob: bytes.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: PWSTR(user.as_mut_ptr()),
        ..Default::default()
    };
    let result = unsafe { CredWriteW(&entry, 0) }
        .map_err(|_| "cannot save API key in Windows Credential Manager".to_owned());
    bytes.fill(0);
    result
}

#[cfg(windows)]
pub fn delete(vendor: &str) -> Result<(), String> {
    use windows::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};
    use windows::core::PCWSTR;
    let name: Vec<u16> = target(vendor)?.encode_utf16().chain(Some(0)).collect();
    match unsafe { CredDeleteW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None) } {
        Ok(()) => Ok(()),
        Err(e) if e.code().0 as u32 == 0x8007_0490 => Ok(()),
        Err(_) => Err("cannot remove API key from Windows Credential Manager".into()),
    }
}

#[cfg(not(windows))]
pub fn read(vendor: &str) -> Result<Option<String>, String> {
    target(vendor)?;
    Ok(None)
}

#[cfg(not(windows))]
pub fn write(vendor: &str, _key: &str) -> Result<(), String> {
    target(vendor)?;
    Err("persistent API keys require Windows Credential Manager; environment variables remain available".into())
}

#[cfg(not(windows))]
pub fn delete(vendor: &str) -> Result<(), String> {
    target(vendor)?;
    Err("persistent API keys require Windows Credential Manager".into())
}
