//! BAP unicast sink (the PC as an LE Audio speaker, developer mode): the
//! PACS and ASCS server a phone or another LE Audio source configures.
//!
//! While the sink tool is on, the module advertises as a connectable LE
//! Audio sink (ASCS / CAS service data, a name in the scan response),
//! serves its PACS (LC3 16/24/32/48 kHz, 7.5/10 ms, 1 or 2 channels, 26-155
//! octets) and two Sink ASEs, and accepts the CIS the source asks for. The
//! ASE Control Point writes (Config Codec, Config QoS, Enable, Update
//! Metadata, Disable, Release) are applied to the two ASEs; the source's
//! ISO SDUs go to the decoder through the LE core (`LeCore::sink`).

use bt_api::{LeSinkConfig, LeSinkEvent, LeSinkShared, LeSinkStream};
use btstack_sys::consts::*;
use btstack_sys::events;
use le_audio::defs::{
    AD_APPEARANCE, AD_FLAGS, AD_NAME_COMPLETE, AD_SERVICE_DATA_UUID16, AD_UUID16_COMPLETE, ASE_REASON_CODEC_ID,
    ASE_REASON_CODEC_SPECIFIC_CONFIGURATION, ASE_REASON_FRAMING, ASE_REASON_INVALID_ASE_CIS_MAPPING,
    ASE_REASON_MAX_SDU_SIZE, ASE_REASON_MAX_TRANSPORT_LATENCY, ASE_REASON_NONE, ASE_REASON_PHY,
    ASE_REASON_PRESENTATION_DELAY, ASE_REASON_SDU_INTERVAL, ASE_RESP_INVALID_ASE_ID, ASE_RESP_INVALID_ASE_STATE,
    ASE_RESP_INVALID_CONFIG_PARAMETER, ASE_RESP_REJECTED_METADATA, ASE_RESP_SUCCESS,
    ASE_RESP_UNSUPPORTED_AUDIO_CAPABILITIES, ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_RESP_UNSUPPORTED_METADATA,
    AseState, CFG_CHANNEL_ALLOCATION, CFG_FRAME_BLOCKS_PER_SDU, CFG_FRAME_DURATION, CFG_OCTETS_PER_FRAME,
    CFG_SAMPLING_FREQUENCY, CODING_FORMAT_LC3, CONTEXT_CONVERSATIONAL, CONTEXT_GAME, CONTEXT_MEDIA,
    CONTEXT_UNSPECIFIED, LOCATION_FRONT_LEFT, LOCATION_FRONT_RIGHT, META_STREAMING_CONTEXTS, PHY_1M, PHY_2M,
    UUID_CHR_ASE_CONTROL_POINT, UUID_CHR_AVAILABLE_AUDIO_CONTEXTS, UUID_CHR_SINK_ASE, UUID_CHR_SINK_AUDIO_LOCATIONS,
    UUID_CHR_SINK_PAC, UUID_CHR_SUPPORTED_AUDIO_CONTEXTS, UUID_SERVICE_ASCS, UUID_SERVICE_CAS, UUID_SERVICE_PACS,
    sf_code_to_hz,
};
use le_audio::ltv;
use le_audio::pacs_ascs::{
    ConfigCodec, ConfigQos, CpOperation, CpResponseEntry, cp_refusal, cp_response_bytes, parse_cp_operation,
    sink_pac_value,
};

use super::super::LeDeviceId;
use super::super::core::LeCtx;
use super::super::gatt_server::{
    ATT_PROPERTY_NOTIFY, ATT_PROPERTY_READ, ATT_PROPERTY_WRITE, ATT_PROPERTY_WRITE_WITHOUT_RESPONSE,
    ATT_SECURITY_ENCRYPTED, AttUuid, GattServerBuilder,
};
use super::super::module::{ATT_ERROR_READ_NOT_PERMITTED, ATT_ERROR_WRITE_NOT_PERMITTED};
use super::super::module::{LeModule, LeModuleEntry, LeModuleSetup};

/// The sink's advertising name: the same as the Classic name, so a phone
/// shows one dual-mode device with LE Audio rather than two (BlueCaster and
/// BlueCaster LE), and the name fits with flags and ASCS/CAS service data in
/// the 31-byte legacy advertising data
pub const SINK_NAME: &str = "BlueCaster";

/// The audio contexts the sink supports (and advertises)
const SUPPORTED_CONTEXTS: u16 = CONTEXT_MEDIA | CONTEXT_UNSPECIFIED | CONTEXT_CONVERSATIONAL | CONTEXT_GAME;

/// Octets per LC3 frame the PAC lists
const MIN_OCTETS: u16 = 26;
const MAX_OCTETS: u16 = 155;

/// The longest presentation delay the ASEs list
const PRESENTATION_DELAY_MAX_US: u32 = 40_000;

/// Tries to disconnect a CIS while HCI has no room for the command, and the
/// time between them
const DISCONNECT_TRIES: u8 = 50;
const DISCONNECT_RETRY_MS: u32 = 20;

/// Disconnects a CIS of the sink, again a little later while the command
/// cannot be sent: a Releasing ASE waits for the CIS to go down
fn disconnect_cis(ctx: &mut LeCtx<'_>, cis: u16, tries: u8) {
    let status = ctx.stack().cmd_disconnect(cis, ERROR_CODE_REMOTE_USER_TERMINATED_CONNECTION);
    tracing::debug!("LE Audio sink: disconnect CIS 0x{cis:04X} -> 0x{status:02X}");
    if status == ERROR_CODE_SUCCESS {
        return;
    }
    if tries == 0 {
        tracing::warn!("LE Audio sink: CIS 0x{cis:04X} could not be disconnected (0x{status:02X})");
        return;
    }
    ctx.run_after(
        DISCONNECT_RETRY_MS,
        Box::new(move |ctx| {
            // Down meanwhile (the source closed it, or the link was lost)
            if ctx.core.sink_has_cis(cis) {
                disconnect_cis(ctx, cis, tries - 1);
            }
        }),
    );
}

/// One Sink ASE of the module
#[derive(Debug, Clone)]
struct SinkAse {
    id: u8,
    state: AseState,
    // Codec Configured
    sample_rate: u32,
    frame_us: u32,
    channels: u8,
    allocation: u32,
    octets: u16,
    config: Vec<u8>,
    // QoS Configured
    cig_id: u8,
    cis_id: u8,
    sdu_interval_us: u32,
    framing: u8,
    phy: u8,
    max_sdu: u16,
    rtn: u8,
    max_latency_ms: u16,
    presentation_delay_us: u32,
    // Enabling / Streaming / Disabling
    metadata: Vec<u8>,
    cis_handle: Option<u16>,
    /// The CIS this ASE used, until its disconnection is reported
    closing_cis: Option<u16>,
}

impl SinkAse {
    fn new(id: u8) -> SinkAse {
        SinkAse {
            id,
            state: AseState::Idle,
            sample_rate: 0,
            frame_us: 0,
            channels: 0,
            allocation: 0,
            octets: 0,
            config: Vec::new(),
            cig_id: 0,
            cis_id: 0,
            sdu_interval_us: 0,
            framing: 0,
            phy: 0,
            max_sdu: 0,
            rtn: 0,
            max_latency_ms: 0,
            presentation_delay_us: 0,
            metadata: Vec::new(),
            cis_handle: None,
            closing_cis: None,
        }
    }

    fn configured(&self) -> bool {
        self.sample_rate != 0 && self.channels != 0 && self.octets != 0
    }

    fn active(&self) -> bool {
        matches!(self.state, AseState::Enabling | AseState::Streaming)
    }

    fn streaming(&self) -> bool {
        self.state == AseState::Streaming
    }

    fn configure_codec(&mut self, cc: &ConfigCodec) -> Result<(), (u8, u8)> {
        if !matches!(self.state, AseState::Idle | AseState::CodecConfigured | AseState::QosConfigured) {
            return Err((ASE_RESP_INVALID_ASE_STATE, ASE_REASON_NONE));
        }
        if cc.codec_id != [CODING_FORMAT_LC3, 0, 0, 0, 0] {
            return Err((ASE_RESP_UNSUPPORTED_AUDIO_CAPABILITIES, ASE_REASON_CODEC_ID));
        }
        let bad = || (ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_CODEC_SPECIFIC_CONFIGURATION);
        let cfg = cc.config.as_slice();
        let sf = ltv::find(cfg, CFG_SAMPLING_FREQUENCY).filter(|v| !v.is_empty()).map(|v| v[0]).ok_or_else(bad)?;
        let sample_rate = sf_code_to_hz(sf);
        if !matches!(sample_rate, 16000 | 24000 | 32000 | 48000) {
            return Err(bad());
        }
        let fd = ltv::find(cfg, CFG_FRAME_DURATION).filter(|v| !v.is_empty()).map(|v| v[0]).ok_or_else(bad)?;
        let frame_us = match fd {
            0x00 => 7500,
            0x01 => 10000,
            _ => return Err(bad()),
        };
        let allocation = match ltv::find(cfg, CFG_CHANNEL_ALLOCATION) {
            Some(v) if v.len() == 4 => u32::from_le_bytes([v[0], v[1], v[2], v[3]]),
            Some(_) => return Err(bad()),
            None => 0,
        };
        if allocation & !(LOCATION_FRONT_LEFT | LOCATION_FRONT_RIGHT) != 0 {
            return Err(bad());
        }
        let channels = if allocation == 0 { 1 } else { allocation.count_ones() };
        if channels == 0 || channels > 2 {
            return Err(bad());
        }
        let octets = ltv::find(cfg, CFG_OCTETS_PER_FRAME)
            .filter(|v| v.len() >= 2)
            .map(|v| u16::from_le_bytes([v[0], v[1]]))
            .ok_or_else(bad)?;
        if !(MIN_OCTETS..=MAX_OCTETS).contains(&octets) {
            return Err(bad());
        }
        if let Some(v) = ltv::find(cfg, CFG_FRAME_BLOCKS_PER_SDU).filter(|v| !v.is_empty())
            && v[0] != 1
        {
            return Err(bad());
        }
        self.sample_rate = sample_rate;
        self.frame_us = frame_us;
        self.channels = channels as u8;
        self.allocation = allocation;
        self.octets = octets;
        self.config = cfg.to_vec();
        self.cig_id = 0;
        self.cis_id = 0;
        self.metadata.clear();
        self.cis_handle = None;
        self.state = AseState::CodecConfigured;
        Ok(())
    }

    fn configure_qos(&mut self, q: &ConfigQos) -> Result<(), (u8, u8)> {
        if !matches!(self.state, AseState::CodecConfigured | AseState::QosConfigured) {
            return Err((ASE_RESP_INVALID_ASE_STATE, ASE_REASON_NONE));
        }
        if q.sdu_interval_us != self.frame_us {
            return Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_SDU_INTERVAL));
        }
        if q.framing != 0 {
            return Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_FRAMING));
        }
        if q.phy & (PHY_1M | PHY_2M) == 0 {
            return Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_PHY));
        }
        let need = self.octets * u16::from(self.channels);
        if q.max_sdu < need {
            return Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_MAX_SDU_SIZE));
        }
        if !(5..=200).contains(&q.max_transport_latency_ms) {
            return Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_MAX_TRANSPORT_LATENCY));
        }
        if q.presentation_delay_us > 1_000_000 {
            return Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_PRESENTATION_DELAY));
        }
        self.cig_id = q.cig_id;
        self.cis_id = q.cis_id;
        self.sdu_interval_us = q.sdu_interval_us;
        self.framing = q.framing;
        self.phy = q.phy;
        self.max_sdu = q.max_sdu;
        self.rtn = q.rtn;
        self.max_latency_ms = q.max_transport_latency_ms;
        self.presentation_delay_us = q.presentation_delay_us;
        self.state = AseState::QosConfigured;
        Ok(())
    }

    /// The Release operation: Releasing until the CIS is down ([`Self::released`])
    fn release(&mut self) -> Result<(), (u8, u8)> {
        if matches!(self.state, AseState::Idle | AseState::Releasing) {
            return Err((ASE_RESP_INVALID_ASE_STATE, ASE_REASON_NONE));
        }
        self.state = AseState::Releasing;
        Ok(())
    }

    /// The Released operation, the server's own: Releasing ends in Idle once
    /// no CIS is left (nothing of the configuration is kept). True when it did.
    fn released(&mut self) -> bool {
        if self.state != AseState::Releasing || self.cis_handle.is_some() || self.closing_cis.is_some() {
            return false;
        }
        *self = SinkAse::new(self.id);
        true
    }

    fn enable(&mut self, metadata: &[u8]) -> Result<(), (u8, u8)> {
        if self.state != AseState::QosConfigured {
            return Err((ASE_RESP_INVALID_ASE_STATE, ASE_REASON_NONE));
        }
        validate_metadata(metadata, true)?;
        self.metadata = metadata.to_vec();
        self.state = AseState::Enabling;
        Ok(())
    }

    fn update_metadata(&mut self, metadata: &[u8]) -> Result<(), (u8, u8)> {
        if !matches!(self.state, AseState::Enabling | AseState::Streaming) {
            return Err((ASE_RESP_INVALID_ASE_STATE, ASE_REASON_NONE));
        }
        validate_metadata(metadata, false)?;
        self.metadata = metadata.to_vec();
        Ok(())
    }
}

/// Checks the Enable / Update Metadata metadata: Streaming Audio Contexts
/// (0x02) with a context the sink supports; the CCID list and other
/// metadata are accepted as they come
fn validate_metadata(metadata: &[u8], required: bool) -> Result<(), (u8, u8)> {
    let mut pos = 0usize;
    let mut contexts = None;
    while pos < metadata.len() {
        let len = usize::from(metadata[pos]);
        if len == 0 {
            pos += 1;
            continue;
        }
        if pos + 1 + len > metadata.len() {
            return Err((ASE_RESP_REJECTED_METADATA, ASE_REASON_NONE));
        }
        let ty = metadata[pos + 1];
        let v = &metadata[pos + 2..pos + 1 + len];
        if ty == META_STREAMING_CONTEXTS {
            if v.len() < 2 {
                return Err((ASE_RESP_REJECTED_METADATA, ASE_REASON_NONE));
            }
            contexts = Some(u16::from_le_bytes([v[0], v[1]]));
        }
        pos += 1 + len;
    }
    let Some(c) = contexts else {
        return if required { Err((ASE_RESP_UNSUPPORTED_METADATA, ASE_REASON_NONE)) } else { Ok(()) };
    };
    if c & SUPPORTED_CONTEXTS == 0 {
        return Err((ASE_RESP_UNSUPPORTED_METADATA, ASE_REASON_NONE));
    }
    Ok(())
}

/// The sink tool's module state
pub struct BapSinkModule {
    enabled: bool,
    // PACS
    pacs_sink_pac: u16,
    pacs_sink_locations: u16,
    pacs_available: u16,
    pacs_supported: u16,
    // ASCS
    ase_handles: [u16; 2],
    ase_cp: u16,
    ases: [SinkAse; 2],
    /// The connection whose source configured the ASEs
    client: Option<u16>,
    /// The sink's connected ACL handle (the central)
    link: Option<u16>,
    /// The remote device id (for the core's device list)
    dev: Option<LeDeviceId>,
    /// Configuration generation
    generation: u32,
    /// CIS handles the central asked for, by ASE index
    pending_cis: [Option<u16>; 2],
}

impl BapSinkModule {
    fn new() -> BapSinkModule {
        BapSinkModule {
            enabled: false,
            pacs_sink_pac: 0,
            pacs_sink_locations: 0,
            pacs_available: 0,
            pacs_supported: 0,
            ase_handles: [0; 2],
            ase_cp: 0,
            ases: [SinkAse::new(1), SinkAse::new(2)],
            client: None,
            link: None,
            dev: None,
            generation: 0,
            pending_cis: [None; 2],
        }
    }

    fn reset(&mut self) {
        self.ases = [SinkAse::new(1), SinkAse::new(2)];
        self.client = None;
        self.pending_cis = [None; 2];
    }

    fn index(&self, ase_id: u8) -> Option<usize> {
        (1..=2).contains(&ase_id).then_some(usize::from(ase_id - 1))
    }

    fn shared(ctx: &LeCtx<'_>) -> Option<std::sync::Arc<LeSinkShared>> {
        ctx.core.sink.as_ref().map(|l| l.shared.clone())
    }

    /// The ASE characteristic value of ASE `idx` (ASCS 1.0 3.2)
    fn ase_value(&self, idx: usize) -> Vec<u8> {
        let a = &self.ases[idx];
        let mut v = vec![a.id, a.state as u8];
        match a.state {
            AseState::CodecConfigured => {
                v.push(0); // preferred framing: unframed
                v.push(PHY_2M); // preferred PHY
                v.push(2); // preferred retransmission number
                v.extend_from_slice(&40u16.to_le_bytes()); // preferred max transport latency
                v.extend_from_slice(&[0; 3]); // supported presentation delay min
                // supported presentation delay max: BAP wants 40 ms in the range
                v.extend_from_slice(&PRESENTATION_DELAY_MAX_US.to_le_bytes()[..3]);
                v.extend_from_slice(&[0; 3]); // preferred presentation delay min: none
                v.extend_from_slice(&[0; 3]); // preferred presentation delay max: none
                v.extend_from_slice(&[CODING_FORMAT_LC3, 0, 0, 0, 0]);
                v.push(a.config.len() as u8);
                v.extend_from_slice(&a.config);
            }
            AseState::QosConfigured => {
                v.extend_from_slice(&[a.cig_id, a.cis_id]);
                v.extend_from_slice(&a.sdu_interval_us.to_le_bytes()[..3]);
                v.extend_from_slice(&[a.framing, a.phy]);
                v.extend_from_slice(&a.max_sdu.to_le_bytes());
                v.push(a.rtn);
                v.extend_from_slice(&a.max_latency_ms.to_le_bytes());
                v.extend_from_slice(&a.presentation_delay_us.to_le_bytes()[..3]);
            }
            AseState::Enabling | AseState::Streaming | AseState::Disabling => {
                v.extend_from_slice(&[a.cig_id, a.cis_id, a.metadata.len() as u8]);
                v.extend_from_slice(&a.metadata);
            }
            _ => {}
        }
        v
    }

    /// Sends the decoder the configuration of every active ASE
    fn emit_config(&mut self, ctx: &mut LeCtx<'_>) {
        let Some(config) = self.sink_config() else { return };
        let active: Vec<usize> = self.ases.iter().enumerate().filter(|(_, a)| a.active()).map(|(i, _)| i).collect();
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        tracing::info!(
            "LE Audio sink: configured {} Hz, {} us, ASEs {:?} (generation {generation})",
            config.sample_rate,
            config.frame_us,
            active.iter().map(|&i| self.ases[i].id).collect::<Vec<_>>()
        );
        ctx.core.sink_send(LeSinkEvent::Config { generation, config: config.clone() });
        if let Some(shared) = Self::shared(ctx) {
            // Counters are per configuration: the decoder starts fresh too
            shared.packets.store(0, std::sync::atomic::Ordering::Relaxed);
            shared.bytes.store(0, std::sync::atomic::Ordering::Relaxed);
            shared.dropped.store(0, std::sync::atomic::Ordering::Relaxed);
            shared.update(|s| {
                s.config = Some(config);
                s.generation = generation;
                s.streaming = false;
            });
        }
    }

    /// The decoder configuration of the active ASEs, None while none is
    /// configured or they do not share a sampling rate / frame duration
    fn sink_config(&self) -> Option<LeSinkConfig> {
        let active: Vec<usize> = self.ases.iter().enumerate().filter(|(_, a)| a.active()).map(|(i, _)| i).collect();
        if active.is_empty() {
            return None;
        }
        let first = &self.ases[active[0]];
        if !first.configured() {
            return None;
        }
        let (sample_rate, frame_us) = (first.sample_rate, first.frame_us);
        if active.iter().any(|&i| {
            let a = &self.ases[i];
            !a.configured() || a.sample_rate != sample_rate || a.frame_us != frame_us
        }) {
            tracing::warn!("LE Audio sink: the enabled ASEs do not share a sampling rate / frame duration");
            return None;
        }
        let mut streams = Vec::with_capacity(2);
        for (i, a) in self.ases.iter().enumerate() {
            if active.contains(&i) && a.configured() {
                streams.push(LeSinkStream { channels: a.channels, allocation: a.allocation, octets: a.octets });
            } else {
                streams.push(LeSinkStream { channels: 0, allocation: 0, octets: 0 });
            }
        }
        Some(LeSinkConfig { sample_rate, frame_us, streams })
    }

    fn update_streaming(&self, ctx: &LeCtx<'_>) {
        let active: Vec<&SinkAse> = self.ases.iter().filter(|a| a.active()).collect();
        let streaming = !active.is_empty() && active.iter().all(|a| a.streaming());
        if let Some(shared) = Self::shared(ctx) {
            shared.update(|s| s.streaming = streaming);
        }
    }

    fn notify_ase(&self, ctx: &mut LeCtx<'_>, con: u16, idx: usize) {
        let value = self.ase_value(idx);
        ctx.gatt_server().notify(con, self.ase_handles[idx], &value);
    }

    fn qos_conflict(&self, idx: usize, q: &ConfigQos) -> bool {
        self.ases.iter().enumerate().any(|(i, a)| {
            i != idx
                && a.configured()
                && !matches!(a.state, AseState::Idle | AseState::CodecConfigured)
                && a.cig_id == q.cig_id
                && a.cis_id == q.cis_id
        })
    }

    fn stop_cis(&mut self, ctx: &mut LeCtx<'_>, idx: usize) {
        if let Some(cis) = self.ases[idx].cis_handle.take() {
            // Its SDUs go nowhere from now on; on_cis_down still hears of it
            ctx.core.sink_close_cis(cis);
            self.ases[idx].closing_cis = Some(cis);
            // Out of the ATT callback: BTstack may have no command credit
            // left while an ATT write is answered
            ctx.run_after(0, Box::new(move |ctx| disconnect_cis(ctx, cis, DISCONNECT_TRIES)));
        }
        self.pending_cis[idx] = None;
    }

    /// After an ASE stopped: the decoder gets the configuration of those
    /// still active (one of a left / right pair plays on alone), or the end
    /// of the stream
    fn active_changed(&mut self, ctx: &mut LeCtx<'_>) {
        let Some(shared) = Self::shared(ctx) else { return };
        let Some(had) = shared.state().config else { return };
        match self.sink_config() {
            Some(config) if config == had => {}
            Some(_) => self.emit_config(ctx),
            None => {
                shared.update(|s| s.config = None);
                ctx.core.sink_send(LeSinkEvent::Stopped);
            }
        }
    }
}

/// Advertising data of the sink: flags, ASCS service data (targeted
/// announcement, available sink contexts, no source contexts), CAS service
/// data (targeted) and the audio appearance. The complete name and the LE
/// Audio service UUIDs go in the scan response.
fn sink_adv_data() -> Vec<u8> {
    let mut v = Vec::new();
    // Flags: LE General Discoverable, BR/EDR not supported. While the LE
    // sink tool runs, Classic page scan is off (see HostApp::update_page_scan),
    // so the PC really is reachable over LE only and a phone must not pick
    // the Classic A2DP path. The name matches the Classic name anyway.
    v.extend_from_slice(&[0x02, AD_FLAGS, 0x06]);
    // ASCS service data: announcement 0x01, sink contexts, source contexts 0,
    // metadata length 0
    let mut asc = Vec::new();
    asc.extend_from_slice(&UUID_SERVICE_ASCS.to_le_bytes());
    asc.push(0x01);
    asc.extend_from_slice(&SUPPORTED_CONTEXTS.to_le_bytes());
    asc.extend_from_slice(&0u16.to_le_bytes());
    asc.push(0);
    v.push(1 + asc.len() as u8);
    v.push(AD_SERVICE_DATA_UUID16);
    v.extend_from_slice(&asc);
    // CAS service data: targeted announcement (Android's LE Audio scanner
    // looks for CAP service data 0x01)
    v.extend_from_slice(&[4, AD_SERVICE_DATA_UUID16, UUID_SERVICE_CAS as u8, (UUID_SERVICE_CAS >> 8) as u8, 0x01]);
    // Appearance: Generic Wearable Audio Device (0x0940). Android maps it to
    // an Audio CoD with its LE Audio service bit, so the phone treats the PC
    // as an LE Audio device, not as a computer; the GATT Appearance
    // characteristic carries the same value while the tool is on.
    v.extend_from_slice(&[3, AD_APPEARANCE, 0x40, 0x09]);
    v
}

fn sink_scan_response() -> Vec<u8> {
    let mut v = Vec::new();
    let name = SINK_NAME.as_bytes();
    v.push(1 + name.len() as u8);
    v.push(AD_NAME_COMPLETE);
    v.extend_from_slice(name);
    // Service UUIDs (ASCS, PACS, CAS) for scanners that filter on them
    v.push(1 + 6);
    v.push(AD_UUID16_COMPLETE);
    for u in [UUID_SERVICE_ASCS, UUID_SERVICE_PACS, UUID_SERVICE_CAS] {
        v.extend_from_slice(&u.to_le_bytes());
    }
    v
}

fn start_sink_advertising(ctx: &mut LeCtx<'_>) -> bool {
    let adv = sink_adv_data();
    let scan = sink_scan_response();
    let status = ctx.stack().sink_advertise_start(&adv, &scan);
    if status != ERROR_CODE_SUCCESS {
        tracing::warn!("LE Audio sink: advertising could not start (0x{status:02X})");
        false
    } else {
        tracing::info!("LE Audio sink: advertising as \"{SINK_NAME}\"");
        true
    }
}

impl LeModule for BapSinkModule {
    fn name(&self) -> &'static str {
        "BAP sink"
    }

    fn add_gatt_services(&mut self, server: &mut GattServerBuilder<'_>) {
        // PACS: Sink PAC, Sink Audio Locations, Available / Supported Audio
        // Contexts. PACS and ASCS both require an encrypted link.
        server.begin_service(AttUuid::Uuid16(UUID_SERVICE_PACS), true);
        self.pacs_sink_pac = server.add_characteristic(
            AttUuid::Uuid16(UUID_CHR_SINK_PAC),
            ATT_PROPERTY_READ | ATT_PROPERTY_NOTIFY,
            ATT_SECURITY_ENCRYPTED,
            ATT_SECURITY_ENCRYPTED,
        );
        self.pacs_sink_locations = server.add_characteristic(
            AttUuid::Uuid16(UUID_CHR_SINK_AUDIO_LOCATIONS),
            ATT_PROPERTY_READ | ATT_PROPERTY_NOTIFY,
            ATT_SECURITY_ENCRYPTED,
            ATT_SECURITY_ENCRYPTED,
        );
        self.pacs_available = server.add_characteristic(
            AttUuid::Uuid16(UUID_CHR_AVAILABLE_AUDIO_CONTEXTS),
            ATT_PROPERTY_READ | ATT_PROPERTY_NOTIFY,
            ATT_SECURITY_ENCRYPTED,
            ATT_SECURITY_ENCRYPTED,
        );
        self.pacs_supported = server.add_characteristic(
            AttUuid::Uuid16(UUID_CHR_SUPPORTED_AUDIO_CONTEXTS),
            ATT_PROPERTY_READ,
            ATT_SECURITY_ENCRYPTED,
            ATT_SECURITY_ENCRYPTED,
        );
        server.end_service();
        // ASCS: two Sink ASEs and the ASE Control Point
        server.begin_service(AttUuid::Uuid16(UUID_SERVICE_ASCS), true);
        for h in &mut self.ase_handles {
            *h = server.add_characteristic(
                AttUuid::Uuid16(UUID_CHR_SINK_ASE),
                ATT_PROPERTY_READ | ATT_PROPERTY_NOTIFY,
                ATT_SECURITY_ENCRYPTED,
                ATT_SECURITY_ENCRYPTED,
            );
        }
        self.ase_cp = server.add_characteristic(
            AttUuid::Uuid16(UUID_CHR_ASE_CONTROL_POINT),
            ATT_PROPERTY_WRITE | ATT_PROPERTY_WRITE_WITHOUT_RESPONSE | ATT_PROPERTY_NOTIFY,
            ATT_SECURITY_ENCRYPTED,
            ATT_SECURITY_ENCRYPTED,
        );
        server.end_service();
    }

    fn on_sink_enable(&mut self, ctx: &mut LeCtx<'_>) {
        self.reset();
        self.enabled = true;
        let ok = start_sink_advertising(ctx);
        if let Some(shared) = Self::shared(ctx) {
            shared.update(|s| s.visible = ok);
        }
    }

    fn on_sink_disable(&mut self, ctx: &mut LeCtx<'_>) {
        if self.enabled {
            ctx.stack().sink_advertise_stop();
        }
        for idx in 0..2 {
            self.stop_cis(ctx, idx);
        }
        if let Some(acl) = self.link.take() {
            ctx.stack().disconnect(acl);
        }
        self.reset();
        self.link = None;
        self.dev = None;
        self.enabled = false;
    }

    fn on_stack_deinit(&mut self) {
        self.enabled = false;
        self.link = None;
        self.dev = None;
        self.reset();
    }

    fn on_sink_connected(&mut self, ctx: &mut LeCtx<'_>, dev: LeDeviceId) {
        self.reset();
        self.dev = Some(dev);
        self.link = ctx.device(dev).map(|d| d.acl);
        tracing::info!("LE Audio sink: source connected (device {})", dev.0);
    }

    fn on_sink_disconnected(&mut self, ctx: &mut LeCtx<'_>, dev: LeDeviceId) {
        if self.dev != Some(dev) {
            return;
        }
        let had_config = Self::shared(ctx).is_some_and(|s| s.state().config.is_some());
        for idx in 0..2 {
            self.pending_cis[idx] = None;
            if let Some(cis) = self.ases[idx].cis_handle.take() {
                ctx.core.sink_detach_cis(cis);
            }
        }
        self.reset();
        self.link = None;
        self.dev = None;
        if let Some(shared) = Self::shared(ctx) {
            shared.update(|s| {
                s.streaming = false;
                s.config = None;
            });
        }
        if had_config {
            ctx.core.sink_send(LeSinkEvent::Stopped);
        }
        tracing::info!("LE Audio sink: source disconnected");
        // Extended advertising does not restart by itself after a connection
        if self.enabled {
            let ok = start_sink_advertising(ctx);
            if let Some(shared) = Self::shared(ctx) {
                shared.update(|s| s.visible = ok);
            }
        }
    }

    fn on_sink_device_changed(&mut self, _ctx: &mut LeCtx<'_>, from: LeDeviceId, to: LeDeviceId) {
        if self.dev == Some(from) {
            self.dev = Some(to);
        }
    }

    fn on_cis_request(&mut self, ctx: &mut LeCtx<'_>, packet: &[u8]) {
        let Some(req) = events::le_cis_request(packet) else { return };
        let allowed = self.enabled
            && ctx.device_by_handle(req.acl_handle).is_some_and(|d| d.sink && d.encrypted)
            && self.client.is_none_or(|c| c == req.acl_handle);
        let idx = if allowed {
            self.ases.iter().enumerate().find_map(|(i, a)| {
                (a.state == AseState::Enabling
                    && a.cig_id == req.cig_id
                    && a.cis_id == req.cis_id
                    && a.cis_handle.is_none()
                    && self.pending_cis[i].is_none())
                .then_some(i)
            })
        } else {
            None
        };
        let Some(idx) = idx else {
            tracing::warn!(
                "LE Audio sink: CIS request 0x{:04X} (CIG {}, CIS {}) refused: no matching ASE in Enabling",
                req.cis_handle,
                req.cig_id,
                req.cis_id
            );
            ctx.stack().cis_reject(req.cis_handle);
            return;
        };
        let status = ctx.stack().cis_accept(req.cis_handle);
        if status == ERROR_CODE_SUCCESS {
            self.pending_cis[idx] = Some(req.cis_handle);
            tracing::info!(
                "LE Audio sink: accepting CIS 0x{:04X} for ASE {} (CIG {}, CIS {})",
                req.cis_handle,
                self.ases[idx].id,
                req.cig_id,
                req.cis_id
            );
        } else {
            tracing::warn!("LE Audio sink: CIS accept 0x{:04X} failed (0x{status:02X})", req.cis_handle);
            ctx.stack().cis_reject(req.cis_handle);
        }
    }

    fn on_cis_created(&mut self, ctx: &mut LeCtx<'_>, packet: &[u8]) {
        let Some(ev) = events::cis_created(packet) else { return };
        let sink_link = ctx.device_by_handle(ev.acl_handle).is_some_and(|d| d.sink);
        if !self.enabled || !sink_link {
            return;
        }
        if ev.status != ERROR_CODE_SUCCESS {
            tracing::warn!("LE Audio sink: CIS 0x{:04X} was not established (0x{:02X})", ev.cis_handle, ev.status);
            for p in self.pending_cis.iter_mut() {
                if *p == Some(ev.cis_handle) {
                    *p = None;
                }
            }
            return;
        }
        let idx = self.pending_cis.iter().position(|&p| p == Some(ev.cis_handle)).or_else(|| {
            self.ases
                .iter()
                .position(|a| a.state == AseState::Enabling && a.cig_id == ev.cig_id && a.cis_id == ev.cis_id)
        });
        let Some(idx) = idx else {
            tracing::debug!("LE Audio sink: CIS 0x{:04X} established for no pending ASE", ev.cis_handle);
            let cis = ev.cis_handle;
            ctx.core.sink_close_cis(cis);
            ctx.run_after(0, Box::new(move |ctx| disconnect_cis(ctx, cis, DISCONNECT_TRIES)));
            return;
        };
        self.pending_cis[idx] = None;
        self.ases[idx].cis_handle = Some(ev.cis_handle);
        ctx.core.sink_attach_cis(ev.cis_handle, idx as u8);
        if self.ases[idx].state == AseState::Enabling {
            self.ases[idx].state = AseState::Streaming;
        }
        tracing::info!(
            "LE Audio sink: CIS 0x{:04X} established, ASE {} {}",
            ev.cis_handle,
            self.ases[idx].id,
            self.ases[idx].state.name()
        );
        if let Some(con) = self.client {
            self.notify_ase(ctx, con, idx);
        }
        self.update_streaming(ctx);
    }

    fn on_cis_down(&mut self, ctx: &mut LeCtx<'_>, cis: u16) {
        if !self.enabled {
            return;
        }
        if let Some(idx) = self.ases.iter().position(|a| a.closing_cis == Some(cis)) {
            // Disconnected by a Disable or Release
            self.ases[idx].closing_cis = None;
            if self.ases[idx].released()
                && let Some(con) = self.client
            {
                self.notify_ase(ctx, con, idx);
            }
            return;
        }
        let Some(idx) = self.ases.iter().position(|a| a.cis_handle == Some(cis)) else { return };
        tracing::info!("LE Audio sink: CIS 0x{cis:04X} down (ASE {})", self.ases[idx].id);
        self.ases[idx].cis_handle = None;
        self.pending_cis[idx] = None;
        if matches!(self.ases[idx].state, AseState::Enabling | AseState::Streaming) {
            self.ases[idx].state = AseState::QosConfigured;
        }
        if let Some(con) = self.client {
            self.notify_ase(ctx, con, idx);
        }
        self.active_changed(ctx);
        self.update_streaming(ctx);
    }

    fn on_att_read(&mut self, _ctx: &mut LeCtx<'_>, read: &super::super::gatt_server::AttRead) -> Result<Vec<u8>, u8> {
        if !self.enabled {
            return Err(ATT_ERROR_READ_NOT_PERMITTED);
        }
        let h = read.handle;
        if h == self.pacs_sink_pac {
            return Ok(sink_pac_value());
        }
        if h == self.pacs_sink_locations {
            return Ok((LOCATION_FRONT_LEFT | LOCATION_FRONT_RIGHT).to_le_bytes().to_vec());
        }
        if h == self.pacs_available || h == self.pacs_supported {
            let mut v = Vec::with_capacity(4);
            v.extend_from_slice(&SUPPORTED_CONTEXTS.to_le_bytes());
            v.extend_from_slice(&0u16.to_le_bytes());
            return Ok(v);
        }
        if let Some(idx) = self.ase_handles.iter().position(|&x| x == h) {
            return Ok(self.ase_value(idx));
        }
        Err(ATT_ERROR_READ_NOT_PERMITTED)
    }

    fn on_att_write(&mut self, ctx: &mut LeCtx<'_>, write: &super::super::gatt_server::AttWrite<'_>) -> Result<(), u8> {
        if write.handle != self.ase_cp || !self.enabled {
            return Err(ATT_ERROR_WRITE_NOT_PERMITTED);
        }
        let con = write.con;
        let Some(device) = ctx.device_by_handle(con).filter(|d| d.sink) else {
            return Err(ATT_ERROR_WRITE_NOT_PERMITTED);
        };
        if !device.encrypted {
            return Err(btstack_sys::consts::ATT_ERROR_INSUFFICIENT_ENCRYPTION);
        }
        let op = match parse_cp_operation(write.value) {
            Ok(op) => op,
            Err(code) => {
                let opcode = write.value.first().copied().unwrap_or(0);
                let pdu = cp_refusal(opcode, code, ASE_REASON_NONE);
                tracing::debug!("LE Audio sink: ASE Control Point refused as a whole (0x{code:02X})");
                ctx.gatt_server().notify(con, self.ase_cp, &pdu);
                return Ok(());
            }
        };
        let opcode = op.opcode();
        let mut entries = Vec::new();
        let mut changed: Vec<usize> = Vec::new();
        let mut stop_after = false;
        let ok = |entries: &mut Vec<CpResponseEntry>, id: u8| {
            entries.push(CpResponseEntry { ase_id: id, code: ASE_RESP_SUCCESS, reason: ASE_REASON_NONE });
        };
        let err = |entries: &mut Vec<CpResponseEntry>, id: u8, (code, reason): (u8, u8)| {
            entries.push(CpResponseEntry { ase_id: id, code, reason });
        };
        match op {
            CpOperation::ConfigCodec(list) => {
                for cc in list {
                    let Some(idx) = self.index(cc.ase_id) else {
                        err(&mut entries, cc.ase_id, (ASE_RESP_INVALID_ASE_ID, ASE_REASON_NONE));
                        continue;
                    };
                    match self.ases[idx].configure_codec(&cc) {
                        Ok(()) => {
                            ok(&mut entries, cc.ase_id);
                            changed.push(idx);
                        }
                        Err(e) => err(&mut entries, cc.ase_id, e),
                    }
                }
            }
            CpOperation::ConfigQos(list) => {
                for q in list {
                    let Some(idx) = self.index(q.ase_id) else {
                        err(&mut entries, q.ase_id, (ASE_RESP_INVALID_ASE_ID, ASE_REASON_NONE));
                        continue;
                    };
                    if self.qos_conflict(idx, &q) {
                        err(
                            &mut entries,
                            q.ase_id,
                            (ASE_RESP_INVALID_CONFIG_PARAMETER, ASE_REASON_INVALID_ASE_CIS_MAPPING),
                        );
                        continue;
                    }
                    match self.ases[idx].configure_qos(&q) {
                        Ok(()) => {
                            ok(&mut entries, q.ase_id);
                            changed.push(idx);
                        }
                        Err(e) => err(&mut entries, q.ase_id, e),
                    }
                }
            }
            CpOperation::Enable(list) => {
                let mut any = false;
                for (id, meta) in list {
                    let Some(idx) = self.index(id) else {
                        err(&mut entries, id, (ASE_RESP_INVALID_ASE_ID, ASE_REASON_NONE));
                        continue;
                    };
                    let conflict = self.ases.iter().enumerate().any(|(i, a)| {
                        i != idx
                            && a.active()
                            && (a.sample_rate != self.ases[idx].sample_rate || a.frame_us != self.ases[idx].frame_us)
                    });
                    if conflict {
                        err(
                            &mut entries,
                            id,
                            (ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_CODEC_SPECIFIC_CONFIGURATION),
                        );
                        continue;
                    }
                    match self.ases[idx].enable(&meta) {
                        Ok(()) => {
                            ok(&mut entries, id);
                            changed.push(idx);
                            any = true;
                        }
                        Err(e) => err(&mut entries, id, e),
                    }
                }
                if any {
                    if self.client.is_none() {
                        self.client = Some(con);
                    }
                    self.emit_config(ctx);
                }
            }
            CpOperation::UpdateMetadata(list) => {
                for (id, meta) in list {
                    let Some(idx) = self.index(id) else {
                        err(&mut entries, id, (ASE_RESP_INVALID_ASE_ID, ASE_REASON_NONE));
                        continue;
                    };
                    match self.ases[idx].update_metadata(&meta) {
                        Ok(()) => {
                            ok(&mut entries, id);
                            changed.push(idx);
                        }
                        Err(e) => err(&mut entries, id, e),
                    }
                }
            }
            CpOperation::Disable(ids) => {
                for id in ids {
                    let Some(idx) = self.index(id) else {
                        err(&mut entries, id, (ASE_RESP_INVALID_ASE_ID, ASE_REASON_NONE));
                        continue;
                    };
                    if !matches!(self.ases[idx].state, AseState::Enabling | AseState::Streaming) {
                        err(&mut entries, id, (ASE_RESP_INVALID_ASE_STATE, ASE_REASON_NONE));
                        continue;
                    }
                    self.stop_cis(ctx, idx);
                    self.ases[idx].state = AseState::QosConfigured;
                    ok(&mut entries, id);
                    changed.push(idx);
                    stop_after = true;
                }
            }
            CpOperation::Release(ids) => {
                for id in ids {
                    let Some(idx) = self.index(id) else {
                        err(&mut entries, id, (ASE_RESP_INVALID_ASE_ID, ASE_REASON_NONE));
                        continue;
                    };
                    if let Err(e) = self.ases[idx].release() {
                        err(&mut entries, id, e);
                        continue;
                    }
                    self.stop_cis(ctx, idx);
                    ok(&mut entries, id);
                    changed.push(idx);
                    stop_after = true;
                }
            }
            CpOperation::ReceiverStartReady(ids) | CpOperation::ReceiverStopReady(ids) => {
                // The server is the sink; these apply to Source ASEs only
                for id in ids {
                    if self.index(id).is_none() {
                        err(&mut entries, id, (ASE_RESP_INVALID_ASE_ID, ASE_REASON_NONE));
                    } else {
                        err(&mut entries, id, (ASE_RESP_INVALID_ASE_STATE, ASE_REASON_NONE));
                    }
                }
            }
        }
        tracing::debug!(
            "LE Audio sink: ASE Control Point 0x{opcode:02X}: {:?}",
            entries.iter().map(|e| (e.ase_id, e.code, e.reason)).collect::<Vec<_>>()
        );
        let pdu = cp_response_bytes(opcode, &entries);
        ctx.gatt_server().notify(con, self.ase_cp, &pdu);
        changed.sort_unstable();
        changed.dedup();
        for idx in changed {
            self.notify_ase(ctx, con, idx);
            // Released without a CIS: Idle follows Releasing at once
            if self.ases[idx].released() {
                self.notify_ase(ctx, con, idx);
            }
        }
        if stop_after {
            self.active_changed(ctx);
        }
        self.update_streaming(ctx);
        Ok(())
    }
}

pub fn create(_setup: &mut LeModuleSetup) -> LeModuleEntry {
    LeModuleEntry { module: Box::new(BapSinkModule::new()), hooks: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cc(config: Vec<u8>) -> ConfigCodec {
        ConfigCodec {
            ase_id: 1,
            target_latency: 3,
            target_phy: PHY_2M,
            codec_id: [CODING_FORMAT_LC3, 0, 0, 0, 0],
            config,
        }
    }

    fn lc3_config(rate_code: u8, fd: u8, alloc: Option<u32>, octets: u16) -> Vec<u8> {
        let mut v = Vec::new();
        ltv::put(&mut v, CFG_SAMPLING_FREQUENCY, &[rate_code]);
        ltv::put(&mut v, CFG_FRAME_DURATION, &[fd]);
        if let Some(a) = alloc {
            ltv::put(&mut v, CFG_CHANNEL_ALLOCATION, &a.to_le_bytes());
        }
        ltv::put(&mut v, CFG_OCTETS_PER_FRAME, &octets.to_le_bytes());
        ltv::put(&mut v, CFG_FRAME_BLOCKS_PER_SDU, &[1]);
        v
    }

    #[test]
    fn codec_configuration_parses_stereo_and_mono() {
        let mut a = SinkAse::new(1);
        let cfg = lc3_config(0x08, 0x01, Some(0x03), 100);
        a.configure_codec(&cc(cfg.clone())).unwrap();
        assert_eq!(a.state, AseState::CodecConfigured);
        assert_eq!((a.sample_rate, a.frame_us, a.channels, a.allocation, a.octets), (48000, 10000, 2, 3, 100));
        assert_eq!(a.config, cfg);

        let mut m = SinkAse::new(1);
        m.configure_codec(&cc(lc3_config(0x06, 0x00, None, 60))).unwrap();
        assert_eq!((m.sample_rate, m.frame_us, m.channels, m.allocation, m.octets), (32000, 7500, 1, 0, 60));
    }

    #[test]
    fn bad_codec_configurations_are_refused() {
        let mut a = SinkAse::new(1);
        // Not LC3
        let mut c = cc(lc3_config(0x08, 0x01, Some(3), 100));
        c.codec_id = [0xFF, 0, 0, 0, 0];
        assert_eq!(a.configure_codec(&c), Err((ASE_RESP_UNSUPPORTED_AUDIO_CAPABILITIES, ASE_REASON_CODEC_ID)));
        // 44.1 kHz is not in the PAC
        assert_eq!(
            a.configure_codec(&cc(lc3_config(0x07, 0x01, Some(3), 100))),
            Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_CODEC_SPECIFIC_CONFIGURATION))
        );
        // Octets outside the PAC range
        assert_eq!(
            a.configure_codec(&cc(lc3_config(0x08, 0x01, Some(3), 200))),
            Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_CODEC_SPECIFIC_CONFIGURATION))
        );
        // Three channels
        assert_eq!(
            a.configure_codec(&cc(lc3_config(0x08, 0x01, Some(0x07), 100))),
            Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_CODEC_SPECIFIC_CONFIGURATION))
        );
        assert_eq!(a.state, AseState::Idle);
    }

    #[test]
    fn qos_and_enable_move_through_the_states() {
        let mut a = SinkAse::new(1);
        a.configure_codec(&cc(lc3_config(0x08, 0x01, Some(3), 100))).unwrap();
        let q = ConfigQos {
            ase_id: 1,
            cig_id: 1,
            cis_id: 0,
            sdu_interval_us: 10000,
            framing: 0,
            phy: PHY_2M,
            max_sdu: 200,
            rtn: 2,
            max_transport_latency_ms: 20,
            presentation_delay_us: 40000,
        };
        a.configure_qos(&q).unwrap();
        assert_eq!(a.state, AseState::QosConfigured);
        let mut meta = Vec::new();
        ltv::put(&mut meta, META_STREAMING_CONTEXTS, &CONTEXT_MEDIA.to_le_bytes());
        ltv::put(&mut meta, 0x05, &[1]);
        a.enable(&meta).unwrap();
        assert_eq!(a.state, AseState::Enabling);
        // Another QoS with a different SDU interval is refused
        let mut b = SinkAse::new(2);
        b.configure_codec(&cc(lc3_config(0x08, 0x01, Some(3), 100))).unwrap();
        let mut bad = q.clone();
        bad.sdu_interval_us = 7500;
        assert_eq!(b.configure_qos(&bad), Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_SDU_INTERVAL)));
        let mut bad = q.clone();
        bad.max_sdu = 100;
        assert_eq!(b.configure_qos(&bad), Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_MAX_SDU_SIZE)));
        let mut bad = q.clone();
        bad.phy = 0x04;
        assert_eq!(b.configure_qos(&bad), Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_PHY)));
        let mut one_m = q;
        one_m.phy = PHY_1M;
        assert_eq!(b.configure_qos(&one_m), Ok(()));
        // Metadata without Streaming Audio Contexts is refused
        assert_eq!(a.update_metadata(&[0x03, 0x05, 0x01, 0x02]), Ok(()));
        assert_eq!(
            validate_metadata(&[0x03, 0x05, 0x01, 0x02], true),
            Err((ASE_RESP_UNSUPPORTED_METADATA, ASE_REASON_NONE))
        );
        assert_eq!(validate_metadata(&[0x03, 0x05, 0x01, 0x02], false), Ok(()));
        let mut meta = Vec::new();
        ltv::put(&mut meta, META_STREAMING_CONTEXTS, &0x0100u16.to_le_bytes());
        assert_eq!(validate_metadata(&meta, true), Err((ASE_RESP_UNSUPPORTED_METADATA, ASE_REASON_NONE)));
    }

    #[test]
    fn ase_values_carry_the_state_parameters() {
        let mut m = BapSinkModule::new();
        assert_eq!(m.ase_value(0), [1, 0]);
        let cfg = lc3_config(0x08, 0x01, Some(3), 100);
        m.ases[0].configure_codec(&cc(cfg.clone())).unwrap();
        let v = m.ase_value(0);
        assert_eq!(&v[..2], [1, 1]);
        assert_eq!(&v[19..24], &[CODING_FORMAT_LC3, 0, 0, 0, 0]);
        assert_eq!(&v[25..], cfg.as_slice());
        let q = ConfigQos {
            ase_id: 1,
            cig_id: 1,
            cis_id: 2,
            sdu_interval_us: 10000,
            framing: 0,
            phy: PHY_2M,
            max_sdu: 200,
            rtn: 2,
            max_transport_latency_ms: 20,
            presentation_delay_us: 40000,
        };
        m.ases[0].configure_qos(&q).unwrap();
        let v = m.ase_value(0);
        assert_eq!(v[..2], [1, 2]);
        assert_eq!(v[2..4], [1, 2]);
        let mut meta = Vec::new();
        ltv::put(&mut meta, META_STREAMING_CONTEXTS, &CONTEXT_MEDIA.to_le_bytes());
        m.ases[0].enable(&meta).unwrap();
        let v = m.ase_value(0);
        assert_eq!(v[..2], [1, 3]);
        assert_eq!(v[4], meta.len() as u8);
        assert_eq!(&v[5..], meta.as_slice());
    }

    #[test]
    fn advertising_data_fits_legacy_packets() {
        let adv = sink_adv_data();
        let scan = sink_scan_response();
        assert!(adv.len() <= 31, "{}", adv.len());
        assert!(scan.len() <= 31);
        // ASCS service data: UUID 0x184E, targeted announcement, contexts, 0, 0
        let at = adv.windows(2).position(|w| w == [0x4E, 0x18]).unwrap();
        assert_eq!(adv[at - 2], 9);
        assert_eq!(adv[at - 1], AD_SERVICE_DATA_UUID16);
        assert_eq!(adv[at + 2], 1);
        assert_eq!(u16::from_le_bytes([adv[at + 3], adv[at + 4]]), SUPPORTED_CONTEXTS);
        // Appearance 0x0940 (Wearable Audio Device) is in the advertising data
        let ap = adv.windows(3).position(|w| w[0] == 3 && w[1] == AD_APPEARANCE).unwrap();
        assert_eq!(u16::from_le_bytes([adv[ap + 2], adv[ap + 3]]), 0x0940);
        // The scan response carries the complete name and LE Audio UUIDs
        let name = SINK_NAME.as_bytes();
        assert_eq!(scan[0], 1 + name.len() as u8);
        assert_eq!(&scan[2..2 + name.len()], name);
        assert_eq!(scan[1], AD_NAME_COMPLETE);
        let at = 2 + name.len();
        assert_eq!(&scan[at..], [7, AD_UUID16_COMPLETE, 0x4E, 0x18, 0x50, 0x18, 0x53, 0x18]);
    }

    #[test]
    fn split_one_channel_ases_build_a_two_stream_config() {
        let mut m = BapSinkModule::new();
        // Left on ASE 1, right on ASE 2: one channel each, same rate / timing
        m.ases[0].configure_codec(&cc(lc3_config(0x08, 0x01, Some(LOCATION_FRONT_LEFT), 100))).unwrap();
        let mut right = cc(lc3_config(0x08, 0x01, Some(LOCATION_FRONT_RIGHT), 100));
        right.ase_id = 2;
        m.ases[1].configure_codec(&right).unwrap();
        let qos = |id, cis_id| ConfigQos {
            ase_id: id,
            cig_id: 1,
            cis_id,
            sdu_interval_us: 10000,
            framing: 0,
            phy: PHY_2M,
            max_sdu: 100,
            rtn: 2,
            max_transport_latency_ms: 40,
            presentation_delay_us: 40000,
        };
        assert!(!m.qos_conflict(0, &qos(1, 0)));
        m.ases[0].configure_qos(&qos(1, 0)).unwrap();
        // The same CIG / CIS ID on the other ASE is a conflict
        assert!(m.qos_conflict(1, &qos(2, 0)));
        m.ases[1].configure_qos(&qos(2, 1)).unwrap();
        let mut meta = Vec::new();
        ltv::put(&mut meta, META_STREAMING_CONTEXTS, &CONTEXT_MEDIA.to_le_bytes());
        m.ases[0].enable(&meta).unwrap();
        m.ases[1].enable(&meta).unwrap();
        let both = m.sink_config().expect("both ASEs active");
        let cfg = both.clone();
        assert_eq!((cfg.sample_rate, cfg.frame_us), (48000, 10000));
        assert_eq!(
            cfg.streams,
            [
                LeSinkStream { channels: 1, allocation: LOCATION_FRONT_LEFT, octets: 100 },
                LeSinkStream { channels: 1, allocation: LOCATION_FRONT_RIGHT, octets: 100 },
            ]
        );
        // The right one stops: the left one's configuration is another one
        // (the decoder gets it and plays left alone), at the same place
        m.ases[1].state = AseState::QosConfigured;
        let left = m.sink_config().expect("the left ASE is active");
        assert_ne!(left, both);
        assert_eq!(left.streams[0], both.streams[0]);
        assert_eq!(left.streams[1].channels, 0);
        m.ases[0].state = AseState::QosConfigured;
        assert_eq!(m.sink_config(), None);
    }

    #[test]
    fn a_released_ase_is_idle_once_its_cis_is_down() {
        let mut a = SinkAse::new(2);
        assert_eq!(a.release(), Err((ASE_RESP_INVALID_ASE_STATE, ASE_REASON_NONE)));
        a.configure_codec(&cc(lc3_config(0x08, 0x01, Some(3), 100))).unwrap();
        a.closing_cis = Some(0x60);
        a.release().unwrap();
        assert_eq!(a.state, AseState::Releasing);
        assert!(!a.active());
        // Neither released twice nor configured meanwhile
        assert!(a.release().is_err());
        assert!(a.configure_codec(&cc(lc3_config(0x08, 0x01, Some(3), 100))).is_err());
        assert!(!a.released());
        assert_eq!(a.state, AseState::Releasing);
        a.closing_cis = None;
        assert!(a.released());
        assert_eq!((a.id, a.state, a.configured()), (2, AseState::Idle, false));
        assert!(!a.released());
    }
}
