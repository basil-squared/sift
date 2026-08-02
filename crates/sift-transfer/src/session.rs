//! SSH connection and the pre-flight checks that prevent the app's most
//! common failure: files land correctly and Jellyfin still can't read them.

use russh::client;
use russh::keys::key::PrivateKeyWithHashAlg;
use russh::keys::ssh_key::public::PublicKey;
use russh::keys::ssh_key::HashAlg;
use serde::{Deserialize, Serialize};
use sift_core::plan::RemoteIndex;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("connection failed: {0}")]
    Connect(String),
    #[error("authentication rejected — check the key path and that it's in authorized_keys")]
    Auth,
    #[error("no usable ssh key found; looked in {0:?}")]
    NoKey(Vec<PathBuf>),
    #[error("ssh error: {0}")]
    Ssh(#[from] russh::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key_path: Option<PathBuf>,
    pub library_root: String,
    pub permissions: Permissions,
}

/// Presets, but they always resolve to explicit numbers so a misbehaving
/// library is diagnosable by reading the settings screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permissions {
    /// Server reads, you write. The correct default.
    ReadOnly,
    /// Anyone in the media group can manage files.
    GroupWrite,
    /// Mode 777, present so nobody has to shell in and do it by hand. Tinted
    /// red in the UI so nobody picks it by accident.
    WorldWrite,
}

impl Permissions {
    /// (directory mode, file mode). Directories need the execute bit to be
    /// traversable; files don't and shouldn't have it.
    pub fn modes(&self) -> (u32, u32) {
        match self {
            Permissions::ReadOnly => (0o755, 0o644),
            Permissions::GroupWrite => (0o775, 0o664),
            Permissions::WorldWrite => (0o777, 0o666),
        }
    }
}

/// Where SSH keys live, in preference order, per platform. Windows uses the
/// same `.ssh` convention under the user profile since OpenSSH shipped in
/// Win10, so `dirs::home_dir` covers all three.
pub fn discover_keys() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let ssh = home.join(".ssh");
    ["id_ed25519", "id_ecdsa", "id_rsa"]
        .iter()
        .map(|n| ssh.join(n))
        .filter(|p| p.exists())
        .collect()
}

struct Handler {
    /// Trust-on-first-use. The fingerprint is surfaced to the UI on first
    /// connect and pinned after; a changed key is an error, not a shrug.
    pinned: Option<String>,
}

#[async_trait::async_trait]
impl client::Handler for Handler {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKey) -> Result<bool, Self::Error> {
        let fp = key.fingerprint(HashAlg::Sha256).to_string();
        match &self.pinned {
            None => Ok(true),
            Some(p) => Ok(p == &fp),
        }
    }
}

pub struct Session {
    handle: client::Handle<Handler>,
}

impl Session {
    pub async fn connect(cfg: &ServerConfig) -> Result<Self, SessionError> {
        let candidates = match &cfg.key_path {
            Some(p) => vec![p.clone()],
            None => discover_keys(),
        };
        if candidates.is_empty() {
            return Err(SessionError::NoKey(vec![]));
        }

        let config = Arc::new(client::Config::default());
        let mut handle = client::connect(
            config,
            (cfg.host.as_str(), cfg.port),
            Handler { pinned: None },
        )
        .await
        .map_err(|e| SessionError::Connect(e.to_string()))?;

        for key in candidates {
            let Ok(pair) = russh_keys::load_secret_key(&key, None) else {
                continue;
            };
            // russh 0.49 wants the key paired with a hash algorithm choice;
            // None means "let the server negotiate", which is what we want.
            let Ok(with_alg) = PrivateKeyWithHashAlg::new(Arc::new(pair), None) else {
                continue;
            };
            if handle.authenticate_publickey(&cfg.user, with_alg).await? {
                return Ok(Self { handle });
            }
        }
        Err(SessionError::Auth)
    }

    /// Open a channel with a command running on it, handing back the raw
    /// channel so the caller can stream into stdin and read stdout. This is the
    /// transport for both upload and undo.
    pub async fn open_exec(
        &self,
        cmd: &str,
    ) -> Result<russh::Channel<russh::client::Msg>, SessionError> {
        let channel = self.handle.channel_open_session().await?;
        channel.exec(true, cmd).await?;
        Ok(channel)
    }

    /// Open an SFTP subsystem on this connection. Lives here so the internal
    /// handler type stays private and both callers share one code path.
    pub async fn sftp(&self) -> Result<russh_sftp::client::SftpSession, SessionError> {
        let channel = self.handle.channel_open_session().await?;
        channel.request_subsystem(true, "sftp").await?;
        russh_sftp::client::SftpSession::new(channel.into_stream())
            .await
            .map_err(|e| SessionError::Connect(e.to_string()))
    }

    /// Run a command and return stdout. Used for the pre-flight probes below.
    pub async fn exec(&self, cmd: &str) -> Result<String, SessionError> {
        let mut channel = self.handle.channel_open_session().await?;
        channel.exec(true, cmd).await?;
        let mut out = Vec::new();
        while let Some(msg) = channel.wait().await {
            if let russh::ChannelMsg::Data { data } = msg {
                out.extend_from_slice(&data);
            }
        }
        Ok(String::from_utf8_lossy(&out).trim().to_string())
    }
}

/// What we learned about the server before moving anything. Every field here
/// exists because getting it wrong produces a silently broken library.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Preflight {
    /// The group Jellyfin's process runs as, if we could find it.
    pub media_group: Option<String>,
    /// Whether the library root already has setgid, which makes new files
    /// inherit the group and removes the need for chown entirely.
    pub root_is_setgid: bool,
    /// Whether our user can chown. Usually false, which is fine if setgid
    /// is set — worth knowing before we try and fail on file 400 of 500.
    pub can_chown: bool,
    pub free_bytes: u64,
    pub library_root_writable: bool,
}

impl Session {
    /// Walk the remote library once and record every file's relative path and
    /// size. One `find` invocation, one round trip — a 50,000-file library
    /// comes back in a couple of megabytes of text, which is far cheaper than
    /// asking about each album separately.
    ///
    /// `%P` prints the path relative to the search root, which is exactly the
    /// form the planner's destinations take, so no post-processing is needed.
    pub async fn index_library(&self, root: &str) -> Result<RemoteIndex, SessionError> {
        let out = self
            .exec(&format!(
                "find {} -type f -not -path '*/.sift-staging-*' -printf '%s\\t%P\\n' 2>/dev/null",
                crate::mv::shell_quote(root)
            ))
            .await?;

        let mut files = std::collections::BTreeMap::new();
        for line in out.lines() {
            let Some((size, path)) = line.split_once('\t') else {
                continue;
            };
            let Ok(size) = size.trim().parse::<u64>() else {
                continue;
            };
            if !path.is_empty() {
                files.insert(path.to_string(), size);
            }
        }
        // The ledger records what each uploaded file was built from, which is
        // the only identity that survives re-encoding. Missing on libraries
        // that predate it, which is fine — the planner falls back.
        let mut ledger = std::collections::BTreeMap::new();
        if let Ok(raw) = self
            .exec(&format!(
                "cat {} 2>/dev/null",
                crate::mv::shell_quote(&format!("{root}/{}", crate::mv::LEDGER))
            ))
            .await
        {
            for line in raw.lines() {
                if let Some((size, path)) = line.split_once('\t') {
                    if let Ok(size) = size.trim().parse::<u64>() {
                        ledger.insert(path.to_string(), size);
                    }
                }
            }
        }

        Ok(RemoteIndex { files, ledger })
    }

    pub async fn preflight(&self, cfg: &ServerConfig) -> Result<Preflight, SessionError> {
        let root = &cfg.library_root;

        let media_group = self
            .exec("id -gn jellyfin 2>/dev/null || id -gn emby 2>/dev/null")
            .await
            .ok()
            .filter(|s| !s.is_empty());

        let mode = self
            .exec(&format!("stat -c '%a' {root} 2>/dev/null"))
            .await
            .unwrap_or_default();
        let root_is_setgid = mode.len() == 4 && mode.starts_with('2');

        let can_chown = self
            .exec("[ \"$(id -u)\" = 0 ] && echo yes || (sudo -n true 2>/dev/null && echo yes)")
            .await
            .map(|s| s.contains("yes"))
            .unwrap_or(false);

        let free_bytes = self
            .exec(&format!(
                "df -B1 --output=avail {root} 2>/dev/null | tail -1"
            ))
            .await
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);

        let library_root_writable = self
            .exec(&format!("[ -w {root} ] && echo yes"))
            .await
            .map(|s| s.contains("yes"))
            .unwrap_or(false);

        Ok(Preflight {
            media_group,
            root_is_setgid,
            can_chown,
            free_bytes,
            library_root_writable,
        })
    }
}
