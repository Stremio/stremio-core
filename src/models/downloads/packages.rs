use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Error, ErrorKind},
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;
use uuid::Uuid;

use crate::{
    runtime::{
        msg::{ActionDownloads as Action, DownloadProgress},
        Env,
    },
    types::{downloads::*, resource::MetaItem},
};

/// An existing ID resumes a paused transfer. A retry gets a new ID.
/// Resume bytes belong to the provider and are opaque to Core.
pub enum TransferCommand<'a> {
    Download {
        url: &'a Url,
        id: Option<Uuid>,
        resume_data: &'a [u8],
    },
    Pause(Uuid),
    Cancel(Uuid),
    Active,
}

type SendCommand = dyn Fn(&str, TransferCommand<'_>) -> io::Result<Option<Uuid>> + Send;
const MANIFEST: &str = ".assets/manifest.json";
const RESUME: &str = ".assets/resume.data";
const PROGRESS_INTERVAL: i64 = 500;
const MAX_METADATA: u64 = 10 * 1024 * 1024;

/// Package storage shared by native hosts. Each provider has its own ID namespace.
pub struct DownloadPackages {
    providers: &'static [&'static str],
    now: fn() -> i64,
    root: PathBuf,
    send: Box<SendCommand>,
    progress: HashMap<&'static str, HashMap<Uuid, DownloadProgress>>,
    last_flush: i64,
    schedule: fn(Duration),
    scheduled: bool,
    records: HashMap<Uuid, Record>,
    publish: fn(Action),
    // Only reconcile transfers known before requesting the asynchronous snapshot.
    pending: HashMap<String, HashSet<Uuid>>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    // Stable package ID, independent of provider IDs and retry attempts.
    id: Uuid,
    created_at: i64,
    provider: String,
    transfer: Uuid,
    source: Url,
    package: DownloadPackage,
    meta: MetaItem,
    status: DownloadStatus,
    received: u64,
    total: u64,
    file_name: Option<String>,
    error: Option<String>,
    assets: Vec<Asset>,
    #[serde(skip)]
    resuming: bool,
    #[serde(skip)]
    paused_here: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Asset {
    #[serde(flatten)]
    source: AddDownloadAsset,
    transfer: Option<Uuid>,
    status: DownloadAssetStatus,
}

/// Both providers use the same event path. Native-only data stays out of JSON.
#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum TransferEvent {
    DownloadActive {
        ids: Option<HashSet<Uuid>>,
    },
    DownloadProgress {
        updates: HashMap<Uuid, DownloadProgress>,
    },
    #[serde(skip)]
    Progress {
        id: Uuid,
        update: DownloadProgress,
    },
    DownloadStarted {
        id: Uuid,
    },
    DownloadPaused {
        id: Uuid,
        #[serde(flatten)]
        progress: Option<DownloadProgress>,
        #[serde(skip)]
        resume_data: Option<Vec<u8>>,
    },
    DownloadCanceled {
        id: Uuid,
    },
    DownloadFailed {
        id: Uuid,
        error: String,
        #[serde(flatten)]
        progress: Option<DownloadProgress>,
        #[serde(skip)]
        resume_data: Option<Vec<u8>>,
        #[serde(skip)]
        resume_rejected: bool,
    },
    DownloadFileReady {
        id: Uuid,
        #[serde(rename = "suggestedFilename")]
        suggested_filename: String,
    },
}

use TransferCommand::{Active, Cancel, Pause};
use TransferEvent as Event;

fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', '\0'])
}

fn save(root: &Path, record: &Record) -> io::Result<()> {
    let path = root.join(record.id.to_string()).join(MANIFEST);
    write_file(&path, &serde_json::to_vec(record)?)
}

fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() as u64 > MAX_METADATA {
        return Err(Error::other("Download metadata too large"));
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(tmp, path)
}

impl Record {
    // Persist the video ID first, then each asset ID before processing callbacks.
    fn start_assets(&mut self, root: &Path, send: &SendCommand) {
        for index in 0..self.assets.len() {
            let asset = &mut self.assets[index];
            if asset.status == DownloadAssetStatus::Finished
                || (asset.transfer.is_some() && asset.status == DownloadAssetStatus::Pending)
            {
                continue;
            }
            asset.transfer = start(send, &asset.source.provider, &asset.source.url, &[]).ok();
            asset.status = if asset.transfer.is_some() {
                DownloadAssetStatus::Pending
            } else {
                DownloadAssetStatus::Error
            };
            if save(root, self).is_err() {
                let asset = &mut self.assets[index];
                if let Some(id) = asset.transfer.take() {
                    let _ = send(&asset.source.provider, Cancel(id));
                }
                asset.status = DownloadAssetStatus::Error;
            }
        }
    }

    fn retry(&mut self, root: &Path, send: &SendCommand, resume_data: &[u8]) -> io::Result<()> {
        let transfer = start(send, &self.provider, &self.source, resume_data)?;
        let mut next = Self {
            transfer,
            status: DownloadStatus::Running,
            resuming: !resume_data.is_empty(),
            paused_here: false,
            received: if resume_data.is_empty() {
                0
            } else {
                self.received
            },
            total: if resume_data.is_empty() {
                0
            } else {
                self.total
            },
            error: None,
            file_name: None,
            ..self.clone()
        };
        if let Err(error) = save(root, &next) {
            let _ = send(&self.provider, Cancel(transfer));
            return Err(error);
        }
        next.start_assets(root, send);
        *self = next;
        Ok(())
    }

    fn set_progress(&mut self, update: &DownloadProgress) -> bool {
        let total = update.total.unwrap_or_default();
        if (self.received, self.total) == (update.received, total) {
            return false;
        }
        self.received = update.received;
        self.total = total;
        true
    }

    fn finish_video(&mut self, root: &Path, name: String) -> io::Result<()> {
        if !valid_name(&name) {
            return Err(Error::other("Invalid filename"));
        }
        let dir = root.join(self.id.to_string());
        self.file_name = Some(name.clone());
        // Write the name before moving. A relaunch can then find the installed file.
        save(root, self)?;
        fs::create_dir_all(dir.join("video"))?;
        let source = staging(root, &self.provider, self.transfer);
        let size = install(&source, &name, &dir.join("video").join(name.as_str()))?;
        self.status = DownloadStatus::Finished;
        self.error = None;
        self.received = size;
        self.total = size;
        Ok(())
    }

    fn save_resume(&mut self, root: &Path, data: Option<&[u8]>) {
        let path = root.join(self.id.to_string()).join(RESUME);
        if let Some(data) = data {
            if let Err(error) = write_file(&path, data) {
                self.status = DownloadStatus::Error;
                self.error = Some(error.to_string());
            }
        } else {
            let _ = fs::remove_file(path);
        }
    }

    fn item(&self, include_meta: bool) -> Action {
        let local_file = |suffix: &str| DownloadFile {
            relative: format!("{}/{suffix}", self.id),
        };
        let download = Download {
            id: self.id.to_string(),
            provider: self.provider.clone(),
            status: self.status,
            total: self.total,
            downloaded: self.received,
            speed: 0,
            progress: if self.total == 0 {
                0.0
            } else {
                (100.0 * self.received as f64 / self.total as f64).min(100.0)
            },
            error: self.error.clone(),
            file_name: self.file_name.clone(),
            local_file: self
                .file_name
                .as_ref()
                .filter(|_| self.status == DownloadStatus::Finished)
                .map(|name| local_file(&format!("video/{name}"))),
            package: Some(self.package.clone()),
            created_at: chrono::DateTime::from_timestamp_millis(self.created_at),
            assets: self
                .assets
                .iter()
                .map(|asset| {
                    let source = &asset.source;
                    DownloadAsset {
                        key: source.key.clone(),
                        status: asset.status,
                        local_file: (asset.status == DownloadAssetStatus::Finished)
                            .then(|| local_file(&format!(".assets/{}", source.key))),
                        id: source.id.clone(),
                        lang: source.lang.clone(),
                        label: source.label.clone(),
                    }
                })
                .collect(),
        };
        Action::NativeItem {
            download: Box::new(download),
            meta: include_meta.then(|| Box::new(self.meta.clone())),
        }
    }
}

fn start(send: &SendCommand, provider: &str, url: &Url, resume_data: &[u8]) -> io::Result<Uuid> {
    send(
        provider,
        TransferCommand::Download {
            url,
            id: None,
            resume_data,
        },
    )?
    .ok_or_else(|| Error::other("Missing transfer ID"))
}

fn staging(root: &Path, provider: &str, id: Uuid) -> PathBuf {
    let folder = if provider == "server" {
        ".staging".to_owned()
    } else {
        format!(".staging-{provider}")
    };
    root.join(folder).join(id.to_string())
}

impl DownloadPackages {
    /// The host schedules a single call to flush_progress after the requested delay.
    /// Callbacks are delivered after command submission so Core can record the transfer ID first.
    pub fn new<E: Env>(
        root: PathBuf,
        send: impl Fn(&str, TransferCommand<'_>) -> io::Result<Option<Uuid>> + Send + 'static,
        publish: fn(Action),
        schedule: fn(Duration),
    ) -> io::Result<Self> {
        fs::create_dir_all(&root)?;
        Ok(Self {
            providers: E::PROVIDERS,
            now: || E::now().timestamp_millis(),
            root,
            send: Box::new(send),
            records: HashMap::new(),
            pending: HashMap::new(),
            publish,
            schedule,
            progress: HashMap::new(),
            scheduled: false,
            last_flush: E::now().timestamp_millis(),
        })
    }

    /// Take ownership of a provider's temporary file before its callback returns.
    pub fn stage_file(
        root: &Path,
        provider: &str,
        id: Uuid,
        source: &Path,
        name: &str,
    ) -> io::Result<TransferEvent> {
        if !valid_name(provider) {
            return Err(Error::other("Invalid transfer provider"));
        }
        let suggested_filename = if valid_name(name) {
            name.to_owned()
        } else {
            id.to_string()
        };
        let dir = staging(root, provider, id);
        fs::create_dir_all(&dir)?;
        fs::rename(source, dir.join(&suggested_filename))?;
        Ok(Event::DownloadFileReady {
            id,
            suggested_filename,
        })
    }

    // Record only the latest counter per transfer on the provider's hot path.
    // Resolve package IDs once per batch, even for frequent URLSession writes.
    fn progress(
        &mut self,
        provider: &'static str,
        updates: impl IntoIterator<Item = (Uuid, DownloadProgress)>,
    ) {
        self.progress.entry(provider).or_default().extend(updates);
        if self.scheduled {
            return;
        }
        let elapsed = (self.now)().saturating_sub(self.last_flush).max(0);
        if elapsed >= PROGRESS_INTERVAL {
            self.flush_progress();
        } else {
            self.scheduled = true;
            (self.schedule)(Duration::from_millis((PROGRESS_INTERVAL - elapsed) as u64));
        }
    }

    pub fn flush_progress(&mut self) {
        self.scheduled = false;
        let mut changes = HashMap::new();
        for record in self
            .records
            .values_mut()
            .filter(|r| r.status == DownloadStatus::Running)
        {
            let Some(update) = self
                .progress
                .get_mut(record.provider.as_str())
                .and_then(|updates| updates.remove(&record.transfer))
            else {
                continue;
            };
            if record.set_progress(&update) {
                changes.insert(record.id.to_string(), update);
            }
        }
        self.progress.clear();
        self.last_flush = (self.now)();
        if !changes.is_empty() {
            (self.publish)(Action::NativeProgress(changes));
        }
    }

    pub fn refresh(&mut self) -> io::Result<()> {
        let entries = fs::read_dir(&self.root)?.collect::<io::Result<Vec<_>>>()?;
        let mut staged = Vec::new();
        let mut previous = std::mem::take(&mut self.records);
        for entry in entries {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Ok(id) = Uuid::parse_str(&entry.file_name().to_string_lossy()) else {
                continue;
            };
            let dir = entry.path();
            let path = dir.join(MANIFEST);
            let mut record = if let Some(record) = previous.remove(&id) {
                record
            } else {
                if !path.metadata().is_ok_and(|m| m.len() <= MAX_METADATA) {
                    continue;
                }
                let Ok(bytes) = fs::read(path) else { continue };
                let Ok(mut record) = serde_json::from_slice::<Record>(&bytes) else {
                    continue;
                };
                if record.id != id
                    || !self.providers.contains(&record.provider.as_str())
                    || record
                        .assets
                        .iter()
                        .any(|a| !self.providers.contains(&a.source.provider.as_str()))
                    || record.file_name.as_deref().is_some_and(|s| !valid_name(s))
                    || record.assets.iter().any(|a| !valid_name(&a.source.key))
                {
                    continue;
                }
                if let Some(name) = &record.file_name {
                    if let Ok(file) = dir.join("video").join(name).metadata() {
                        record.error = None;
                        record.status = DownloadStatus::Finished;
                        record.total = file.len();
                        record.received = file.len();
                    } else if record.status == DownloadStatus::Finished {
                        record.status = DownloadStatus::Error;
                        record.error = Some("File missing".into());
                    }
                }
                record
            };
            for asset in &mut record.assets {
                if dir.join(".assets").join(&asset.source.key).is_file() {
                    asset.status = DownloadAssetStatus::Finished;
                } else if asset.status == DownloadAssetStatus::Finished || asset.transfer.is_none()
                {
                    asset.status = DownloadAssetStatus::Error;
                }
            }
            // The server replays its own staged files. For direct file handoffs
            // recover a move interrupted before the provider event reached Core.
            let mut replay = |provider: &str, transfer: Uuid| {
                if provider == "server" {
                    return;
                }
                if let Ok(files) = fs::read_dir(staging(&self.root, provider, transfer)) {
                    for entry in files.flatten() {
                        if entry.file_type().is_ok_and(|t| t.is_file()) {
                            staged.push((
                                provider.to_owned(),
                                Event::DownloadFileReady {
                                    id: transfer,
                                    suggested_filename: entry
                                        .file_name()
                                        .to_string_lossy()
                                        .into_owned(),
                                },
                            ));
                        }
                    }
                }
            };
            if record.status == DownloadStatus::Running {
                replay(&record.provider, record.transfer);
            }
            for asset in &record.assets {
                if asset.status == DownloadAssetStatus::Pending {
                    if let Some(transfer) = asset.transfer {
                        replay(&asset.source.provider, transfer);
                    }
                }
            }
            (self.publish)(record.item(true));
            self.records.insert(id, record);
        }
        for (provider, event) in staged {
            self.receive(&provider, event)?;
        }
        for id in previous.keys() {
            (self.publish)(Action::NativeRemove(id.to_string()));
        }
        // Each provider answers independently. An unavailable provider is not an empty list.
        let mut available = false;
        for &provider in self.providers {
            if self.pending.contains_key(provider) {
                available = true;
                continue;
            }
            if (self.send)(provider, Active).is_ok() {
                let mut ids = HashSet::new();
                for record in self.records.values() {
                    if record.provider == provider {
                        ids.insert(record.transfer);
                    }
                    ids.extend(
                        record
                            .assets
                            .iter()
                            .filter(|a| a.source.provider == provider)
                            .filter_map(|a| a.transfer),
                    );
                }
                self.pending.insert(provider.to_owned(), ids);
                available = true;
            }
        }
        (self.publish)(Action::NativeReady(available));
        Ok(())
    }

    fn submit(&mut self, request: AddDownloadRequest) -> io::Result<Value> {
        if let Some(existing) = self.records.values().find(|r| {
            r.source == request.url
                && r.package.owner == request.package.owner
                && r.package.meta_request.path.id == request.package.meta_request.path.id
                && r.package.meta_request.path.r#type == request.package.meta_request.path.r#type
                && r.package.stream_request.path.id == request.package.stream_request.path.id
        }) {
            return Ok(Value::String(existing.id.to_string()));
        }
        let id = Uuid::new_v4();
        let dir = self.root.join(id.to_string());
        fs::create_dir_all(dir.join(".assets"))?;
        let transfer = match start(self.send.as_ref(), &request.provider, &request.url, &[]) {
            Ok(id) => id,
            Err(error) => {
                let _ = fs::remove_dir_all(dir);
                return Err(error);
            }
        };
        let mut record = Record {
            id,
            transfer,
            source: request.url,
            provider: request.provider,
            resuming: false,
            paused_here: false,
            package: request.package,
            meta: request.meta,
            created_at: (self.now)(),
            received: 0,
            total: 0,
            error: None,
            file_name: None,
            status: DownloadStatus::Running,
            assets: request
                .assets
                .into_iter()
                .map(|source| Asset {
                    source,
                    transfer: None,
                    status: DownloadAssetStatus::Pending,
                })
                .collect(),
        };
        if let Err(error) = save(&self.root, &record) {
            let _ = (self.send)(&record.provider, Cancel(transfer));
            let _ = fs::remove_dir_all(dir);
            return Err(error);
        }
        record.start_assets(&self.root, self.send.as_ref());
        (self.publish)(record.item(true));
        self.records.insert(id, record);
        Ok(Value::String(id.to_string()))
    }

    pub fn command(&mut self, method: &str, args: Value) -> io::Result<Value> {
        match method {
            "submit" => return self.submit(serde_json::from_value(args)?),
            "refresh" => return self.refresh().map(|_| Value::Null),
            _ => {}
        }
        let id: Uuid = serde_json::from_value(args)?;
        let record = self
            .records
            .get_mut(&id)
            .ok_or_else(|| Error::other("Download not found"))?;
        let dir = self.root.join(id.to_string());
        match method {
            "remove" => {
                if matches!(
                    record.status,
                    DownloadStatus::Running | DownloadStatus::Paused
                ) {
                    (self.send)(&record.provider, Cancel(record.transfer))?;
                }
                for asset in &record.assets {
                    if asset.status == DownloadAssetStatus::Pending {
                        if let Some(transfer) = asset.transfer {
                            (self.send)(&asset.source.provider, Cancel(transfer))?;
                        }
                    }
                }
                fs::remove_dir_all(dir)?;
                self.records.remove(&id);
                (self.publish)(Action::NativeRemove(id.to_string()));
            }
            "pause" if record.status == DownloadStatus::Running => {
                (self.send)(&record.provider, Pause(record.transfer))?;
            }
            "resume"
                if matches!(
                    record.status,
                    DownloadStatus::Paused | DownloadStatus::Error | DownloadStatus::Canceled
                ) =>
            {
                let path = dir.join(RESUME);
                let bytes = match path.symlink_metadata() {
                    Ok(file) if file.is_file() && file.len() <= MAX_METADATA => fs::read(&path)?,
                    Ok(_) => return Err(Error::other("Invalid resume data")),
                    Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
                    Err(error) => return Err(error),
                };
                if record.status == DownloadStatus::Paused {
                    (self.send)(
                        &record.provider,
                        TransferCommand::Download {
                            url: &record.source,
                            id: Some(record.transfer),
                            resume_data: &bytes,
                        },
                    )?;
                    record.resuming = !bytes.is_empty();
                    if let Some(snapshot) = self.pending.get_mut(&record.provider) {
                        snapshot.remove(&record.transfer);
                    }
                } else {
                    record.retry(&self.root, self.send.as_ref(), &bytes)?;
                    (self.publish)(record.item(false));
                }
                let _ = fs::remove_file(path);
            }
            _ => return Err(Error::other("Invalid download action")),
        }
        Ok(Value::Null)
    }

    fn reconcile(&mut self, provider: &str, active: Option<HashSet<Uuid>>) -> io::Result<()> {
        let (Some(expected), Some(active)) = (self.pending.remove(provider), active) else {
            // An unavailable provider cannot confirm whether a transfer was canceled.
            return Ok(());
        };
        let missing = |id: &Uuid| expected.contains(id) && !active.contains(id);
        for record in self.records.values_mut() {
            let mut changed = false;
            if record.provider == provider
                && expected.contains(&record.transfer)
                && matches!(
                    record.status,
                    DownloadStatus::Running | DownloadStatus::Paused
                )
            {
                let status = if active.contains(&record.transfer) {
                    DownloadStatus::Running
                } else if (record.status == DownloadStatus::Paused && record.paused_here)
                    || self.root.join(record.id.to_string()).join(RESUME).is_file()
                {
                    DownloadStatus::Paused
                } else {
                    DownloadStatus::Canceled
                };
                changed = record.status != status;
                record.status = status;
            }
            for asset in &mut record.assets {
                if asset.source.provider == provider
                    && asset.status == DownloadAssetStatus::Pending
                    && asset.transfer.as_ref().is_some_and(missing)
                {
                    asset.status = DownloadAssetStatus::Error;
                    changed = true;
                }
            }
            if changed {
                save(&self.root, record)?;
                (self.publish)(record.item(false));
            }
        }
        Ok(())
    }

    pub fn receive(&mut self, provider: &str, event: TransferEvent) -> io::Result<()> {
        let provider = self
            .providers
            .iter()
            .copied()
            .find(|p| *p == provider)
            .ok_or_else(|| Error::other("Unknown download provider"))?;
        let id = match event {
            Event::Progress { id, update } => {
                self.progress(provider, [(id, update)]);
                return Ok(());
            }
            Event::DownloadProgress { updates } => {
                self.progress(provider, updates);
                return Ok(());
            }
            Event::DownloadActive { ids } => return self.reconcile(provider, ids),
            Event::DownloadStarted { id }
            | Event::DownloadPaused { id, .. }
            | Event::DownloadCanceled { id }
            | Event::DownloadFailed { id, .. }
            | Event::DownloadFileReady { id, .. } => id,
        };

        // A lifecycle callback supersedes any older active-list request.
        if let Some(snapshot) = self.pending.get_mut(provider) {
            snapshot.remove(&id);
        }
        for record in self.records.values_mut() {
            if record.provider != provider || record.transfer != id {
                let Some(asset) = record.assets.iter_mut().find(|a| {
                    a.source.provider == provider
                        && a.transfer == Some(id)
                        && a.status == DownloadAssetStatus::Pending
                }) else {
                    continue;
                };
                asset.status = match &event {
                    Event::DownloadFileReady {
                        suggested_filename, ..
                    } => {
                        let target = self
                            .root
                            .join(record.id.to_string())
                            .join(".assets")
                            .join(&asset.source.key);
                        if install(
                            &staging(&self.root, provider, id),
                            suggested_filename,
                            &target,
                        )
                        .is_ok()
                        {
                            DownloadAssetStatus::Finished
                        } else {
                            DownloadAssetStatus::Error
                        }
                    }
                    Event::DownloadCanceled { .. } | Event::DownloadFailed { .. } => {
                        DownloadAssetStatus::Error
                    }
                    _ => return Ok(()),
                };
            } else {
                if record.status == DownloadStatus::Finished {
                    return Ok(());
                }
                let pending = self
                    .progress
                    .get_mut(provider)
                    .and_then(|updates| updates.remove(&id));
                match event {
                    Event::DownloadStarted { .. } => {
                        if record.status == DownloadStatus::Running {
                            return Ok(());
                        }
                        record.status = DownloadStatus::Running;
                        record.error = None;
                        record.paused_here = false;
                    }
                    Event::DownloadFileReady {
                        suggested_filename, ..
                    } => {
                        if let Err(error) = record.finish_video(&self.root, suggested_filename) {
                            record.status = DownloadStatus::Error;
                            record.error = Some(error.to_string());
                        }
                        record.save_resume(&self.root, None);
                    }
                    Event::DownloadCanceled { .. } => {
                        record.status = DownloadStatus::Canceled;
                        record.save_resume(&self.root, None);
                    }
                    Event::DownloadPaused {
                        resume_data,
                        progress,
                        ..
                    } => {
                        if let Some(counts) = progress.or(pending) {
                            record.set_progress(&counts);
                        }
                        record.paused_here = true;
                        record.status = DownloadStatus::Paused;
                        record.save_resume(&self.root, resume_data.as_deref());
                    }
                    Event::DownloadFailed {
                        error,
                        resume_data,
                        progress,
                        resume_rejected,
                        ..
                    } => {
                        // One retry from the original URL when a provider rejects saved bytes.
                        if resume_rejected
                            && record.resuming
                            && record.retry(&self.root, self.send.as_ref(), &[]).is_ok()
                        {
                            (self.publish)(record.item(false));
                            return Ok(());
                        }
                        if let Some(counts) = progress.or(pending) {
                            record.set_progress(&counts);
                        }
                        record.status = DownloadStatus::Error;
                        record.error = Some(error);
                        record.save_resume(&self.root, resume_data.as_deref());
                    }
                    _ => unreachable!("snapshot and progress events were handled above"),
                }
            }
            save(&self.root, record)?;
            (self.publish)(record.item(false));
            break;
        }
        Ok(())
    }
}

fn install(dir: &Path, name: &str, target: &Path) -> io::Result<u64> {
    if !valid_name(name) {
        return Err(Error::other("Invalid filename"));
    }
    let source = dir.join(name);
    let file = source.symlink_metadata()?;
    if !file.is_file() {
        return Err(Error::other("Invalid staged download"));
    }
    fs::rename(source, target)?;
    let _ = fs::remove_dir(dir);
    Ok(file.len())
}
