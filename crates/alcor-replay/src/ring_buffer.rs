use crate::BufferMode;
use crate::audio::AudioChunk;
use crate::encoder::EncodedVideoPacket;
use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::core::PCWSTR;

#[derive(Debug, Clone)]
pub struct ReplaySegment {
    pub id: u64,
    pub start_qpc_us: u64,
    pub end_qpc_us: u64,
    pub video_packets: Vec<EncodedVideoPacket>,
    pub audio_chunks: Vec<AudioChunk>,
}

impl ReplaySegment {
    pub fn approx_bytes(&self) -> usize {
        let v: usize = self.video_packets.iter().map(|p| p.data.len() + 24).sum();
        let a: usize = self
            .audio_chunks
            .iter()
            .map(|c| c.pcm_f32.len() * 4 + 24)
            .sum();
        v + a
    }
}

/// Estimates total ring buffer footprint in bytes for video + PCM/AAC audio overhead.
pub fn estimate_buffer_bytes(duration_secs: u32, bitrate_mbps: u32) -> u64 {
    let video_bytes = ((duration_secs as u64) * (bitrate_mbps as u64) * 1_000_000) / 8;
    // Uncompressed float32 48kHz stereo audio buffered before mux (~384 KB/s)
    let audio_bytes = (duration_secs as u64) * 384 * 1024;
    video_bytes.saturating_add(audio_bytes)
}

pub fn estimate_buffer_mb(duration_secs: u32, bitrate_mbps: u32) -> u64 {
    estimate_buffer_bytes(duration_secs, bitrate_mbps).div_ceil(1024 * 1024)
}

/// Resolves BufferMode::Auto using BOTH the user's configured RAM budget (`memory_budget_mb`)
/// AND live available physical RAM (`ullAvailPhys`), so large buffers (e.g. 300s 4K 60fps)
/// automatically spill to SSD segments while modest buffers stay zero-write in RAM.
pub fn resolve_effective_buffer_mode(
    configured: BufferMode,
    duration_secs: u32,
    bitrate_mbps: u32,
    memory_budget_mb: u32,
) -> BufferMode {
    if configured != BufferMode::Auto {
        return configured;
    }

    let (total_ram_bytes, avail_ram_bytes) = unsafe {
        let mut st = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if GlobalMemoryStatusEx(&mut st).is_ok() {
            (st.ullTotalPhys, st.ullAvailPhys)
        } else {
            (16 * 1024 * 1024 * 1024, 4 * 1024 * 1024 * 1024)
        }
    };

    let est_bytes = estimate_buffer_bytes(duration_secs, bitrate_mbps);
    let user_budget_bytes = (memory_budget_mb.clamp(256, 8192) as u64) * 1024 * 1024;
    let safe_avail_cap = avail_ram_bytes / 4;
    let safe_total_cap = total_ram_bytes / 8;
    let effective_ram_limit = user_budget_bytes.min(safe_avail_cap).min(safe_total_cap);

    if est_bytes <= effective_ram_limit {
        BufferMode::MemoryRing
    } else {
        BufferMode::DiskSegments
    }
}

/// Cleans any orphan `.alcorseg` or `.alcorseg.tmp` files left over from abnormal power loss.
pub fn sweep_orphan_disk_segments(tmp_dir: &Path) {
    let Ok(entries) = fs::read_dir(tmp_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name.ends_with(".alcorseg") || name.ends_with(".alcorseg.tmp") {
            let _ = fs::remove_file(path);
        }
    }
}

pub fn check_free_disk_bytes(dir: &Path) -> u64 {
    let wide: Vec<u16> = dir
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let mut free_avail = 0u64;
        let mut total = 0u64;
        let mut total_free = 0u64;
        if GetDiskFreeSpaceExW(
            PCWSTR(wide.as_ptr()),
            Some(&mut free_avail),
            Some(&mut total),
            Some(&mut total_free),
        )
        .is_ok()
        {
            free_avail
        } else {
            u64::MAX
        }
    }
}

enum DiskIoCmd {
    Write {
        tmp_dir: PathBuf,
        path: PathBuf,
        seg: Arc<ReplaySegment>,
        ready: Arc<AtomicBool>,
        failed: Arc<AtomicBool>,
        cancelled: Arc<AtomicBool>,
    },
    Delete(PathBuf),
}

enum StorageSlot {
    Memory(Arc<ReplaySegment>),
    DiskPending {
        end_qpc_us: u64,
        path: PathBuf,
        fallback: Arc<ReplaySegment>,
        ready: Arc<AtomicBool>,
        failed: Arc<AtomicBool>,
        cancelled: Arc<AtomicBool>,
    },
    Disk {
        end_qpc_us: u64,
        path: PathBuf,
    },
}

static RING_SESSION_SEQ: AtomicU64 = AtomicU64::new(1);

pub struct DualModeRingBuffer {
    mode: BufferMode,
    session_tag: u64,
    max_duration_us: u64,
    segment_duration_us: u64,
    max_fallback_ram_bytes: usize,
    tmp_dir: PathBuf,
    slots: VecDeque<StorageSlot>,
    next_segment_id: u64,
    current_video: Vec<EncodedVideoPacket>,
    current_audio: VecDeque<AudioChunk>,
    current_start_qpc: Option<u64>,
    disk_tx: Option<mpsc::Sender<DiskIoCmd>>,
    disk_worker: Option<std::thread::JoinHandle<()>>,
}

pub enum ExportSource {
    Memory(Arc<ReplaySegment>),
    /// Deferred disk segment path: opened and read on the background muxer thread so
    /// `save_replay()` performs ZERO synchronous file I/O on the calling UI thread.
    DiskPath {
        path: PathBuf,
        delete_after: bool,
    },
}

impl Drop for ExportSource {
    fn drop(&mut self) {
        if let Self::DiskPath { path, delete_after } = self
            && *delete_after
        {
            *delete_after = false;
            let _ = fs::remove_file(path);
        }
    }
}

impl ExportSource {
    pub fn materialize(mut self) -> Option<Arc<ReplaySegment>> {
        const SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;
        match &mut self {
            Self::Memory(seg) => Some(seg.clone()),
            Self::DiskPath { path, delete_after } => {
                let res = OpenOptions::new()
                    .read(true)
                    .share_mode(SHARE_ALL)
                    .open(&*path)
                    .ok()
                    .and_then(|f| read_segment_from_file(f).ok())
                    .map(Arc::new);
                if *delete_after {
                    *delete_after = false;
                    let _ = fs::remove_file(&*path);
                }
                res
            }
        }
    }
}

impl DualModeRingBuffer {
    pub fn new(
        mode: BufferMode,
        duration_secs: u32,
        segment_secs: u8,
        _bitrate_mbps: u32,
        tmp_dir: PathBuf,
    ) -> Self {
        let seg_secs = segment_secs.clamp(2, 5) as u64;
        let slot_count = ((duration_secs as u64) / seg_secs + 2) as usize;
        let session_tag = RING_SESSION_SEQ.fetch_add(1, Ordering::Relaxed);
        let (disk_tx, disk_worker) = if mode == BufferMode::DiskSegments {
            let _ = fs::create_dir_all(&tmp_dir);
            // Note: Do NOT sweep_orphan_disk_segments here because an async background export
            // from the previous session may still be reading its own `.alcorseg` files.
            // Orphan sweeps run once on ReplayController::new cold startup.
            let (tx, rx) = mpsc::channel::<DiskIoCmd>();
            let worker = std::thread::Builder::new()
                .name("alcor-seg-io".to_string())
                .spawn(move || {
                    alcor_core::qos::apply_background_eco_qos();
                    let mut low_disk_warned = false;
                    while let Ok(cmd) = rx.recv() {
                        match cmd {
                            DiskIoCmd::Write {
                                tmp_dir,
                                path,
                                seg,
                                ready,
                                failed,
                                cancelled,
                            } => {
                                if cancelled.load(Ordering::Acquire) {
                                    continue;
                                }
                                let free = check_free_disk_bytes(&tmp_dir);
                                if free < 2 * 1024 * 1024 * 1024 {
                                    if !low_disk_warned {
                                        low_disk_warned = true;
                                        log::warn!("可用磁盘空间不足 2GB，暂停写入硬盘环形切片");
                                    }
                                    failed.store(true, Ordering::Release);
                                    continue;
                                }
                                low_disk_warned = false;
                                let tmp_path = path.with_extension("alcorseg.tmp");
                                if write_segment_file(&tmp_path, &seg).is_ok() {
                                    if cancelled.load(Ordering::Acquire) {
                                        let _ = fs::remove_file(&tmp_path);
                                    } else if fs::rename(&tmp_path, &path).is_ok() {
                                        ready.store(true, Ordering::Release);
                                    } else {
                                        let _ = fs::remove_file(&tmp_path);
                                        failed.store(true, Ordering::Release);
                                    }
                                } else {
                                    let _ = fs::remove_file(&tmp_path);
                                    failed.store(true, Ordering::Release);
                                }
                            }
                            DiskIoCmd::Delete(path) => {
                                let _ = fs::remove_file(&path);
                                let _ = fs::remove_file(path.with_extension("alcorseg.tmp"));
                            }
                        }
                    }
                })
                .ok();
            (Some(tx), worker)
        } else {
            (None, None)
        };

        Self {
            mode,
            session_tag,
            max_duration_us: (duration_secs as u64) * 1_000_000,
            segment_duration_us: seg_secs * 1_000_000,
            max_fallback_ram_bytes: 256 * 1024 * 1024,
            tmp_dir,
            slots: VecDeque::with_capacity(slot_count),
            next_segment_id: 1,
            current_video: Vec::with_capacity(300),
            current_audio: VecDeque::with_capacity(120),
            current_start_qpc: None,
            disk_tx,
            disk_worker,
        }
    }

    pub fn mode(&self) -> BufferMode {
        self.mode
    }

    pub fn push_video(&mut self, pkt: EncodedVideoPacket) {
        if self.current_start_qpc.is_none() {
            self.current_start_qpc = Some(pkt.qpc_us);
        }
        let start = self.current_start_qpc.unwrap_or(pkt.qpc_us);
        let elapsed = pkt.qpc_us.saturating_sub(start);

        if ((pkt.is_keyframe && elapsed >= self.segment_duration_us)
            || elapsed >= self.segment_duration_us.saturating_mul(4))
            && !self.current_video.is_empty()
        {
            self.seal_current_segment(pkt.qpc_us);
            self.current_start_qpc = Some(pkt.qpc_us);
        }
        self.current_video.push(pkt);
    }

    pub fn push_audio(&mut self, chunk: AudioChunk) {
        if self.current_start_qpc.is_none() {
            self.current_start_qpc = Some(chunk.qpc_us);
        }
        let newest = chunk.qpc_us;
        self.current_audio.push_back(chunk);
        // Guard against unbounded audio growth during long static-screen intervals
        // when no video keyframes arrive to seal segments.
        let max_unsealed_us = self.max_duration_us.max(self.segment_duration_us * 2);
        let cutoff = newest.saturating_sub(max_unsealed_us);
        while let Some(front) = self.current_audio.front() {
            if front.qpc_us < cutoff || self.current_audio.len() > 24_000 {
                self.current_audio.pop_front();
            } else {
                break;
            }
        }
        self.promote_completed_disk_slots();
        self.evict_expired(newest);
    }

    fn promote_completed_disk_slots(&mut self) {
        for slot in &mut self.slots {
            let promote = match slot {
                StorageSlot::DiskPending {
                    end_qpc_us,
                    path,
                    ready,
                    failed,
                    ..
                } => {
                    if ready.load(Ordering::Acquire) {
                        Some((*end_qpc_us, path.clone(), true))
                    } else if failed.load(Ordering::Acquire) {
                        Some((*end_qpc_us, path.clone(), false))
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some((end_qpc_us, path, ok)) = promote {
                if ok {
                    *slot = StorageSlot::Disk { end_qpc_us, path };
                } else if let StorageSlot::DiskPending { fallback, .. } = slot {
                    // Disk full/error: keep segment safely in memory rather than losing data.
                    *slot = StorageSlot::Memory(fallback.clone());
                }
            }
        }
    }

    fn seal_current_segment(&mut self, end_qpc_us: u64) {
        self.promote_completed_disk_slots();

        let start_qpc_us = self.current_start_qpc.unwrap_or(end_qpc_us);
        let id = self.next_segment_id;
        self.next_segment_id += 1;

        let seg = Arc::new(ReplaySegment {
            id,
            start_qpc_us,
            end_qpc_us,
            video_packets: std::mem::replace(&mut self.current_video, Vec::with_capacity(320)),
            audio_chunks: self.current_audio.drain(..).collect(),
        });

        match self.mode {
            BufferMode::MemoryRing | BufferMode::Auto => {
                self.slots.push_back(StorageSlot::Memory(seg));
            }
            BufferMode::DiskSegments => {
                let path = self
                    .tmp_dir
                    .join(format!("seg_{:x}_{:08}.alcorseg", self.session_tag, id));
                if let Some(ref tx) = self.disk_tx {
                    let ready = Arc::new(AtomicBool::new(false));
                    let failed = Arc::new(AtomicBool::new(false));
                    let cancelled = Arc::new(AtomicBool::new(false));
                    if tx
                        .send(DiskIoCmd::Write {
                            tmp_dir: self.tmp_dir.clone(),
                            path: path.clone(),
                            seg: seg.clone(),
                            ready: ready.clone(),
                            failed: failed.clone(),
                            cancelled: cancelled.clone(),
                        })
                        .is_ok()
                    {
                        self.slots.push_back(StorageSlot::DiskPending {
                            end_qpc_us,
                            path,
                            fallback: seg,
                            ready,
                            failed,
                            cancelled,
                        });
                    } else {
                        self.slots.push_back(StorageSlot::Memory(seg));
                    }
                } else {
                    self.slots.push_back(StorageSlot::Memory(seg));
                }
            }
        }

        self.evict_expired(end_qpc_us);
        if self.mode == BufferMode::DiskSegments {
            self.evict_excess_ram_fallback();
        }
    }

    /// Bounds in-RAM fallback segments in `DiskSegments` mode so a slow/full disk never causes OOM.
    fn evict_excess_ram_fallback(&mut self) {
        let mut ram_bytes: usize = self
            .slots
            .iter()
            .map(|s| match s {
                StorageSlot::Memory(seg) => seg.approx_bytes(),
                StorageSlot::DiskPending { fallback, .. } => fallback.approx_bytes(),
                StorageSlot::Disk { .. } => 0,
            })
            .sum();
        while ram_bytes > self.max_fallback_ram_bytes && self.slots.len() > 1 {
            let Some(evicted) = self.slots.pop_front() else {
                break;
            };
            match evicted {
                StorageSlot::Memory(seg) => {
                    ram_bytes = ram_bytes.saturating_sub(seg.approx_bytes());
                }
                StorageSlot::DiskPending {
                    path,
                    fallback,
                    cancelled,
                    ..
                } => {
                    ram_bytes = ram_bytes.saturating_sub(fallback.approx_bytes());
                    cancelled.store(true, Ordering::Release);
                    if let Some(ref tx) = self.disk_tx {
                        let _ = tx.send(DiskIoCmd::Delete(path));
                    } else {
                        let _ = fs::remove_file(path);
                    }
                }
                StorageSlot::Disk { path, .. } => {
                    if let Some(ref tx) = self.disk_tx {
                        let _ = tx.send(DiskIoCmd::Delete(path));
                    } else {
                        let _ = fs::remove_file(path);
                    }
                }
            }
        }
    }

    fn evict_expired(&mut self, newest_qpc_us: u64) {
        let cutoff = newest_qpc_us.saturating_sub(self.max_duration_us);
        while let Some(front) = self.slots.front() {
            let front_end = match front {
                StorageSlot::Memory(s) => s.end_qpc_us,
                StorageSlot::DiskPending { end_qpc_us, .. }
                | StorageSlot::Disk { end_qpc_us, .. } => *end_qpc_us,
            };
            if front_end > cutoff || self.slots.len() <= 1 {
                break;
            }
            if let Some(evicted) = self.slots.pop_front() {
                match evicted {
                    StorageSlot::Disk { path, .. } => {
                        if let Some(ref tx) = self.disk_tx {
                            let _ = tx.send(DiskIoCmd::Delete(path));
                        } else {
                            let _ = fs::remove_file(path);
                        }
                    }
                    StorageSlot::DiskPending {
                        path, cancelled, ..
                    } => {
                        cancelled.store(true, Ordering::Release);
                        if let Some(ref tx) = self.disk_tx {
                            let _ = tx.send(DiskIoCmd::Delete(path));
                        } else {
                            let _ = fs::remove_file(path);
                        }
                    }
                    StorageSlot::Memory(_) => {}
                }
            }
        }
    }

    /// Lightweight non-blocking export snapshot: bumps `Arc` refcounts for memory slots and
    /// collects disk segment paths (zero synchronous disk I/O on the caller thread).
    pub fn snapshot_sources_for_export(&self) -> Vec<ExportSource> {
        let mut out = Vec::with_capacity(self.slots.len() + 1);
        for slot in &self.slots {
            match slot {
                StorageSlot::Memory(s) => out.push(ExportSource::Memory(s.clone())),
                StorageSlot::DiskPending {
                    path,
                    fallback,
                    ready,
                    ..
                } => {
                    if ready.load(Ordering::Acquire) {
                        out.push(ExportSource::DiskPath {
                            path: path.clone(),
                            delete_after: false,
                        });
                    } else {
                        out.push(ExportSource::Memory(fallback.clone()));
                    }
                }
                StorageSlot::Disk { path, .. } => {
                    out.push(ExportSource::DiskPath {
                        path: path.clone(),
                        delete_after: false,
                    });
                }
            }
        }
        if !self.current_video.is_empty() || !self.current_audio.is_empty() {
            let start = self
                .current_start_qpc
                .or_else(|| self.current_video.first().map(|p| p.qpc_us))
                .or_else(|| self.current_audio.front().map(|a| a.qpc_us))
                .unwrap_or(0);
            let end = self
                .current_video
                .last()
                .map(|p| p.qpc_us + p.duration_us)
                .or_else(|| self.current_audio.back().map(|a| a.qpc_us))
                .unwrap_or(start);
            out.push(ExportSource::Memory(Arc::new(ReplaySegment {
                id: self.next_segment_id,
                start_qpc_us: start,
                end_qpc_us: end,
                video_packets: self.current_video.clone(),
                audio_chunks: self.current_audio.iter().cloned().collect(),
            })));
        }
        out
    }

    /// Cut-point export take: atomically drains all buffered segments and current packets
    /// up to this instant so consecutive saves start fresh from the cut point (capped at
    /// `duration_secs`) without ever re-exporting already-saved footage.
    ///
    /// Returns an empty `Vec` (leaving buffered audio untouched) if no video packets have
    /// been recorded since the last cut point.
    pub fn take_sources_for_export(&mut self) -> Vec<ExportSource> {
        if self.slots.is_empty() && self.current_video.is_empty() {
            return Vec::new();
        }
        self.promote_completed_disk_slots();
        let newest_qpc = self
            .current_video
            .last()
            .map(|p| p.qpc_us.saturating_add(p.duration_us))
            .or_else(|| {
                self.slots.back().map(|s| match s {
                    StorageSlot::Memory(seg) => seg.end_qpc_us,
                    StorageSlot::DiskPending { end_qpc_us, .. }
                    | StorageSlot::Disk { end_qpc_us, .. } => *end_qpc_us,
                })
            })
            .unwrap_or(0);
        if newest_qpc > 0 {
            self.evict_expired(newest_qpc);
        }
        let mut out = Vec::with_capacity(self.slots.len() + 1);
        while let Some(slot) = self.slots.pop_front() {
            match slot {
                StorageSlot::Memory(s) => out.push(ExportSource::Memory(s)),
                StorageSlot::DiskPending {
                    path,
                    fallback,
                    cancelled,
                    ..
                } => {
                    // Cancel any queued disk write, queue FIFO delete, and export
                    // directly from the in-memory `Arc<ReplaySegment>` (zero disk I/O, zero race).
                    cancelled.store(true, Ordering::Release);
                    if let Some(ref tx) = self.disk_tx {
                        let _ = tx.send(DiskIoCmd::Delete(path));
                    } else {
                        let _ = fs::remove_file(path);
                    }
                    out.push(ExportSource::Memory(fallback));
                }
                StorageSlot::Disk { path, .. } => {
                    // Hand ownership of the already-flushed disk segment directly to the
                    // background muxer thread (ZERO file opens on the calling UI thread).
                    out.push(ExportSource::DiskPath {
                        path,
                        delete_after: true,
                    });
                }
            }
        }
        if !self.current_video.is_empty() || !self.current_audio.is_empty() {
            let start = self
                .current_start_qpc
                .or_else(|| self.current_video.first().map(|p| p.qpc_us))
                .or_else(|| self.current_audio.front().map(|a| a.qpc_us))
                .unwrap_or(0);
            let end = self
                .current_video
                .last()
                .map(|p| p.qpc_us + p.duration_us)
                .or_else(|| self.current_audio.back().map(|a| a.qpc_us))
                .unwrap_or(start);
            let id = self.next_segment_id;
            self.next_segment_id += 1;
            out.push(ExportSource::Memory(Arc::new(ReplaySegment {
                id,
                start_qpc_us: start,
                end_qpc_us: end,
                video_packets: std::mem::take(&mut self.current_video),
                audio_chunks: self.current_audio.drain(..).collect(),
            })));
        }
        self.current_start_qpc = None;
        out
    }

    /// Snapshots all buffered segments plus current in-progress packets for MP4 export.
    pub fn snapshot_for_export(&self) -> Vec<Arc<ReplaySegment>> {
        self.snapshot_sources_for_export()
            .into_iter()
            .filter_map(ExportSource::materialize)
            .collect()
    }

    pub fn clear_all(&mut self) {
        self.current_video.clear();
        self.current_audio.clear();
        self.current_start_qpc = None;
        while let Some(slot) = self.slots.pop_front() {
            match slot {
                StorageSlot::Disk { path, .. } => {
                    if let Some(ref tx) = self.disk_tx {
                        let _ = tx.send(DiskIoCmd::Delete(path));
                    } else {
                        let _ = fs::remove_file(path);
                    }
                }
                StorageSlot::DiskPending {
                    path, cancelled, ..
                } => {
                    cancelled.store(true, Ordering::Release);
                    if let Some(ref tx) = self.disk_tx {
                        let _ = tx.send(DiskIoCmd::Delete(path));
                    } else {
                        let _ = fs::remove_file(path);
                    }
                }
                StorageSlot::Memory(_) => {}
            }
        }
    }
}

impl Drop for DualModeRingBuffer {
    fn drop(&mut self) {
        self.clear_all();
        self.disk_tx = None;
        if let Some(h) = self.disk_worker.take() {
            let _ = h.join();
        }
    }
}

fn write_segment_file(path: &Path, seg: &ReplaySegment) -> std::io::Result<()> {
    let file = fs::File::create(path)?;
    let mut f = BufWriter::with_capacity(256 * 1024, file);
    f.write_all(&seg.id.to_le_bytes())?;
    f.write_all(&seg.start_qpc_us.to_le_bytes())?;
    f.write_all(&seg.end_qpc_us.to_le_bytes())?;
    f.write_all(&(seg.video_packets.len() as u32).to_le_bytes())?;
    for v in &seg.video_packets {
        f.write_all(&v.qpc_us.to_le_bytes())?;
        f.write_all(&v.duration_us.to_le_bytes())?;
        f.write_all(&[v.is_keyframe as u8])?;
        f.write_all(&(v.data.len() as u32).to_le_bytes())?;
        f.write_all(&v.data)?;
    }
    f.write_all(&(seg.audio_chunks.len() as u32).to_le_bytes())?;
    for a in &seg.audio_chunks {
        f.write_all(&a.qpc_us.to_le_bytes())?;
        f.write_all(&a.sample_rate.to_le_bytes())?;
        f.write_all(&a.channels.to_le_bytes())?;
        f.write_all(&[a.track])?;
        f.write_all(&a.silent_frames.to_le_bytes())?;
        f.write_all(&(a.pcm_f32.len() as u32).to_le_bytes())?;
        if !a.pcm_f32.is_empty() {
            let byte_slice = unsafe {
                std::slice::from_raw_parts(a.pcm_f32.as_ptr() as *const u8, a.pcm_f32.len() * 4)
            };
            f.write_all(byte_slice)?;
        }
    }
    f.flush()?;
    Ok(())
}

fn read_segment_from_file(file: fs::File) -> std::io::Result<ReplaySegment> {
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if file_len > 1024 * 1024 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "segment file exceeds 1 GiB safety cap",
        ));
    }
    let mut f = BufReader::with_capacity(256 * 1024, file);
    let mut buf8 = [0u8; 8];
    let mut buf4 = [0u8; 4];
    let mut buf2 = [0u8; 2];
    let mut buf1 = [0u8; 1];

    f.read_exact(&mut buf8)?;
    let id = u64::from_le_bytes(buf8);
    f.read_exact(&mut buf8)?;
    let start_qpc_us = u64::from_le_bytes(buf8);
    f.read_exact(&mut buf8)?;
    let end_qpc_us = u64::from_le_bytes(buf8);

    f.read_exact(&mut buf4)?;
    let v_count = u32::from_le_bytes(buf4) as usize;
    if (v_count as u64).saturating_mul(21) > file_len {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "corrupt video packet count",
        ));
    }
    let mut video_packets = Vec::with_capacity(v_count.min(4096));
    for _ in 0..v_count {
        f.read_exact(&mut buf8)?;
        let qpc_us = u64::from_le_bytes(buf8);
        f.read_exact(&mut buf8)?;
        let duration_us = u64::from_le_bytes(buf8);
        f.read_exact(&mut buf1)?;
        let is_keyframe = buf1[0] != 0;
        f.read_exact(&mut buf4)?;
        let len = u32::from_le_bytes(buf4) as usize;
        if len as u64 > file_len {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "corrupt video packet length",
            ));
        }
        let mut data = vec![0u8; len];
        f.read_exact(&mut data)?;
        video_packets.push(EncodedVideoPacket {
            qpc_us,
            duration_us,
            is_keyframe,
            data,
        });
    }

    f.read_exact(&mut buf4)?;
    let a_count = u32::from_le_bytes(buf4) as usize;
    if (a_count as u64).saturating_mul(22) > file_len {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "corrupt audio chunk count",
        ));
    }
    let mut audio_chunks = Vec::with_capacity(a_count.min(4096));
    for _ in 0..a_count {
        f.read_exact(&mut buf8)?;
        let qpc_us = u64::from_le_bytes(buf8);
        f.read_exact(&mut buf4)?;
        let sample_rate = u32::from_le_bytes(buf4);
        f.read_exact(&mut buf2)?;
        let channels = u16::from_le_bytes(buf2);
        f.read_exact(&mut buf1)?;
        let track = buf1[0];
        f.read_exact(&mut buf4)?;
        let silent_frames = u32::from_le_bytes(buf4);
        f.read_exact(&mut buf4)?;
        let len = u32::from_le_bytes(buf4) as usize;
        if (len as u64).saturating_mul(4) > file_len {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "corrupt audio PCM length",
            ));
        }
        let pcm_f32 = if len > 0 {
            let mut v = vec![0.0f32; len];
            let byte_slice =
                unsafe { std::slice::from_raw_parts_mut(v.as_mut_ptr() as *mut u8, len * 4) };
            f.read_exact(byte_slice)?;
            v
        } else {
            Vec::new()
        };
        audio_chunks.push(AudioChunk {
            qpc_us,
            sample_rate,
            channels,
            track,
            pcm_f32,
            silent_frames,
        });
    }

    Ok(ReplaySegment {
        id,
        start_qpc_us,
        end_qpc_us,
        video_packets,
        audio_chunks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_pkt(sec: u64, is_kf: bool) -> EncodedVideoPacket {
        EncodedVideoPacket {
            qpc_us: sec * 1_000_000,
            duration_us: 1_000_000,
            is_keyframe: is_kf,
            data: vec![0xAA; 64],
        }
    }

    #[test]
    fn cut_point_consecutive_saves_reset_window_and_respect_cap() {
        // Configured 300s window, 5s segments. Feed 8 minutes (0..=480s).
        let mut ring = DualModeRingBuffer::new(
            BufferMode::MemoryRing,
            300,
            5,
            18,
            std::env::temp_dir().join("alcor_test_cut_mem"),
        );
        for sec in 0..=480u64 {
            ring.push_video(make_pkt(sec, sec % 5 == 0));
        }

        // 1st save at 8:00 -> capped to ~300s (starts around 180s, ends at 480s).
        let first: Vec<_> = ring
            .take_sources_for_export()
            .into_iter()
            .filter_map(ExportSource::materialize)
            .collect();
        let first_pkts: Vec<_> = first.iter().flat_map(|s| s.video_packets.iter()).collect();
        let first_start_s = first_pkts.first().unwrap().qpc_us / 1_000_000;
        let first_end_s = first_pkts.last().unwrap().qpc_us / 1_000_000;
        assert_eq!(first_end_s, 480);
        assert!(
            (175..=185).contains(&first_start_s),
            "expected ~300s clip starting near 180s, got {first_start_s}..={first_end_s}"
        );

        // Immediate save right after cut point with zero new frames -> empty.
        assert!(ring.take_sources_for_export().is_empty());

        // 10 seconds later (481..=490s, starting with forced IDR keyframe at 481s).
        for sec in 481..=490u64 {
            ring.push_video(make_pkt(sec, sec == 481 || sec % 5 == 0));
        }
        let second: Vec<_> = ring
            .take_sources_for_export()
            .into_iter()
            .filter_map(ExportSource::materialize)
            .collect();
        let second_pkts: Vec<_> = second.iter().flat_map(|s| s.video_packets.iter()).collect();
        assert_eq!(second_pkts.first().unwrap().qpc_us / 1_000_000, 481);
        assert_eq!(second_pkts.last().unwrap().qpc_us / 1_000_000, 490);
        assert_eq!(second_pkts.len(), 10);
    }

    #[test]
    fn disk_segments_take_cleans_up_files_after_materialize() {
        let dir = std::env::temp_dir().join(format!("alcor_test_cut_disk_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut ring = DualModeRingBuffer::new(BufferMode::DiskSegments, 30, 2, 18, dir.clone());
        for sec in 0..=10u64 {
            ring.push_video(make_pkt(sec, sec % 2 == 0));
        }
        // Let background writer flush disk segments.
        std::thread::sleep(std::time::Duration::from_millis(80));

        let sources = ring.take_sources_for_export();
        let segs: Vec<_> = sources
            .into_iter()
            .filter_map(ExportSource::materialize)
            .collect();
        let total_pkts: usize = segs.iter().map(|s| s.video_packets.len()).sum();
        assert_eq!(total_pkts, 11);

        // Wait briefly for any queued FIFO deletes on disk_worker.
        drop(ring);
        let remaining: Vec<_> = fs::read_dir(&dir).into_iter().flatten().flatten().collect();
        let _ = fs::remove_dir_all(&dir);
        assert!(
            remaining.is_empty(),
            "expected all cut disk segments cleaned up, found {remaining:?}"
        );
    }
}
