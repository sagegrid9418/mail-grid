use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;

const SERVICE_NAME: &str = "dev.mailgrid.app";

#[derive(Debug, Clone, Serialize)]
pub struct CredentialResult {
    pub address: String,
    pub password: Option<String>,
    pub persistent: bool,
}

pub struct CredentialVault {
    session: Mutex<HashMap<String, (String, bool)>>,
    test_mode: bool,
}

impl CredentialVault {
    pub fn new(test_mode: bool) -> Self {
        Self {
            session: Mutex::new(HashMap::new()),
            test_mode,
        }
    }

    fn normalize(address: &str) -> String {
        address.trim().to_ascii_lowercase()
    }

    pub fn remember(&self, address: &str, password: &str) {
        let addr = Self::normalize(address);
        let mut persistent = false;
        if !self.test_mode {
            if let Ok(entry) = keyring::Entry::new(SERVICE_NAME, &addr) {
                if entry.set_password(password).is_ok() {
                    persistent = true;
                }
            }
        }
        self.session
            .lock()
            .unwrap()
            .insert(addr, (password.to_string(), persistent));
    }

    pub fn get(&self, address: &str) -> CredentialResult {
        let addr = Self::normalize(address);
        if let Some((pw, persistent)) = self.session.lock().unwrap().get(&addr).cloned() {
            return CredentialResult {
                address: addr,
                password: Some(pw),
                persistent,
            };
        }
        if !self.test_mode {
            if let Ok(entry) = keyring::Entry::new(SERVICE_NAME, &addr) {
                if let Ok(pw) = entry.get_password() {
                    self.session
                        .lock()
                        .unwrap()
                        .insert(addr.clone(), (pw.clone(), true));
                    return CredentialResult {
                        address: addr,
                        password: Some(pw),
                        persistent: true,
                    };
                }
            }
        }
        CredentialResult {
            address: addr,
            password: None,
            persistent: false,
        }
    }

    pub fn forget(&self, address: &str) {
        let addr = Self::normalize(address);
        self.session.lock().unwrap().remove(&addr);
        if !self.test_mode {
            if let Ok(entry) = keyring::Entry::new(SERVICE_NAME, &addr) {
                let _ = entry.delete_credential();
            }
        }
    }
}
