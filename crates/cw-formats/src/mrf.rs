//! Move network files (MRF, port of the reading half of `MrfFile.cs`).
//!
//! An MRF starts with a header (`MoVE`, version 2), optional unused blocks, the move network
//! trigger and flag bit tables, followed by a flat run of nodes (state machines, states, clips,
//! blends, ...) that reference each other by relative file offsets, and trailing unknown bytes.
//!
//! Nodes are parsed into a generic [`MrfNode`] holding readable properties, links to other nodes
//! (as file offsets, resolve them with [`MrfFile::node_at`]) and, for states and state machines,
//! the transitions with their conditions.

use cw_core::{DataReader, Error, MetaHash, Result};

/// `MoVE` magic.
pub const MRF_MAGIC: u32 = 0x4556_6F4D;

/// Node type (`MrfNodeType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MrfNodeType {
    /// State machine.
    StateMachine = 1,
    /// Tail.
    Tail = 2,
    /// Inlined state machine.
    InlinedStateMachine = 3,
    /// Animation.
    Animation = 4,
    /// Blend.
    Blend = 5,
    /// Add/subtract.
    AddSubtract = 6,
    /// Filter.
    Filter = 7,
    /// Mirror.
    Mirror = 8,
    /// Frame.
    Frame = 9,
    /// IK.
    Ik = 10,
    /// Blend N.
    BlendN = 13,
    /// Clip.
    Clip = 15,
    /// Pm.
    Pm = 17,
    /// Extrapolate.
    Extrapolate = 18,
    /// Expression.
    Expression = 19,
    /// Capture.
    Capture = 20,
    /// Proxy.
    Proxy = 21,
    /// Add N.
    AddN = 22,
    /// Identity.
    Identity = 23,
    /// Merge.
    Merge = 24,
    /// Pose.
    Pose = 25,
    /// Merge N.
    MergeN = 26,
    /// State.
    State = 27,
    /// Invalid.
    Invalid = 28,
    /// Joint limit.
    JointLimit = 29,
    /// Sub network.
    SubNetwork = 30,
    /// Reference.
    Reference = 31,
}

impl MrfNodeType {
    /// Node type from the raw value (`None` for 0 and values >= 32 / unused values).
    pub fn from_u16(v: u16) -> Option<Self> {
        use MrfNodeType::*;
        Some(match v {
            1 => StateMachine,
            2 => Tail,
            3 => InlinedStateMachine,
            4 => Animation,
            5 => Blend,
            6 => AddSubtract,
            7 => Filter,
            8 => Mirror,
            9 => Frame,
            10 => Ik,
            13 => BlendN,
            15 => Clip,
            17 => Pm,
            18 => Extrapolate,
            19 => Expression,
            20 => Capture,
            21 => Proxy,
            22 => AddN,
            23 => Identity,
            24 => Merge,
            25 => Pose,
            26 => MergeN,
            27 => State,
            28 => Invalid,
            29 => JointLimit,
            30 => SubNetwork,
            31 => Reference,
            _ => return None,
        })
    }

    /// Whether this is a state or state machine node.
    pub fn is_state(&self) -> bool {
        matches!(
            self,
            MrfNodeType::StateMachine | MrfNodeType::InlinedStateMachine | MrfNodeType::State
        )
    }
}

/// A move network trigger or flag bit (`MrfMoveNetworkBit`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MrfMoveNetworkBit {
    /// Name hash.
    pub name: u32,
    /// Bit position (-1 = end marker).
    pub bit_position: i32,
}

/// A state transition (`MrfStateTransition`).
#[derive(Clone, Debug, Default)]
pub struct MrfTransition {
    /// Raw flags.
    pub flags: u32,
    /// Duration in seconds.
    pub duration: f32,
    /// Duration parameter name (when the duration flag is set).
    pub duration_parameter: u32,
    /// Progress parameter name.
    pub progress_parameter: u32,
    /// File offset of the target state.
    pub target_offset: usize,
    /// Conditions as readable expressions.
    pub conditions: Vec<String>,
    /// Frame filter (dictionary, name) when present.
    pub frame_filter: Option<(u32, u32)>,
}

/// A node of the move network.
#[derive(Clone, Debug)]
pub struct MrfNode {
    /// Node type.
    pub node_type: MrfNodeType,
    /// Index in the parent state.
    pub node_index: u16,
    /// Name hash.
    pub name: u32,
    /// Index in the file.
    pub file_index: usize,
    /// Offset in the file.
    pub file_offset: usize,
    /// Bytes of this node.
    pub file_size: usize,
    /// Raw flags (nodes with flags only).
    pub flags: Option<u32>,
    /// Readable properties.
    pub props: Vec<(String, String)>,
    /// Links to other nodes (label, file offset).
    pub links: Vec<(String, usize)>,
    /// Transitions (states and state machines).
    pub transitions: Vec<MrfTransition>,
    /// Lists of readable lines (inputs, events, outputs, operations, ...).
    pub lists: Vec<(String, Vec<String>)>,
}

/// A parsed move network file.
#[derive(Clone, Debug, Default)]
pub struct MrfFile {
    /// Version (2 for GTA V).
    pub version: u32,
    /// Declared data length.
    pub data_length: u32,
    /// Sizes of the unused header blocks.
    pub unk1_sizes: Vec<u32>,
    /// Move network triggers.
    pub triggers: Vec<MrfMoveNetworkBit>,
    /// Move network flags.
    pub flags: Vec<MrfMoveNetworkBit>,
    /// Nodes in file order (the first is the root state).
    pub nodes: Vec<MrfNode>,
    /// Trailing unknown bytes.
    pub unk_bytes: Vec<u8>,
}

fn h(v: u32) -> String {
    if v == 0 {
        return "0".into();
    }
    MetaHash(v).to_string()
}

fn f(v: f32) -> String {
    format!("{v}")
}

/// Value type of a parameterized field (`MrfValueType`).
fn vt(flags: u32, shift: u32) -> u32 {
    (flags >> shift) & 3
}

impl MrfFile {
    /// Parse an MRF file.
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let mut r = DataReader::new(data);
        let magic = r.u32()?;
        let version = r.u32()?;
        let unk1 = r.u32()?;
        let unk2 = r.u32()?;
        let _unk3 = r.u32()?;
        let data_length = r.u32()?;
        let unk_bytes_count = r.u32()? as usize;
        if magic != MRF_MAGIC || version != 2 || unk1 != 0 || unk2 != 0 {
            return Err(Error::invalid("Failed to read MRF, header is invalid!"));
        }
        let mut out = MrfFile {
            version,
            data_length,
            ..Default::default()
        };
        let n = r.u32()? as usize;
        for _ in 0..n {
            let size = r.u32()?;
            r.bytes(size as usize)?;
            out.unk1_sizes.push(size);
        }
        for list in 0..2 {
            let n = r.u32()? as usize;
            if n > r.remaining() / 8 {
                return Err(Error::invalid("MRF bit table too large"));
            }
            let mut v = Vec::with_capacity(n);
            for _ in 0..n {
                v.push(MrfMoveNetworkBit {
                    name: r.u32()?,
                    bit_position: r.i32()?,
                });
            }
            if list == 0 {
                out.triggers = v;
            } else {
                out.flags = v;
            }
        }
        loop {
            let start = r.position();
            if r.remaining() < 2 {
                break;
            }
            let t = r.u16()?;
            r.set_position(start);
            let Some(ty) = MrfNodeType::from_u16(t) else {
                break;
            };
            let mut node = read_node(&mut r, ty, &out)?;
            node.file_index = out.nodes.len();
            node.file_offset = start;
            node.file_size = r.position() - start;
            out.nodes.push(node);
        }
        if unk_bytes_count > 0 {
            out.unk_bytes = r.bytes(unk_bytes_count)?.to_vec();
        }
        if r.position() != r.len() {
            return Err(Error::invalid(format!(
                "Failed to read MRF ({} / {})",
                r.position(),
                r.len()
            )));
        }
        Ok(out)
    }

    /// The node starting at a file offset.
    pub fn node_at(&self, file_offset: usize) -> Option<&MrfNode> {
        self.nodes
            .binary_search_by_key(&file_offset, |n| n.file_offset)
            .ok()
            .map(|i| &self.nodes[i])
    }

    /// Name of a trigger or flag bit.
    pub fn bit_name(&self, triggers: bool, bit: i32) -> String {
        let list = if triggers {
            &self.triggers
        } else {
            &self.flags
        };
        list.iter()
            .find(|b| b.bit_position == bit)
            .map(|b| h(b.name))
            .unwrap_or_else(|| format!("bit{bit}"))
    }

    /// The root state node.
    pub fn root_state(&self) -> Option<&MrfNode> {
        self.nodes.first()
    }
}

struct Ctx<'a> {
    file: &'a MrfFile,
}

fn new_node(ty: MrfNodeType, node_index: u16, name: u32) -> MrfNode {
    MrfNode {
        node_type: ty,
        node_index,
        name,
        file_index: 0,
        file_offset: 0,
        file_size: 0,
        flags: None,
        props: Vec::new(),
        links: Vec::new(),
        transitions: Vec::new(),
        lists: Vec::new(),
    }
}

/// Read a relative offset field: target = position of the field + offset.
fn rel(r: &mut DataReader<'_>) -> Result<usize> {
    let pos = r.position() as i64;
    let off = r.i32()? as i64;
    let t = pos + off;
    if t < 0 {
        return Err(Error::invalid("negative MRF node offset"));
    }
    Ok(t as usize)
}

fn read_node(r: &mut DataReader<'_>, ty: MrfNodeType, file: &MrfFile) -> Result<MrfNode> {
    let cx = Ctx { file };
    let _t = r.u16()?;
    let node_index = r.u16()?;
    let name = r.u32()?;
    let mut n = new_node(ty, node_index, name);
    use MrfNodeType::*;
    match ty {
        Tail | Ik | Identity | Invalid => {}
        StateMachine | InlinedStateMachine | State => read_state(r, &mut n, &cx)?,
        Proxy => n.props.push(("NodeParameterName".into(), h(r.u32()?))),
        SubNetwork => n
            .props
            .push(("SubNetworkParameterName".into(), h(r.u32()?))),
        Reference => read_reference(r, &mut n)?,
        _ => {
            let flags = r.u32()?;
            n.flags = Some(flags);
            read_flagged(r, &mut n, flags)?;
        }
    }
    Ok(n)
}

fn param_f32(r: &mut DataReader<'_>, n: &mut MrfNode, label: &str, ty: u32) -> Result<()> {
    match ty {
        1 => n.props.push((label.into(), f(r.f32()?))),
        2 => n.props.push((format!("{label}Parameter"), h(r.u32()?))),
        _ => {}
    }
    Ok(())
}

fn param_pair(r: &mut DataReader<'_>, n: &mut MrfNode, label: &str, ty: u32) -> Result<()> {
    match ty {
        1 => {
            n.props.push((format!("{label}Dictionary"), h(r.u32()?)));
            n.props.push((label.into(), h(r.u32()?)));
        }
        2 => n.props.push((format!("{label}Parameter"), h(r.u32()?))),
        _ => {}
    }
    Ok(())
}

fn sync_tag(r: &mut DataReader<'_>, n: &mut MrfNode, flags: u32) -> Result<()> {
    if (flags >> 19) & 3 == 1 {
        n.props
            .push(("SynchronizerTagFlags".into(), format!("0x{:X}", r.u32()?)));
    }
    Ok(())
}

fn read_flagged(r: &mut DataReader<'_>, n: &mut MrfNode, flags: u32) -> Result<()> {
    use MrfNodeType::*;
    match n.node_type {
        Animation => {
            match vt(flags, 0) {
                1 => {
                    let len = r.u32()? as usize;
                    let b = r.bytes(len)?;
                    let hash = if b.len() >= 4 {
                        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
                    } else {
                        0
                    };
                    n.props.push(("Animation".into(), h(hash)));
                }
                2 => n.props.push(("AnimationParameter".into(), h(r.u32()?))),
                _ => {}
            }
            for (i, label) in [
                (2, "Unk3"),
                (4, "Unk4"),
                (6, "Unk5"),
                (8, "Unk6"),
                (10, "Unk7"),
            ] {
                if vt(flags, i) != 0 {
                    n.props.push((label.into(), format!("0x{:X}", r.u32()?)));
                }
            }
        }
        Blend | AddSubtract => {
            let c0 = rel(r)?;
            let c1 = rel(r)?;
            n.links.push(("Child0".into(), c0));
            n.links.push(("Child1".into(), c1));
            sync_tag(r, n, flags)?;
            param_f32(r, n, "Weight", vt(flags, 0))?;
            param_pair(r, n, "FrameFilter", vt(flags, 2))?;
        }
        Merge => {
            let c0 = rel(r)?;
            let c1 = rel(r)?;
            n.links.push(("Child0".into(), c0));
            n.links.push(("Child1".into(), c1));
            sync_tag(r, n, flags)?;
            param_pair(r, n, "FrameFilter", vt(flags, 0))?;
        }
        Filter | Mirror | JointLimit => {
            let c = rel(r)?;
            n.links.push(("Child".into(), c));
            param_pair(r, n, "FrameFilter", vt(flags, 0))?;
        }
        Frame => {
            if vt(flags, 0) != 0 {
                n.props.push(("FrameParameter".into(), h(r.u32()?)));
            }
            if vt(flags, 4) != 0 {
                n.props.push(("Unk3".into(), h(r.u32()?)));
            }
        }
        Capture => {
            let c = rel(r)?;
            n.links.push(("Child".into(), c));
            if vt(flags, 0) != 0 {
                n.props.push(("FrameParameter".into(), h(r.u32()?)));
            }
            if vt(flags, 4) != 0 {
                n.props.push(("Unk3".into(), h(r.u32()?)));
            }
        }
        Extrapolate => {
            let c = rel(r)?;
            n.links.push(("Child".into(), c));
            param_f32(r, n, "Damping", vt(flags, 0))?;
        }
        Expression => {
            let c = rel(r)?;
            n.links.push(("Child".into(), c));
            param_pair(r, n, "Expression", vt(flags, 0))?;
            param_f32(r, n, "Weight", vt(flags, 2))?;
            let count = (flags >> 28) & 0xF;
            let mut vars = Vec::new();
            for i in 0..count {
                let ty = vt(flags, 4 + 2 * i);
                let name = r.u32()?;
                let value = match ty {
                    1 => f(r.f32()?),
                    2 => format!("param {}", h(r.u32()?)),
                    _ => String::new(),
                };
                vars.push(format!("{} = {}", h(name), value));
            }
            if !vars.is_empty() {
                n.lists.push(("Variables".into(), vars));
            }
        }
        Pose => {
            if vt(flags, 0) != 0 {
                n.props.push(("Unk1".into(), format!("0x{:X}", r.u32()?)));
            }
        }
        Clip => {
            match vt(flags, 0) {
                1 => {
                    let ct = r.u32()?;
                    let cn = r.u32()?;
                    let kind = match ct {
                        0 => "VariableClipSet",
                        1 => "ClipSet",
                        2 => "ClipDictionary",
                        _ => "Unk3",
                    };
                    n.props.push(("ClipContainerType".into(), kind.into()));
                    n.props.push(("ClipContainerName".into(), h(cn)));
                    if ct != 3 {
                        n.props.push(("ClipName".into(), h(r.u32()?)));
                    }
                }
                2 => n.props.push(("ClipParameter".into(), h(r.u32()?))),
                _ => {}
            }
            param_f32(r, n, "Phase", vt(flags, 2))?;
            param_f32(r, n, "Rate", vt(flags, 4))?;
            param_f32(r, n, "Delta", vt(flags, 6))?;
            match vt(flags, 8) {
                1 => n.props.push(("Looped".into(), (r.u32()? != 0).to_string())),
                2 => n.props.push(("LoopedParameter".into(), h(r.u32()?))),
                _ => {}
            }
        }
        Pm => {
            match vt(flags, 0) {
                1 => {
                    let len = r.u32()? as usize;
                    let b = r.bytes(len)?;
                    let hash = if b.len() >= 4 {
                        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
                    } else {
                        0
                    };
                    n.props.push(("Motion".into(), h(hash)));
                }
                2 => n.props.push(("MotionParameter".into(), h(r.u32()?))),
                _ => {}
            }
            if vt(flags, 2) != 0 {
                n.props.push(("Unk3".into(), format!("0x{:X}", r.u32()?)));
            }
            if vt(flags, 4) != 0 {
                n.props.push(("Unk4".into(), format!("0x{:X}", r.u32()?)));
            }
            if (flags >> 6) != 0 {
                n.props.push(("Unk5".into(), format!("0x{:X}", r.u32()?)));
            }
            let mut fl = flags >> 19;
            let count = (flags >> 10) & 0xF;
            for i in 0..count {
                if fl & 3 != 0 {
                    n.props
                        .push((format!("Unk6[{i}]"), format!("0x{:X}", r.u32()?)));
                }
                fl >>= 2;
            }
        }
        BlendN | AddN | MergeN => read_n(r, n, flags)?,
        _ => {}
    }
    Ok(())
}

fn read_n(r: &mut DataReader<'_>, n: &mut MrfNode, flags: u32) -> Result<()> {
    sync_tag(r, n, flags)?;
    match vt(flags, 0) {
        1 => {
            r.bytes(76)?;
        }
        2 => n.props.push(("Unk2Parameter".into(), h(r.u32()?))),
        _ => {}
    }
    param_pair(r, n, "FrameFilter", vt(flags, 2))?;
    let count = ((flags >> 26) & 0x3F) as usize;
    let mut offsets = Vec::new();
    for _ in 0..count {
        offsets.push(rel(r)?);
    }
    let blocks = count * 8 / 32 + 1;
    let mut child_flags = Vec::new();
    for _ in 0..blocks {
        child_flags.push(r.u32()?);
    }
    let mut lines = Vec::new();
    for (i, off) in offsets.iter().enumerate() {
        n.links.push((format!("Child{i}"), *off));
        let cf = (child_flags[i * 8 / 32] >> (i * 8 % 32)) & 0xFF;
        let mut line = String::new();
        match cf & 3 {
            1 => line.push_str(&format!("weight {}", f(r.f32()?))),
            2 => line.push_str(&format!("weight param {}", h(r.u32()?))),
            _ => {}
        }
        match (cf >> 4) & 3 {
            1 => {
                let d = r.u32()?;
                let nm = r.u32()?;
                line.push_str(&format!(" filter {}/{}", h(d), h(nm)));
            }
            2 => line.push_str(&format!(" filter param {}", h(r.u32()?))),
            _ => {}
        }
        lines.push(format!("#{i}: {}", line.trim()));
    }
    if !lines.is_empty() {
        n.lists.push(("Children".into(), lines));
    }
    Ok(())
}

fn read_condition(r: &mut DataReader<'_>, file: &MrfFile) -> Result<String> {
    let ty = r.u16()?;
    let _unk2 = r.i16()?;
    Ok(match ty {
        0 | 1 => {
            let p = h(r.u32()?);
            let max = r.f32()?;
            let min = r.f32()?;
            if ty == 0 {
                format!("{min} < '{p}' < {max}")
            } else {
                format!("'{p}' < {min} < {max} < '{p}'")
            }
        }
        2 | 3 => {
            let bit = r.i32()?;
            let inv = r.u32()? != 0;
            let nm = file.bit_name(ty == 2, bit);
            format!(
                "{}{}({nm})",
                if inv { "!" } else { "" },
                if ty == 2 { "trigger" } else { "flag" }
            )
        }
        4 | 11 => {
            let p = h(r.u32()?);
            let inv = r.u32()? != 0;
            let w = if ty == 4 { "event" } else { "exists" };
            format!("{}{w}('{p}')", if inv { "!" } else { "" })
        }
        12 => {
            let p = h(r.u32()?);
            let v = r.u32()? != 0;
            format!("'{p}' == {v}")
        }
        5..=8 => {
            let p = h(r.u32()?);
            let v = r.f32()?;
            let op = ["", "", "", "", "", ">", ">=", "<", "<="][ty as usize];
            format!("'{p}' {op} {v}")
        }
        9 | 10 => {
            let v = r.f32()?;
            format!("Time {} {v}", if ty == 9 { ">" } else { "<" })
        }
        t => return Err(Error::invalid(format!("Unknown condition type ({t})"))),
    })
}

fn read_transition(r: &mut DataReader<'_>, file: &MrfFile) -> Result<MrfTransition> {
    let flags = r.u32()?;
    let _sync = r.u32()?;
    let duration = r.f32()?;
    let duration_parameter = r.u32()?;
    let progress_parameter = r.u32()?;
    let target_offset = rel(r)?;
    let count = (flags >> 20) & 0xF;
    let mut conditions = Vec::new();
    for _ in 0..count {
        conditions.push(read_condition(r, file)?);
    }
    let frame_filter = if (flags >> 30) & 1 != 0 {
        Some((r.u32()?, r.u32()?))
    } else {
        None
    };
    Ok(MrfTransition {
        flags,
        duration,
        duration_parameter,
        progress_parameter,
        target_offset,
        conditions,
        frame_filter,
    })
}

fn read_state(r: &mut DataReader<'_>, n: &mut MrfNode, cx: &Ctx<'_>) -> Result<()> {
    let initial = rel(r)?;
    let unk3 = r.u32()?;
    let has_entry = r.u8()? != 0;
    let has_exit = r.u8()? != 0;
    let child_count = r.u8()? as usize;
    let transition_count = r.u8()? as usize;
    let entry = r.u32()?;
    let exit = r.u32()?;
    let _transitions_offset = rel(r)?;
    n.links.push(("InitialNode".into(), initial));
    n.props.push(("StateUnk3".into(), format!("0x{unk3:X}")));
    if has_entry {
        n.props.push(("EntryParameterName".into(), h(entry)));
    }
    if has_exit {
        n.props.push(("ExitParameterName".into(), h(exit)));
    }
    match n.node_type {
        MrfNodeType::InlinedStateMachine => {
            let fb = rel(r)?;
            n.links.push(("FallbackNode".into(), fb));
            read_state_refs(r, n, child_count)?;
        }
        MrfNodeType::StateMachine => {
            read_state_refs(r, n, child_count)?;
            read_transitions(r, n, transition_count, cx)?;
        }
        _ => {
            // State
            let _io = rel(r)?;
            let input_count = r.u32()? as usize;
            let _eo = rel(r)?;
            let event_count = r.u32()? as usize;
            let _oo = rel(r)?;
            let output_count = r.u32()? as usize;
            let _opo = rel(r)?;
            let op_count = r.u32()? as usize;
            read_transitions(r, n, transition_count, cx)?;
            let mut inputs = Vec::new();
            for _ in 0..input_count {
                let src = r.u32()?;
                let node = r.u16()?;
                let pid = r.u16()?;
                let extra = r.u32()?;
                inputs.push(format!(
                    "'{}' -> node {node} param {pid} extra 0x{extra:X}",
                    h(src)
                ));
            }
            let mut events = Vec::new();
            for _ in 0..event_count {
                let node = r.u16()?;
                let eid = r.u16()?;
                let p = r.u32()?;
                events.push(format!("node {node} event {eid} -> '{}'", h(p)));
            }
            let mut outputs = Vec::new();
            for _ in 0..output_count {
                let target = r.u32()?;
                let node = r.u16()?;
                let pid = r.u16()?;
                let extra = r.u32()?;
                outputs.push(format!(
                    "node {node} param {pid} extra 0x{extra:X} -> '{}'",
                    h(target)
                ));
            }
            let mut ops = Vec::new();
            for _ in 0..op_count {
                ops.push(read_operation(r)?);
            }
            for (label, v) in [
                ("InputParameters", inputs),
                ("Events", events),
                ("OutputParameters", outputs),
                ("Operations", ops),
            ] {
                if !v.is_empty() {
                    n.lists.push((label.into(), v));
                }
            }
        }
    }
    Ok(())
}

fn read_state_refs(r: &mut DataReader<'_>, n: &mut MrfNode, count: usize) -> Result<()> {
    for _ in 0..count {
        let name = r.u32()?;
        let off = rel(r)?;
        n.links.push((format!("State '{}'", h(name)), off));
    }
    Ok(())
}

fn read_transitions(
    r: &mut DataReader<'_>,
    n: &mut MrfNode,
    count: usize,
    cx: &Ctx<'_>,
) -> Result<()> {
    for _ in 0..count {
        n.transitions.push(read_transition(r, cx.file)?);
    }
    Ok(())
}

fn read_operation(r: &mut DataReader<'_>) -> Result<String> {
    let node = r.u16()?;
    let pid = r.u16()?;
    let _stack = r.u16()?;
    let extra = r.u16()?;
    let mut ops = Vec::new();
    loop {
        let t = r.u32()?;
        match t {
            0 => {
                r.u32()?;
                ops.push("finish".to_string());
                break;
            }
            1 => ops.push(format!("push {}", f(r.f32()?))),
            2 => ops.push(format!("push '{}'", h(r.u32()?))),
            3 => {
                r.u32()?;
                ops.push("add".into());
            }
            4 => {
                r.u32()?;
                ops.push("mul".into());
            }
            5 => {
                let _off = r.i32()?;
                let min = r.f32()?;
                let max = r.f32()?;
                let count = r.u32()? as usize;
                let _ro = r.i32()?;
                if count > r.remaining() / 16 {
                    return Err(Error::invalid("MRF remap range count too large"));
                }
                for _ in 0..count {
                    r.bytes(16)?;
                }
                ops.push(format!("remap [{min}, {max}] x{count}"));
            }
            t => return Err(Error::invalid(format!("Unknown operator type ({t})"))),
        }
    }
    Ok(format!(
        "node {node} param {pid} extra {extra}: {}",
        ops.join(", ")
    ))
}

fn read_reference(r: &mut DataReader<'_>, n: &mut MrfNode) -> Result<()> {
    let name = r.u32()?;
    let _off = rel(r)?;
    let init_count = r.u32()? as usize;
    let imported = r.u32()? as usize;
    let flag_count = r.u32()? as usize;
    let trigger_count = r.u32()? as usize;
    n.props.push(("MoveNetworkName".into(), h(name)));
    for (label, count) in [
        ("ImportedParameters", imported),
        ("MoveNetworkFlags", flag_count),
        ("MoveNetworkTriggers", trigger_count),
    ] {
        let mut lines = Vec::new();
        for _ in 0..count {
            let a = r.u32()?;
            let b = r.u32()?;
            lines.push(format!("'{}' -> '{}'", h(a), h(b)));
        }
        if !lines.is_empty() {
            n.lists.push((label.into(), lines));
        }
    }
    let mut lines = Vec::new();
    for _ in 0..init_count {
        let ty = r.u32()?;
        let nm = r.u32()?;
        let data = r.i32()?;
        lines.push(format!("type {ty} '{}' = {data}", h(nm)));
    }
    if !lines.is_empty() {
        n.lists.push(("InitialParameters".into(), lines));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_core::DataWriter;

    fn header(extra: &[u8]) -> Vec<u8> {
        let mut w = DataWriter::new();
        w.u32(MRF_MAGIC);
        w.u32(2);
        w.u32(0);
        w.u32(0);
        w.u32(0);
        w.u32(0);
        w.u32(0); // unk bytes
        w.u32(0); // unk1 count
        w.u32(1); // triggers
        w.u32(0x1234);
        w.u32(0);
        w.u32(0); // flags
        let mut v = w.into_inner();
        v.extend_from_slice(extra);
        v
    }

    #[test]
    fn rejects_bad_header() {
        assert!(MrfFile::from_bytes(&[0; 40]).is_err());
    }

    #[test]
    fn parses_tail_and_proxy() {
        let mut w = DataWriter::new();
        // Tail node: type 2, index 0, name
        w.u16(2);
        w.u16(0);
        w.u32(0xAABBCCDD);
        // Proxy node: type 21, index 1, name, parameter
        w.u16(21);
        w.u16(1);
        w.u32(5);
        w.u32(6);
        let f = MrfFile::from_bytes(&header(&w.into_inner())).unwrap();
        assert_eq!(f.triggers.len(), 1);
        assert_eq!(f.nodes.len(), 2);
        assert_eq!(f.nodes[0].node_type, MrfNodeType::Tail);
        assert_eq!(f.nodes[1].node_type, MrfNodeType::Proxy);
        assert_eq!(f.nodes[1].file_size, 12);
        assert!(f.node_at(f.nodes[1].file_offset).is_some());
    }
}
