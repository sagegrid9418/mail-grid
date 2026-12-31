pub mod imap;
pub mod pop3;
pub mod smtp;

use mailgrid_core::{MailStore, Ports};
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

pub struct ProtocolListeners {
    pub ports: Ports,
    handles: Vec<JoinHandle<()>>,
}

impl ProtocolListeners {
    pub async fn start(store: Arc<MailStore>, ports: Ports) -> Result<Self, String> {
        if ports.smtp == ports.imap || ports.smtp == ports.pop3 || ports.imap == ports.pop3 {
            return Err("mail ports must be different".to_string());
        }
        let smtp_ln = TcpListener::bind(("127.0.0.1", ports.smtp))
            .await
            .map_err(|e| format!("SMTP port {}: {e}", ports.smtp))?;
        let imap_ln = TcpListener::bind(("127.0.0.1", ports.imap))
            .await
            .map_err(|e| format!("IMAP port {}: {e}", ports.imap))?;
        let pop3_ln = TcpListener::bind(("127.0.0.1", ports.pop3))
            .await
            .map_err(|e| format!("POP3 port {}: {e}", ports.pop3))?;

        let h_smtp = tokio::spawn(smtp::serve_smtp(smtp_ln, store.clone()));
        let h_imap = tokio::spawn(imap::serve_imap(imap_ln, store.clone()));
        let h_pop3 = tokio::spawn(pop3::serve_pop3(pop3_ln, store));

        Ok(Self {
            ports,
            handles: vec![h_smtp, h_imap, h_pop3],
        })
    }

    pub fn shutdown(self) {
        for h in self.handles {
            h.abort();
        }
    }
}
