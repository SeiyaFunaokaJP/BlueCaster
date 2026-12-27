//! LE Audio unicast sink tool (developer mode): the role [`LeSinkTool`],
//! what the stack reports to the decoder and the state it keeps. Nothing of
//! LC3 belongs here: the SDUs travel as they arrived.

use std::sync::atomic::AtomicU64;
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex, MutexGuard};

/// What the tool is given when it turns it on
pub struct LeSinkSetup {
    /// Where the stack's events go (never waited on: a full queue drops)
    pub media: SyncSender<LeSinkEvent>,
}

/// One ASE (one stream) of the configured sink
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeSinkStream {
    /// Channels of the ASE (1 or 2)
    pub channels: u8,
    /// Audio locations of the channels, channel n = bit n
    pub allocation: u32,
    /// Octets per codec frame and channel
    pub octets: u16,
}

/// The codec configuration of the sink's ASEs
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeSinkConfig {
    pub sample_rate: u32,
    /// 7500 or 10000
    pub frame_us: u32,
    /// One entry per ASE, in ASE id order (stream index = position)
    pub streams: Vec<LeSinkStream>,
}

/// What the stack sends to the decoder
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeSinkEvent {
    /// The ASEs are configured: a new decoder (stream index = ASE id - 1)
    Config { generation: u32, config: LeSinkConfig },
    /// One ISO SDU of a stream
    Sdu { stream: u8, sequence: u16, status: u8, data: Vec<u8> },
    /// The stream ended (ASEs released, link lost or the tool turned off)
    Stopped,
}

/// The tool as the code above reads it
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LeSinkState {
    pub on: bool,
    /// Other devices can find the PC now
    pub visible: bool,
    /// A source is connected
    pub connected: bool,
    /// The device connected to the sink (never logged)
    pub remote: Option<[u8; 6]>,
    /// At least one ASE is Streaming
    pub streaming: bool,
    pub config: Option<LeSinkConfig>,
    /// Counts configurations: SDUs of an older one are stale
    pub generation: u32,
}

/// What the stack's thread and the code above share
#[derive(Debug, Default)]
pub struct LeSinkShared {
    state: Mutex<LeSinkState>,
    /// ISO SDUs received, and those the caller's queue had no room for
    pub packets: AtomicU64,
    pub dropped: AtomicU64,
    /// Bytes of the SDUs received
    pub bytes: AtomicU64,
}

impl LeSinkShared {
    pub fn state(&self) -> LeSinkState {
        self.lock().clone()
    }

    pub fn update<R>(&self, f: impl FnOnce(&mut LeSinkState) -> R) -> R {
        f(&mut self.lock())
    }

    fn lock(&self) -> MutexGuard<'_, LeSinkState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The LE Audio unicast sink tool (developer mode): the PC as a Bluetooth LE
/// Audio speaker for a phone or another LE Audio source.
pub trait LeSinkTool: Send + Sync {
    /// Turns the tool on: other devices can find the PC while it is on,
    /// connect and stream to it; the SDUs go to `setup.media`. The source's
    /// state lives in the returned [`LeSinkShared`]. None when the stack did
    /// not answer or its LE core does not run.
    fn le_sink_enable(&self, setup: LeSinkSetup) -> Option<Arc<LeSinkShared>>;

    /// Turns the tool off: the source's link closes, advertising stops.
    fn le_sink_disable(&self);
}
