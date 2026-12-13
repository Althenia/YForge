use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use crate::error::CoreError;

pub const GIT_HOSTS_SERVICE: &str = "dev.yforge.desktop.git-hosts";
pub const ATLASSIAN_OAUTH_SERVICE: &str = "dev.yforge.desktop.atlassian-oauth";

pub fn secure_storage_label() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "macOS Keychain"
    }
    #[cfg(target_os = "linux")]
    {
        "Secret Service"
    }
    #[cfg(target_os = "windows")]
    {
        "Windows Credential Manager"
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        "OS credential store"
    }
}

pub struct PlatformSecureCredentials {
    service: String,
}

impl PlatformSecureCredentials {
    pub fn for_atlassian() -> Self {
        Self::with_service(ATLASSIAN_OAUTH_SERVICE)
    }

    pub fn with_service(service: &str) -> Self {
        Self {
            service: service.to_owned(),
        }
    }
}

#[cfg(target_os = "macos")]
impl HostCredentials for PlatformSecureCredentials {
    fn get(&self, account: &str) -> Result<Option<String>, CoreError> {
        KeychainHostCredentials::with_service(&self.service).get(account)
    }

    fn set(&self, account: &str, value: &str) -> Result<(), CoreError> {
        KeychainHostCredentials::with_service(&self.service).set(account, value)
    }

    fn delete(&self, account: &str) -> Result<(), CoreError> {
        KeychainHostCredentials::with_service(&self.service).delete(account)
    }
}

#[cfg(target_os = "linux")]
impl HostCredentials for PlatformSecureCredentials {
    fn get(&self, account: &str) -> Result<Option<String>, CoreError> {
        let output = std::process::Command::new("secret-tool")
            .args(["lookup", "service", &self.service, "account", account])
            .output()
            .map_err(|error| unavailable(&format!("Secret Service lookup failed: {error}")))?;
        if output.status.success() {
            let value = String::from_utf8(output.stdout)
                .map_err(|_| unavailable("Secret Service returned non-UTF-8 data"))?;
            Ok(Some(value))
        } else if output.status.code() == Some(1) {
            Ok(None)
        } else {
            Err(unavailable(&format!(
                "Secret Service lookup failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )))
        }
    }

    fn set(&self, account: &str, value: &str) -> Result<(), CoreError> {
        use std::io::Write;
        let mut child = std::process::Command::new("secret-tool")
            .args([
                "store",
                "--label",
                "YForge Atlassian OAuth",
                "service",
                &self.service,
                "account",
                account,
            ])
            .stdin(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|error| unavailable(&format!("Secret Service store failed: {error}")))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(value.as_bytes())
                .map_err(|error| unavailable(&format!("Secret Service write failed: {error}")))?;
        }
        let output = child
            .wait_with_output()
            .map_err(|error| unavailable(&format!("Secret Service store failed: {error}")))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(unavailable(&format!(
                "Secret Service store failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )))
        }
    }

    fn delete(&self, account: &str) -> Result<(), CoreError> {
        let output = std::process::Command::new("secret-tool")
            .args(["clear", "service", &self.service, "account", account])
            .output()
            .map_err(|error| unavailable(&format!("Secret Service clear failed: {error}")))?;
        if output.status.success() || output.status.code() == Some(1) {
            Ok(())
        } else {
            Err(unavailable(&format!(
                "Secret Service clear failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )))
        }
    }
}

#[cfg(target_os = "windows")]
impl HostCredentials for PlatformSecureCredentials {
    fn get(&self, account: &str) -> Result<Option<String>, CoreError> {
        let script = r#"
[void][Windows.Security.Credentials.PasswordVault,Windows.Security.Credentials,ContentType=WindowsRuntime]
$v = New-Object Windows.Security.Credentials.PasswordVault
try {
  $c = $v.Retrieve($env:YFORGE_CRED_SERVICE, $env:YFORGE_CRED_ACCOUNT)
  $c.RetrievePassword()
  [Console]::Out.Write($c.Password)
} catch {
  exit 3
}
"#;
        let output = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("YFORGE_CRED_SERVICE", &self.service)
            .env("YFORGE_CRED_ACCOUNT", account)
            .output()
            .map_err(|error| {
                unavailable(&format!("Windows Credential Manager read failed: {error}"))
            })?;
        if output.status.success() {
            let value = String::from_utf8(output.stdout)
                .map_err(|_| unavailable("Windows Credential Manager returned non-UTF-8 data"))?;
            Ok(Some(value))
        } else if output.status.code() == Some(3) {
            Ok(None)
        } else {
            Err(unavailable(&format!(
                "Windows Credential Manager read failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )))
        }
    }

    fn set(&self, account: &str, value: &str) -> Result<(), CoreError> {
        use std::io::Write;
        let script = r#"
[void][Windows.Security.Credentials.PasswordVault,Windows.Security.Credentials,ContentType=WindowsRuntime]
$v = New-Object Windows.Security.Credentials.PasswordVault
$secret = [Console]::In.ReadToEnd()
try { $existing = $v.Retrieve($env:YFORGE_CRED_SERVICE, $env:YFORGE_CRED_ACCOUNT); $v.Remove($existing) } catch {}
$cred = New-Object Windows.Security.Credentials.PasswordCredential($env:YFORGE_CRED_SERVICE, $env:YFORGE_CRED_ACCOUNT, $secret)
$v.Add($cred)
"#;
        let mut child = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("YFORGE_CRED_SERVICE", &self.service)
            .env("YFORGE_CRED_ACCOUNT", account)
            .stdin(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|error| {
                unavailable(&format!("Windows Credential Manager write failed: {error}"))
            })?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(value.as_bytes()).map_err(|error| {
                unavailable(&format!("Windows Credential Manager write failed: {error}"))
            })?;
        }
        let output = child.wait_with_output().map_err(|error| {
            unavailable(&format!("Windows Credential Manager write failed: {error}"))
        })?;
        if output.status.success() {
            Ok(())
        } else {
            Err(unavailable(&format!(
                "Windows Credential Manager write failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )))
        }
    }

    fn delete(&self, account: &str) -> Result<(), CoreError> {
        let script = r#"
[void][Windows.Security.Credentials.PasswordVault,Windows.Security.Credentials,ContentType=WindowsRuntime]
$v = New-Object Windows.Security.Credentials.PasswordVault
try { $existing = $v.Retrieve($env:YFORGE_CRED_SERVICE, $env:YFORGE_CRED_ACCOUNT); $v.Remove($existing) } catch {}
"#;
        let output = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("YFORGE_CRED_SERVICE", &self.service)
            .env("YFORGE_CRED_ACCOUNT", account)
            .output()
            .map_err(|error| {
                unavailable(&format!(
                    "Windows Credential Manager delete failed: {error}"
                ))
            })?;
        if output.status.success() {
            Ok(())
        } else {
            Err(unavailable(&format!(
                "Windows Credential Manager delete failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )))
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
impl HostCredentials for PlatformSecureCredentials {
    fn get(&self, _account: &str) -> Result<Option<String>, CoreError> {
        Err(unavailable(
            "secure platform credential storage is not available on this operating system",
        ))
    }

    fn set(&self, _account: &str, _value: &str) -> Result<(), CoreError> {
        Err(unavailable(
            "secure platform credential storage is not available on this operating system",
        ))
    }

    fn delete(&self, _account: &str) -> Result<(), CoreError> {
        Err(unavailable(
            "secure platform credential storage is not available on this operating system",
        ))
    }
}

pub trait HostCredentials: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<String>, CoreError>;
    fn set(&self, account: &str, value: &str) -> Result<(), CoreError>;
    fn delete(&self, account: &str) -> Result<(), CoreError>;
}

fn unavailable(detail: &str) -> CoreError {
    CoreError::StorageFailed {
        path: "git host sign-in".to_owned(),
        detail: detail.to_owned(),
    }
}

#[derive(Default)]
pub struct MemoryHostCredentials {
    items: Mutex<HashMap<String, String>>,
}

impl HostCredentials for MemoryHostCredentials {
    fn get(&self, account: &str) -> Result<Option<String>, CoreError> {
        Ok(self
            .items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(account)
            .cloned())
    }

    fn set(&self, account: &str, value: &str) -> Result<(), CoreError> {
        self.items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(account.to_owned(), value.to_owned());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), CoreError> {
        self.items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(account);
        Ok(())
    }
}

pub struct KeychainHostCredentials {
    service: String,
}

impl KeychainHostCredentials {
    pub fn new() -> Self {
        Self::with_service(GIT_HOSTS_SERVICE)
    }

    pub fn with_service(service: &str) -> Self {
        Self {
            service: service.to_owned(),
        }
    }
}

impl Default for KeychainHostCredentials {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "macos")]
mod native {
    use apple_native_keyring_store::keychain::Store;
    use keyring_core::api::CredentialStoreApi;
    use keyring_core::{Entry, Error};

    use super::{unavailable, HostCredentials, KeychainHostCredentials};
    use crate::error::CoreError;

    fn failure(error: Error) -> CoreError {
        let detail = match error {
            Error::PlatformFailure(error) => format!("macOS Keychain failure: {error}"),
            Error::NoStorageAccess(error) => format!("macOS Keychain access refused: {error}"),
            Error::BadEncoding(_) => "the saved sign-in is not valid UTF-8".to_owned(),
            Error::BadDataFormat(_, _) => "the saved sign-in has an invalid format".to_owned(),
            Error::Ambiguous(_) => "more than one saved sign-in matches this host".to_owned(),
            _ => "the macOS Keychain operation is unsupported or invalid".to_owned(),
        };
        unavailable(&detail)
    }

    fn entry(service: &str, account: &str) -> Result<Entry, CoreError> {
        Store::new()
            .and_then(|store| store.build(service, account, None))
            .map_err(failure)
    }

    impl HostCredentials for KeychainHostCredentials {
        fn get(&self, account: &str) -> Result<Option<String>, CoreError> {
            match entry(&self.service, account)?.get_password() {
                Ok(value) => Ok(Some(value)),
                Err(Error::NoEntry) => Ok(None),
                Err(error) => Err(failure(error)),
            }
        }

        fn set(&self, account: &str, value: &str) -> Result<(), CoreError> {
            entry(&self.service, account)?
                .set_password(value)
                .map_err(failure)
        }

        fn delete(&self, account: &str) -> Result<(), CoreError> {
            match entry(&self.service, account)?.delete_credential() {
                Ok(()) | Err(Error::NoEntry) => Ok(()),
                Err(error) => Err(failure(error)),
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
impl HostCredentials for KeychainHostCredentials {
    fn get(&self, _account: &str) -> Result<Option<String>, CoreError> {
        Err(unavailable(KEYCHAIN_ONLY))
    }

    fn set(&self, _account: &str, _value: &str) -> Result<(), CoreError> {
        Err(unavailable(KEYCHAIN_ONLY))
    }

    fn delete(&self, _account: &str) -> Result<(), CoreError> {
        Err(unavailable(KEYCHAIN_ONLY))
    }
}

#[cfg(not(target_os = "macos"))]
const KEYCHAIN_ONLY: &str =
    "git host sign-in is saved only in the macOS Keychain, which this system does not have";
