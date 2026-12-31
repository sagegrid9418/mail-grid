use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const CATCH_ALL_INTERNAL: &str = "catchall@mailgrid.internal";
pub const CATCH_ALL_ALIAS: &str = "catchall";
pub const MAX_MESSAGE_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_SMTP_RECIPIENTS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ports {
    pub smtp: u16,
    pub imap: u16,
    pub pop3: u16,
}

impl Default for Ports {
    fn default() -> Self {
        Self {
            smtp: 1025,
            imap: 1143,
            pop3: 1110,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default)]
    pub ports: Ports,
    #[serde(default)]
    pub retention_days: i32,
    #[serde(default = "default_true")]
    pub start_at_login: bool,
    #[serde(default = "default_true")]
    pub notifications_enabled: bool,
}

fn default_true() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ports: Ports::default(),
            retention_days: 0,
            start_at_login: true,
            notifications_enabled: true,
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        for p in [self.ports.smtp, self.ports.imap, self.ports.pop3] {
            if p < 1024 {
                return Err("ports must be between 1024 and 65535".to_string());
            }
        }
        if self.ports.smtp == self.ports.imap
            || self.ports.smtp == self.ports.pop3
            || self.ports.imap == self.ports.pop3
        {
            return Err("ports must be different".to_string());
        }
        if !(0..=3650).contains(&self.retention_days) {
            return Err("retention must be between 0 and 3650 days".to_string());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub address: String,
    pub created: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageSummary {
    pub uid: u32,
    pub subject: String,
    pub from: String,
    pub to: String,
    pub date: i64,
    pub size: u32,
    pub unread: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attachment {
    pub index: usize,
    pub name: String,
    #[serde(rename = "type")]
    pub mime_type: String,
    pub size: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    #[serde(rename = "contentId", skip_serializing_if = "Option::is_none")]
    pub content_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageDetail {
    pub uid: u32,
    pub subject: String,
    pub from: String,
    pub to: String,
    pub delivered_to: String,
    pub date: String,
    pub text: String,
    pub html: String,
    pub raw: String,
    pub headers: String,
    pub attachments: Vec<Attachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageAction {
    pub account: String,
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub uids: Vec<u32>,
    #[serde(default)]
    pub all: bool,
    #[serde(default)]
    pub query: String,
    pub action: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComposeRequest {
    pub from: String,
    pub to: Vec<String>,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub html: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UnreadAccount {
    pub total: usize,
    pub folders: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UnreadSnapshot {
    pub total: usize,
    pub accounts: BTreeMap<String, UnreadAccount>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub account: String,
    pub folder: String,
    pub uid: u32,
    pub subject: String,
    pub from: String,
    pub to: String,
    pub date: i64,
    pub size: u32,
    pub unread: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedLink {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedCode {
    pub code: String,
    pub context: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExtractedArtifacts {
    pub links: Vec<ExtractedLink>,
    pub codes: Vec<ExtractedCode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredMessageRow {
    pub uid: u32,
    pub blob_key: String,
    pub size: u32,
    pub internal_date: i64,
    pub flags: Vec<String>,
    pub subject: String,
    pub from: String,
    pub to: String,
    pub delivered_to: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MailboxStatus {
    pub name: String,
    pub uid_validity: u32,
    pub uid_next: u32,
    pub exists: usize,
    pub recent: usize,
    pub unseen: usize,
    pub first_unseen: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", content = "data")]
pub enum EngineEvent {
    #[serde(rename = "ready")]
    Ready { ports: Ports },
    #[serde(rename = "service_error")]
    ServiceError { message: String },
    #[serde(rename = "message_received")]
    MessageReceived {
        recipients: Vec<String>,
        account: String,
        subject: String,
        from: String,
        uid: u32,
        timestamp: i64,
    },
    #[serde(rename = "mailbox_changed")]
    MailboxChanged {
        #[serde(skip_serializing_if = "Option::is_none")]
        account: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        folder: Option<String>,
    },
    #[serde(rename = "accounts_changed")]
    AccountsChanged {},
}
