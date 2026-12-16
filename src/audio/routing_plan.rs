//! Pure control-rate capture admission, deduplication, dual-output listening routing,
//! and secondary render-target resolution extracted from the WASAPI worker.

use std::collections::HashSet;

use crate::domain::models::{
    AudioSource, AuditionTarget, BananaBus, DualOutputMode, MasterBusState, MixId, MixKind,
    MixerState,
};

use super::app_discovery;

/// Where a secondary render stream takes its samples from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputSource {
    Bus(BananaBus),
    Mix(MixId),
}

/// Resolved signal feed for the secondary physical output (`A2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SecondaryA2Source {
    /// Voicemeeter mode (`dual_output_mirror_audition == false`): independent per-channel A2 mix.
    IndependentA2,
    /// Dual physical output mirroring: plays the active auditioned mix (`My Mix`, `Stream`, or `Both`).
    Audition,
    /// Dual physical output set to `Primary` only: keeps A2 silently clocked for instant switching.
    Silent,
}

/// What audio `primary` (`A1` / `My Mix`) renders on each block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrimaryFeed {
    /// Play the active audition mix (`engine.audition_into`).
    Audition,
    /// Play `A1` (`My Mix`) directly while physical `B1` (`Stream`) plays its own mix simultaneously.
    OwnMonitor,
    /// Silence `A1` because another physical output currently owns monitoring.
    Silent,
}

/// Resolved feed for any secondary render output slot on each render block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SecondaryFeed {
    /// Play this slot's own bus or custom mix.
    OwnSource,
    /// Mirror the active audition mix (Dual Output A2 mirroring).
    Audition,
    /// Mirror `A1` (`My Mix`) while physical `B1` plays `Stream` simultaneously.
    Monitor,
    /// Silence this physical output because another mix is currently being listened to.
    Silent,
}

/// Classifies whether a secondary output slot feeds a virtual sink (OBS/Discord/VB-Cable/Voicemeeter)
/// rather than physical speakers/headphones.
pub(crate) fn is_virtual_output_source(
    source: OutputSource,
    state: &MixerState,
    device_is_virtual: bool,
) -> bool {
    match source {
        OutputSource::Bus(BananaBus::B2) => true,
        OutputSource::Bus(_) => device_is_virtual,
        OutputSource::Mix(id) => {
            device_is_virtual
                || state
                    .custom_mixes
                    .iter()
                    .any(|m| m.id == id && m.kind == MixKind::Virtual)
        }
    }
}

/// Pure routing decision for primary (`A1`, Headset/IEM) and secondary (`A2`, Speakers) outputs.
pub(crate) fn resolve_dual_output_routing(
    master: &MasterBusState,
    primary_id: &str,
) -> (bool, SecondaryA2Source) {
    if !master.dual_output_mirror_audition {
        return (true, SecondaryA2Source::IndependentA2);
    }
    let has_distinct_a2 = master
        .a2
        .output_device_id
        .as_deref()
        .is_some_and(|id| !id.is_empty() && id != primary_id);
    if !has_distinct_a2 {
        return (true, SecondaryA2Source::IndependentA2);
    }
    match master.dual_output_mode {
        DualOutputMode::Primary => (true, SecondaryA2Source::Silent),
        DualOutputMode::Secondary => (false, SecondaryA2Source::Audition),
        DualOutputMode::Both => (true, SecondaryA2Source::Audition),
    }
}

/// Pure per-block listening router across `primary` (A1) and all secondary outputs.
pub(crate) fn resolve_listening_routing_into(
    state: &MixerState,
    primary_id: &str,
    slots: &[(OutputSource, bool)],
    out_feeds: &mut [SecondaryFeed],
) -> PrimaryFeed {
    let n = slots.len().min(out_feeds.len());
    if !state.master.dual_output_mirror_audition {
        out_feeds[..n].fill(SecondaryFeed::OwnSource);
        return PrimaryFeed::OwnMonitor;
    }

    let target = state.master.effective_audition_target(&state.custom_mixes);
    let dedicated_physical_source = match target {
        AuditionTarget::Stream => {
            let src = OutputSource::Bus(BananaBus::B1);
            slots[..n]
                .iter()
                .any(|&(s, is_virt)| s == src && !is_virt)
                .then_some(src)
        }
        AuditionTarget::Custom { id } => {
            let src = OutputSource::Mix(id);
            slots[..n]
                .iter()
                .any(|&(s, is_virt)| s == src && !is_virt)
                .then_some(src)
        }
        AuditionTarget::Monitor | AuditionTarget::Both => None,
    };

    if let Some(active_src) = dedicated_physical_source {
        for (dst, &(src, is_virt)) in out_feeds[..n].iter_mut().zip(&slots[..n]) {
            *dst = if is_virt || src == active_src {
                SecondaryFeed::OwnSource
            } else {
                SecondaryFeed::Silent
            };
        }
        return PrimaryFeed::Silent;
    }

    let (primary_audible, a2_source) = resolve_dual_output_routing(&state.master, primary_id);
    let both_split_physical_b1 = target == AuditionTarget::Both
        && slots[..n]
            .iter()
            .any(|&(s, is_virt)| s == OutputSource::Bus(BananaBus::B1) && !is_virt);

    if both_split_physical_b1 {
        for (dst, &(src, is_virt)) in out_feeds[..n].iter_mut().zip(&slots[..n]) {
            *dst = if is_virt || src == OutputSource::Bus(BananaBus::B1) {
                SecondaryFeed::OwnSource
            } else if src == OutputSource::Bus(BananaBus::A2) {
                match a2_source {
                    SecondaryA2Source::IndependentA2 => SecondaryFeed::OwnSource,
                    SecondaryA2Source::Audition => SecondaryFeed::Monitor,
                    SecondaryA2Source::Silent => SecondaryFeed::Silent,
                }
            } else {
                SecondaryFeed::Silent
            };
        }
        return if primary_audible {
            PrimaryFeed::OwnMonitor
        } else {
            PrimaryFeed::Silent
        };
    }

    for (dst, &(src, is_virt)) in out_feeds[..n].iter_mut().zip(&slots[..n]) {
        *dst = if is_virt {
            SecondaryFeed::OwnSource
        } else if src == OutputSource::Bus(BananaBus::A2) {
            match a2_source {
                SecondaryA2Source::IndependentA2 => SecondaryFeed::OwnSource,
                SecondaryA2Source::Audition => SecondaryFeed::Audition,
                SecondaryA2Source::Silent => SecondaryFeed::Silent,
            }
        } else {
            SecondaryFeed::Silent
        };
    }
    if primary_audible {
        PrimaryFeed::Audition
    } else {
        PrimaryFeed::Silent
    }
}

#[cfg(test)]
pub(crate) fn resolve_listening_routing(
    state: &MixerState,
    primary_id: &str,
    slots: &[(OutputSource, bool)],
) -> (PrimaryFeed, Vec<SecondaryFeed>) {
    let mut feeds = vec![SecondaryFeed::Silent; slots.len()];
    let primary = resolve_listening_routing_into(state, primary_id, slots, &mut feeds);
    (primary, feeds)
}

/// Secondary render endpoints: A2/A3/B1/B2 and custom mixes with an assigned
/// device, skipping the primary (A1) endpoint and deduplicating by device id.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn secondary_targets(
    state: &MixerState,
    primary_id: &str,
) -> Vec<(OutputSource, String)> {
    let mut candidates: Vec<(OutputSource, Option<&str>)> =
        Vec::with_capacity(5 + state.custom_mixes.len());
    if state.master.dual_output_mirror_audition {
        match state.master.effective_audition_target(&state.custom_mixes) {
            AuditionTarget::Custom { id } => {
                if let Some(mix) = state.custom_mixes.iter().find(|m| m.id == id) {
                    candidates.push((OutputSource::Mix(id), mix.output_device_id.as_deref()));
                }
            }
            AuditionTarget::Stream | AuditionTarget::Both => {
                candidates.push((
                    OutputSource::Bus(BananaBus::B1),
                    state.master.stream.output_device_id.as_deref(),
                ));
            }
            AuditionTarget::Monitor => {}
        }
    }
    for bus in [BananaBus::A2, BananaBus::A3, BananaBus::B1, BananaBus::B2] {
        candidates.push((
            OutputSource::Bus(bus),
            state.master.bus(bus).output_device_id.as_deref(),
        ));
    }
    for mix in &state.custom_mixes {
        candidates.push((OutputSource::Mix(mix.id), mix.output_device_id.as_deref()));
    }
    let mut out: Vec<(OutputSource, String)> = Vec::new();
    for (source, id) in candidates {
        match id {
            Some(id) if !id.is_empty() && id != primary_id && !out.iter().any(|(_, d)| d == id) => {
                out.push((source, id.to_owned()));
            }
            _ => {}
        }
    }
    out
}

/// How `AudioSource::DefaultSystemLoopback` captures "System" audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SystemLoopbackStrategy {
    DefaultEndpointLoopback,
    ExcludeSelfProcessLoopback,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn collect_all_output_device_ids(
    state: &MixerState,
    primary_id: &str,
) -> HashSet<String> {
    let mut ids = HashSet::new();
    if !primary_id.is_empty() {
        ids.insert(primary_id.to_owned());
    }
    for bus in BananaBus::ALL {
        if let Some(id) = state
            .master
            .bus(bus)
            .output_device_id
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            ids.insert(id.to_owned());
        }
    }
    for mix in &state.custom_mixes {
        if let Some(id) = mix.output_device_id.as_deref().filter(|s| !s.is_empty()) {
            ids.insert(id.to_owned());
        }
    }
    ids
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn choose_system_loopback_strategy_for_outputs(
    default_render_id: Option<&str>,
    output_ids: &HashSet<String>,
) -> SystemLoopbackStrategy {
    match default_render_id.filter(|id| !id.is_empty()) {
        Some(id) if !output_ids.contains(id) => SystemLoopbackStrategy::DefaultEndpointLoopback,
        _ => SystemLoopbackStrategy::ExcludeSelfProcessLoopback,
    }
}

#[cfg(test)]
pub(crate) fn choose_system_loopback_strategy(
    default_render_id: Option<&str>,
    primary_id: &str,
) -> SystemLoopbackStrategy {
    let mut ids = HashSet::new();
    if !primary_id.is_empty() {
        ids.insert(primary_id.to_owned());
    }
    choose_system_loopback_strategy_for_outputs(default_render_id, &ids)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn rebind_on_outputs_change(source: &AudioSource, output_ids: &HashSet<String>) -> bool {
    match source {
        AudioSource::DefaultSystemLoopback => true,
        AudioSource::LoopbackDevice { device_id } => output_ids.contains(device_id),
        AudioSource::Application {
            isolated_device_id: Some(id),
            ..
        } => output_ids.contains(id),
        _ => false,
    }
}

#[cfg(test)]
pub(crate) fn rebind_on_primary_change(source: &AudioSource, primary_id: &str) -> bool {
    let mut ids = HashSet::new();
    if !primary_id.is_empty() {
        ids.insert(primary_id.to_owned());
    }
    rebind_on_outputs_change(source, &ids)
}

/// Control-rate capture admission result for one channel slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureDecision {
    Inactive,
    Allow,
    SuppressedDuplicate,
    RefusedOutputLoopback,
}

/// Tracks claimed capture targets across channel order so no two strips open duplicate
/// loopback or per-app streams and double-mix identical audio.
#[derive(Debug, Default)]
pub(crate) struct CaptureClaimSet {
    loopback_devices: HashSet<String>,
    system_loopback_claimed: bool,
    app_stems: HashSet<String>,
}

impl CaptureClaimSet {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn has_loopback_device(&self, device_id: &str) -> bool {
        self.loopback_devices.contains(device_id)
    }

    pub(crate) fn claim(
        &mut self,
        source: &AudioSource,
        default_render_id: Option<&str>,
        output_ids: &HashSet<String>,
    ) -> CaptureDecision {
        match source {
            AudioSource::None => CaptureDecision::Inactive,
            AudioSource::DefaultInput | AudioSource::InputDevice { .. } => CaptureDecision::Allow,
            AudioSource::LoopbackDevice { device_id } => {
                if device_id.is_empty() {
                    CaptureDecision::Inactive
                } else if output_ids.contains(device_id) {
                    CaptureDecision::RefusedOutputLoopback
                } else if self.loopback_devices.insert(device_id.clone()) {
                    CaptureDecision::Allow
                } else {
                    CaptureDecision::SuppressedDuplicate
                }
            }
            AudioSource::DefaultSystemLoopback => {
                if self.system_loopback_claimed {
                    return CaptureDecision::SuppressedDuplicate;
                }
                if choose_system_loopback_strategy_for_outputs(default_render_id, output_ids)
                    == SystemLoopbackStrategy::DefaultEndpointLoopback
                {
                    if let Some(def_id) = default_render_id.filter(|id| !id.is_empty()) {
                        if !self.loopback_devices.insert(def_id.to_owned()) {
                            return CaptureDecision::SuppressedDuplicate;
                        }
                    }
                }
                self.system_loopback_claimed = true;
                CaptureDecision::Allow
            }
            AudioSource::Application { process_name, .. } => {
                let stem = app_discovery::process_stem(process_name);
                if stem.is_empty() {
                    CaptureDecision::Inactive
                } else if self.app_stems.insert(stem) {
                    CaptureDecision::Allow
                } else {
                    CaptureDecision::SuppressedDuplicate
                }
            }
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn resolve_capture_plan_into<'a, I>(
    sources: I,
    default_render_id: Option<&str>,
    output_ids: &HashSet<String>,
    out: &mut [CaptureDecision],
) -> CaptureClaimSet
where
    I: IntoIterator<Item = &'a AudioSource>,
{
    let mut claims = CaptureClaimSet::default();
    for (src, dst) in sources.into_iter().zip(out.iter_mut()) {
        *dst = claims.claim(src, default_render_id, output_ids);
    }
    claims
}

#[cfg(test)]
pub(crate) fn resolve_capture_plan(
    sources: &[AudioSource],
    default_render_id: Option<&str>,
    output_ids: &HashSet<String>,
) -> Vec<CaptureDecision> {
    let mut decisions = vec![CaptureDecision::Inactive; sources.len()];
    let _ = resolve_capture_plan_into(
        sources.iter(),
        default_render_id,
        output_ids,
        &mut decisions,
    );
    decisions
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn slot_is_unresolved(
    has_stream: bool,
    source: &AudioSource,
    suppressed_duplicate: bool,
) -> bool {
    !has_stream && !suppressed_duplicate && *source != AudioSource::None
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn prefers_exclusive_isolation(source: OutputSource, state: &MixerState) -> bool {
    match source {
        OutputSource::Mix(id) => state
            .custom_mixes
            .iter()
            .any(|m| m.id == id && m.kind == MixKind::Virtual),
        OutputSource::Bus(BananaBus::B1 | BananaBus::B2) => true,
        OutputSource::Bus(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::{AuditionMode, CustomMixState, OutputBus};

    #[test]
    fn secondary_targets_skip_primary_unassigned_and_duplicates() {
        let mut state = MixerState::default_studio();
        state.master.a2.output_device_id = Some("phones".into());
        state.master.a3.output_device_id = Some("primary".into());
        state.master.b2.output_device_id = Some(String::new());
        let mix = |device: &str| CustomMixState {
            id: uuid::Uuid::new_v4(),
            name: "Mix".into(),
            kind: MixKind::Hardware,
            output_device_id: Some(device.into()),
            gain_db: 0.0,
            muted: false,
            color_accent: "#64748B".into(),
        };
        state.custom_mixes = vec![mix("phones"), mix("speakers")];
        let speakers = state.custom_mixes[1].id;
        assert_eq!(
            secondary_targets(&state, "primary"),
            [
                (OutputSource::Bus(BananaBus::A2), "phones".to_owned()),
                (OutputSource::Mix(speakers), "speakers".to_owned()),
            ]
        );
    }

    #[test]
    fn system_loopback_uses_endpoint_only_when_default_is_separated_from_primary() {
        use SystemLoopbackStrategy::*;
        assert_eq!(
            choose_system_loopback_strategy(Some("system-sink"), "headphones"),
            DefaultEndpointLoopback
        );
        assert_eq!(
            choose_system_loopback_strategy(Some("headphones"), "headphones"),
            ExcludeSelfProcessLoopback
        );
        assert_eq!(
            choose_system_loopback_strategy(None, "headphones"),
            ExcludeSelfProcessLoopback
        );
        assert_eq!(
            choose_system_loopback_strategy(Some(""), "headphones"),
            ExcludeSelfProcessLoopback
        );
    }

    #[test]
    fn primary_change_rebinds_system_and_loopbacks_of_new_primary_only() {
        let app = |isolated: Option<&str>| AudioSource::Application {
            process_name: "Discord.exe".into(),
            pid: None,
            isolated_device_id: isolated.map(str::to_owned),
            isolated_device_name: None,
        };
        let loopback = |id: &str| AudioSource::LoopbackDevice {
            device_id: id.into(),
        };
        assert!(rebind_on_primary_change(
            &AudioSource::DefaultSystemLoopback,
            "hp"
        ));
        assert!(rebind_on_primary_change(&loopback("hp"), "hp"));
        assert!(!rebind_on_primary_change(&loopback("speakers"), "hp"));
        assert!(rebind_on_primary_change(&app(Some("hp")), "hp"));
        assert!(!rebind_on_primary_change(&app(Some("discord-sink")), "hp"));
        assert!(!rebind_on_primary_change(&app(None), "hp"));
        assert!(!rebind_on_primary_change(&AudioSource::DefaultInput, "hp"));
        assert!(!rebind_on_primary_change(
            &AudioSource::InputDevice {
                device_id: "hp".into()
            },
            "hp"
        ));
    }

    #[test]
    fn dual_output_routing_switches_primary_secondary_both_and_voicemeeter() {
        let mut master = MasterBusState::default();
        master.a2.output_device_id = Some("speakers".into());
        master.dual_output_mirror_audition = true;

        master.dual_output_mode = DualOutputMode::Primary;
        assert_eq!(
            resolve_dual_output_routing(&master, "iem"),
            (true, SecondaryA2Source::Silent)
        );

        master.dual_output_mode = DualOutputMode::Secondary;
        assert_eq!(
            resolve_dual_output_routing(&master, "iem"),
            (false, SecondaryA2Source::Audition)
        );

        master.dual_output_mode = DualOutputMode::Both;
        assert_eq!(
            resolve_dual_output_routing(&master, "iem"),
            (true, SecondaryA2Source::Audition)
        );

        assert_eq!(
            resolve_dual_output_routing(&master, "speakers"),
            (true, SecondaryA2Source::IndependentA2)
        );
        master.a2.output_device_id = None;
        master.dual_output_mode = DualOutputMode::Secondary;
        assert_eq!(
            resolve_dual_output_routing(&master, "iem"),
            (true, SecondaryA2Source::IndependentA2)
        );

        master.a2.output_device_id = Some("speakers".into());
        master.dual_output_mirror_audition = false;
        master.dual_output_mode = DualOutputMode::Secondary;
        assert_eq!(
            resolve_dual_output_routing(&master, "iem"),
            (true, SecondaryA2Source::IndependentA2)
        );
    }

    #[test]
    fn listening_routing_follows_active_mix_and_silences_other_physical_outputs() {
        let mut state = MixerState::empty();
        state.master.dual_output_mirror_audition = true;
        state.master.dual_output_mode = DualOutputMode::Primary;
        state.master.monitor.output_device_id = Some("speakers".into());
        state.master.stream.output_device_id = Some("focusrite".into());

        let micfx_id = MixId::new_v4();
        let hp_id = MixId::new_v4();
        state.custom_mixes = vec![
            CustomMixState {
                id: micfx_id,
                name: "MicFX".into(),
                kind: MixKind::Virtual,
                output_device_id: Some("vbcable".into()),
                gain_db: 0.0,
                muted: false,
                color_accent: "#F97316".into(),
            },
            CustomMixState {
                id: hp_id,
                name: "Headphones".into(),
                kind: MixKind::Hardware,
                output_device_id: Some("usb-hp".into()),
                gain_db: 0.0,
                muted: false,
                color_accent: "#8B5CF6".into(),
            },
        ];

        let slots = [
            (OutputSource::Bus(BananaBus::B1), false),
            (OutputSource::Mix(micfx_id), true),
            (OutputSource::Mix(hp_id), false),
        ];

        state.master.audition_mode = AuditionMode::Monitor;
        state.master.monitor_output_mix = OutputBus::Monitor;
        state.master.audition_custom_mix_id = None;
        assert_eq!(
            resolve_listening_routing(&state, "speakers", &slots),
            (
                PrimaryFeed::Audition,
                vec![
                    SecondaryFeed::Silent,
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::Silent,
                ]
            )
        );

        state.master.audition_mode = AuditionMode::Stream;
        state.master.monitor_output_mix = OutputBus::Stream;
        assert_eq!(
            resolve_listening_routing(&state, "speakers", &slots),
            (
                PrimaryFeed::Silent,
                vec![
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::Silent,
                ]
            )
        );

        state.master.audition_mode = AuditionMode::Both;
        state.master.monitor_output_mix = OutputBus::Monitor;
        assert_eq!(
            resolve_listening_routing(&state, "speakers", &slots),
            (
                PrimaryFeed::OwnMonitor,
                vec![
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::Silent,
                ]
            )
        );

        let virtual_b1_slots = [
            (OutputSource::Bus(BananaBus::B1), true),
            (OutputSource::Mix(micfx_id), true),
        ];
        assert_eq!(
            resolve_listening_routing(&state, "speakers", &virtual_b1_slots),
            (
                PrimaryFeed::Audition,
                vec![SecondaryFeed::OwnSource, SecondaryFeed::OwnSource]
            )
        );

        state.master.a2.output_device_id = Some("desk-monitors".into());
        state.master.dual_output_mode = DualOutputMode::Both;
        let three_out_slots = [
            (OutputSource::Bus(BananaBus::A2), false),
            (OutputSource::Bus(BananaBus::B1), false),
        ];
        assert_eq!(
            resolve_listening_routing(&state, "speakers", &three_out_slots),
            (
                PrimaryFeed::OwnMonitor,
                vec![SecondaryFeed::Monitor, SecondaryFeed::OwnSource]
            )
        );
        state.master.a2.output_device_id = None;
        state.master.dual_output_mode = DualOutputMode::Primary;

        state.master.audition_custom_mix_id = Some(hp_id);
        assert_eq!(
            resolve_listening_routing(&state, "speakers", &slots),
            (
                PrimaryFeed::Silent,
                vec![
                    SecondaryFeed::Silent,
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::OwnSource,
                ]
            )
        );

        state.master.audition_custom_mix_id = Some(micfx_id);
        assert_eq!(
            resolve_listening_routing(&state, "speakers", &slots),
            (
                PrimaryFeed::Audition,
                vec![
                    SecondaryFeed::Silent,
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::Silent,
                ]
            )
        );

        state.master.audition_mode = AuditionMode::Stream;
        state.master.audition_custom_mix_id = Some(micfx_id);
        state.master.dual_output_mirror_audition = false;
        assert_eq!(
            resolve_listening_routing(&state, "speakers", &slots),
            (
                PrimaryFeed::OwnMonitor,
                vec![
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::OwnSource,
                ]
            )
        );
    }

    #[test]
    fn secondary_targets_ignores_stale_audition_in_voicemeeter_mode() {
        let mut state = MixerState::empty();
        state.master.dual_output_mirror_audition = false;
        state.master.a2.output_device_id = Some("speakers".into());
        state.master.stream.output_device_id = Some("speakers".into());
        let mix_id = MixId::new_v4();
        state.custom_mixes.push(CustomMixState {
            id: mix_id,
            name: "Karaoke".into(),
            kind: MixKind::Hardware,
            output_device_id: Some("speakers".into()),
            gain_db: 0.0,
            muted: false,
            color_accent: "#F97316".into(),
        });
        state.master.audition_mode = AuditionMode::Stream;
        state.master.audition_custom_mix_id = Some(mix_id);
        assert_eq!(
            secondary_targets(&state, "focusrite"),
            vec![(OutputSource::Bus(BananaBus::A2), "speakers".to_owned())]
        );
    }

    #[test]
    fn secondary_targets_prioritizes_active_audition_mix_on_shared_device() {
        let mut state = MixerState::empty();
        state.master.a2.output_device_id = Some("speakers".into());
        let mix_id = MixId::new_v4();
        state.custom_mixes.push(CustomMixState {
            id: mix_id,
            name: "Karaoke".into(),
            kind: MixKind::Hardware,
            output_device_id: Some("speakers".into()),
            gain_db: 0.0,
            muted: false,
            color_accent: "#F97316".into(),
        });
        state.master.audition_custom_mix_id = Some(mix_id);
        assert_eq!(
            secondary_targets(&state, "focusrite"),
            vec![(OutputSource::Mix(mix_id), "speakers".to_owned())]
        );

        state.master.audition_custom_mix_id = None;
        state.master.audition_mode = AuditionMode::Both;
        state.master.stream.output_device_id = Some("speakers".into());
        assert_eq!(
            secondary_targets(&state, "focusrite"),
            vec![(OutputSource::Bus(BananaBus::B1), "speakers".to_owned())]
        );
    }

    #[test]
    fn all_outputs_loopback_exclusion_blocks_stream_and_custom_mix_outputs() {
        let mut state = MixerState::empty();
        state.master.monitor.output_device_id = Some("speakers".into());
        state.master.stream.output_device_id = Some("focusrite".into());
        state.custom_mixes.push(CustomMixState {
            id: MixId::new_v4(),
            name: "MicFX".into(),
            kind: MixKind::Virtual,
            output_device_id: Some("vbcable".into()),
            gain_db: 0.0,
            muted: false,
            color_accent: "#F97316".into(),
        });

        let outputs = collect_all_output_device_ids(&state, "speakers");
        assert!(outputs.contains("speakers"));
        assert!(outputs.contains("focusrite"));
        assert!(outputs.contains("vbcable"));

        assert_eq!(
            choose_system_loopback_strategy_for_outputs(Some("focusrite"), &outputs),
            SystemLoopbackStrategy::ExcludeSelfProcessLoopback
        );
        assert_eq!(
            choose_system_loopback_strategy_for_outputs(Some("vbcable"), &outputs),
            SystemLoopbackStrategy::ExcludeSelfProcessLoopback
        );
        assert_eq!(
            choose_system_loopback_strategy_for_outputs(Some("clean-sys-sink"), &outputs),
            SystemLoopbackStrategy::DefaultEndpointLoopback
        );

        let app_on_cable = AudioSource::Application {
            process_name: "Spotify.exe".into(),
            pid: None,
            isolated_device_id: Some("vbcable".into()),
            isolated_device_name: None,
        };
        assert!(rebind_on_outputs_change(&app_on_cable, &outputs));
        assert!(rebind_on_outputs_change(
            &AudioSource::LoopbackDevice {
                device_id: "focusrite".into()
            },
            &outputs
        ));
    }

    #[test]
    fn capture_plan_deduplicates_loopback_devices_and_prevents_retry_spin() {
        use CaptureDecision::*;

        let outputs = HashSet::from(["render-a1".to_owned()]);
        let loopback_a = AudioSource::LoopbackDevice {
            device_id: "vm-vaio".into(),
        };
        let loopback_b = AudioSource::LoopbackDevice {
            device_id: "vm-aux".into(),
        };

        let plan = resolve_capture_plan(
            &[
                loopback_a.clone(),
                loopback_a.clone(),
                loopback_a.clone(),
                loopback_b,
            ],
            Some("speakers"),
            &outputs,
        );
        assert_eq!(
            plan,
            vec![Allow, SuppressedDuplicate, SuppressedDuplicate, Allow]
        );
        assert!(slot_is_unresolved(false, &loopback_a, false));
        assert!(!slot_is_unresolved(false, &loopback_a, true));
    }

    #[test]
    fn capture_plan_deduplicates_system_loopback_and_shared_default_endpoint() {
        use CaptureDecision::*;

        let outputs = HashSet::from(["render-a1".to_owned()]);
        let default_loop = AudioSource::LoopbackDevice {
            device_id: "sys-sink".into(),
        };
        let other_loop = AudioSource::LoopbackDevice {
            device_id: "aux-sink".into(),
        };

        assert_eq!(
            resolve_capture_plan(
                &[
                    AudioSource::DefaultSystemLoopback,
                    AudioSource::DefaultSystemLoopback
                ],
                Some("sys-sink"),
                &outputs,
            ),
            vec![Allow, SuppressedDuplicate]
        );
        assert_eq!(
            resolve_capture_plan(
                &[
                    AudioSource::DefaultSystemLoopback,
                    AudioSource::DefaultSystemLoopback
                ],
                Some("render-a1"),
                &outputs,
            ),
            vec![Allow, SuppressedDuplicate]
        );

        assert_eq!(
            resolve_capture_plan(
                &[
                    AudioSource::DefaultSystemLoopback,
                    default_loop.clone(),
                    other_loop.clone(),
                ],
                Some("sys-sink"),
                &outputs,
            ),
            vec![Allow, SuppressedDuplicate, Allow]
        );

        assert_eq!(
            resolve_capture_plan(
                &[default_loop, AudioSource::DefaultSystemLoopback, other_loop],
                Some("sys-sink"),
                &outputs,
            ),
            vec![Allow, SuppressedDuplicate, Allow]
        );
    }

    #[test]
    fn capture_plan_deduplicates_app_stems_and_refuses_active_output_loopback() {
        use CaptureDecision::*;

        let outputs = HashSet::from(["render-a1".to_owned(), "obs-b1".into()]);
        let app = |name: &str| AudioSource::Application {
            process_name: name.into(),
            pid: None,
            isolated_device_id: None,
            isolated_device_name: None,
        };

        assert_eq!(
            resolve_capture_plan(
                &[
                    app("Spotify.exe"),
                    app("spotify"),
                    app("SPOTIFY.EXE"),
                    app("Discord.exe"),
                ],
                Some("sys-sink"),
                &outputs,
            ),
            vec![Allow, SuppressedDuplicate, SuppressedDuplicate, Allow]
        );

        let output_loop = AudioSource::LoopbackDevice {
            device_id: "obs-b1".into(),
        };
        assert_eq!(
            resolve_capture_plan(
                std::slice::from_ref(&output_loop),
                Some("sys-sink"),
                &outputs
            ),
            vec![RefusedOutputLoopback]
        );
        assert!(!slot_is_unresolved(false, &output_loop, true));
    }

    #[test]
    fn virtual_b1_prefers_exclusive_isolation() {
        let state = MixerState::default_studio();
        assert!(prefers_exclusive_isolation(
            OutputSource::Bus(BananaBus::B1),
            &state
        ));
        assert!(prefers_exclusive_isolation(
            OutputSource::Bus(BananaBus::B2),
            &state
        ));
        assert!(!prefers_exclusive_isolation(
            OutputSource::Bus(BananaBus::A1),
            &state
        ));
    }
}
