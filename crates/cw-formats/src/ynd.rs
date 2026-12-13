//! YND vehicle/ped path node files (port of `YndFile.cs` and `Resources/Node.cs`).
//!
//! A YND is an RSC7 resource (version 1) holding a `NodeDictionary` with the
//! path nodes of one 512x512 map cell, the links between nodes, and the junction
//! heightmaps. Node positions are quantised: X and Y are stored as `i16 / 4`, Z
//! as `i16 / 32`.

use cw_core::glam::{Vec3, Vec4};
use cw_core::{RawResource, Result};
use cw_resource::{ResCursor, ResRead, ResourceFileBase, ResourceReader};

/// Size of one map cell (X/Y) in world units.
const CELL_SIZE_XY: f32 = 512.0;
/// Size of the Z range of a cell.
const CELL_SIZE_Z: f32 = 4096.0;
/// World corner of cell (0, 0).
const CELL_CORNER: Vec3 = Vec3::new(-8192.0, -8192.0, -2048.0);

/// Node as stored in the resource (C# `Node` struct, 40 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Node {
    pub unused0: u32,
    pub unused1: u32,
    pub unused2: u32,
    pub unused3: u32,
    /// Area (cell) id of this node.
    pub area_id: u16,
    /// Index of the node inside its area; equals the array index.
    pub node_id: u16,
    /// Street name hash (`TextHash`, a GXT2 key).
    pub street_name: u32,
    pub unused4: u16,
    /// Index of the first link of this node in the dictionary link array.
    pub link_id: u16,
    /// X position, `value / 4` world units.
    pub position_x: i16,
    /// Y position, `value / 4` world units.
    pub position_y: i16,
    pub flags0: u8,
    pub flags1: u8,
    /// Z position, `value / 32` world units.
    pub position_z: i16,
    pub flags2: u8,
    /// Upper 5 bits: link count; lower 3 bits: "Flags5" (speed etc.).
    pub link_count_flags: u8,
    pub flags3: u8,
    pub flags4: u8,
}

impl ResRead for Node {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            unused0: c.u32()?,
            unused1: c.u32()?,
            unused2: c.u32()?,
            unused3: c.u32()?,
            area_id: c.u16()?,
            node_id: c.u16()?,
            street_name: c.u32()?,
            unused4: c.u16()?,
            link_id: c.u16()?,
            position_x: c.i16()?,
            position_y: c.i16()?,
            flags0: c.u8()?,
            flags1: c.u8()?,
            position_z: c.i16()?,
            flags2: c.u8()?,
            link_count_flags: c.u8()?,
            flags3: c.u8()?,
            flags4: c.u8()?,
        })
    }
}

impl Node {
    /// World position of the node (`X/4, Y/4, Z/32`).
    pub fn position(&self) -> Vec3 {
        Vec3::new(
            self.position_x as f32 / 4.0,
            self.position_y as f32 / 4.0,
            self.position_z as f32 / 32.0,
        )
    }
    /// Number of links of this node (`LinkCountFlags >> 3`).
    pub fn link_count(&self) -> usize {
        (self.link_count_flags >> 3) as usize
    }
    /// Low 3 bits of `LinkCountFlags` (C# `LinkCountUnk` / XML `Flags5`).
    pub fn link_count_unk(&self) -> u8 {
        self.link_count_flags & 7
    }
}

/// Link to another node (C# `NodeLink`, 8 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NodeLink {
    /// Target area id.
    pub area_id: u16,
    /// Target node id inside that area.
    pub node_id: u16,
    pub flags0: u8,
    pub flags1: u8,
    pub flags2: u8,
    /// Length in world units (capped at 255).
    pub link_length: u8,
}

impl ResRead for NodeLink {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            area_id: c.u16()?,
            node_id: c.u16()?,
            flags0: c.u8()?,
            flags1: c.u8()?,
            flags2: c.u8()?,
            link_length: c.u8()?,
        })
    }
}

impl NodeLink {
    /// Forward lane count (`Flags2 >> 5 & 7`).
    pub fn lane_count_forward(&self) -> u8 {
        (self.flags2 >> 5) & 7
    }
    /// Backward lane count (`Flags2 >> 2 & 7`).
    pub fn lane_count_backward(&self) -> u8 {
        (self.flags2 >> 2) & 7
    }
    /// Raw lane offset value (`Flags1 >> 4 & 7`).
    pub fn offset_value(&self) -> u8 {
        (self.flags1 >> 4) & 7
    }
    /// Whether the lane offset is negative (`Flags1 >> 7`).
    pub fn negative_offset(&self) -> bool {
        (self.flags1 >> 7) > 0
    }
    /// Lane offset in world units.
    pub fn lane_offset(&self) -> f32 {
        (self.offset_value() as f32 / 7.0) * if self.negative_offset() { -0.5 } else { 0.5 }
    }
    /// GPS works both ways (`Flags0 & 1`).
    pub fn gps_both_ways(&self) -> bool {
        self.flags0 & 1 > 0
    }
    /// Narrow road (`Flags1 & 2`).
    pub fn narrow_road(&self) -> bool {
        self.flags1 & 2 > 0
    }
    /// Link should not be used for navigation (`Flags2 & 1`).
    pub fn dont_use_for_navigation(&self) -> bool {
        self.flags2 & 1 > 0
    }
    /// Shortcut link (`Flags2 & 2`).
    pub fn shortcut(&self) -> bool {
        self.flags2 & 2 > 0
    }
    /// True if both forward and backward lanes exist.
    pub fn is_two_way(&self) -> bool {
        self.lane_count_forward() > 0 && self.lane_count_backward() > 0
    }
}

/// Junction record (C# `NodeJunction`, 12 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NodeJunction {
    pub max_z: i16,
    pub position_x: i16,
    pub position_y: i16,
    pub min_z: i16,
    /// Offset of this junction's heightmap in the shared heightmap byte array.
    pub heightmap_ptr: u16,
    pub heightmap_dim_x: u8,
    pub heightmap_dim_y: u8,
}

impl ResRead for NodeJunction {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            max_z: c.i16()?,
            position_x: c.i16()?,
            position_y: c.i16()?,
            min_z: c.i16()?,
            heightmap_ptr: c.u16()?,
            heightmap_dim_x: c.u8()?,
            heightmap_dim_y: c.u8()?,
        })
    }
}

impl NodeJunction {
    /// XY position (`value / 4`).
    pub fn position(&self) -> (f32, f32) {
        (self.position_x as f32 / 4.0, self.position_y as f32 / 4.0)
    }
    /// Minimum Z (`value / 32`).
    pub fn min_z_world(&self) -> f32 {
        self.min_z as f32 / 32.0
    }
    /// Maximum Z (`value / 32`).
    pub fn max_z_world(&self) -> f32 {
        self.max_z as f32 / 32.0
    }
}

/// Reference from a node to a junction (C# `NodeJunctionRef`, 8 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NodeJunctionRef {
    pub area_id: u16,
    pub node_id: u16,
    pub junction_id: u16,
    pub unk0: u16,
}

impl ResRead for NodeJunctionRef {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            area_id: c.u16()?,
            node_id: c.u16()?,
            junction_id: c.u16()?,
            unk0: c.u16()?,
        })
    }
}

/// The YND resource root (C# `NodeDictionary`, 112 bytes).
#[derive(Clone, Debug, Default)]
pub struct NodeDictionary {
    pub base: ResourceFileBase,
    pub nodes_pointer: u64,
    pub nodes_count: u32,
    pub nodes_count_vehicle: u32,
    pub nodes_count_ped: u32,
    pub unk_24h: u32,
    pub links_ptr: u64,
    pub links_count: u32,
    pub unk_34h: u32,
    pub junctions_ptr: u64,
    pub junction_heightmap_bytes_ptr: u64,
    pub unk_48h: u32,
    pub unk_4ch: u32,
    pub junction_refs_ptr: u64,
    pub junction_refs_count0: u16,
    pub junction_refs_count1: u16,
    pub unk_5ch: u32,
    pub junctions_count: u32,
    pub junction_heightmap_bytes_count: u32,
    pub unk_68h: u32,
    pub unk_6ch: u32,

    pub nodes: Vec<Node>,
    pub links: Vec<NodeLink>,
    pub junctions: Vec<NodeJunction>,
    pub junction_heightmap_bytes: Vec<u8>,
    pub junction_refs: Vec<NodeJunctionRef>,
}

impl ResRead for NodeDictionary {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        let r = c.reader();
        let mut d = NodeDictionary {
            base: c.read()?,
            ..Default::default()
        };
        d.nodes_pointer = c.u64()?;
        d.nodes_count = c.u32()?;
        d.nodes_count_vehicle = c.u32()?;
        d.nodes_count_ped = c.u32()?;
        d.unk_24h = c.u32()?;
        d.links_ptr = c.u64()?;
        d.links_count = c.u32()?;
        d.unk_34h = c.u32()?;
        d.junctions_ptr = c.u64()?;
        d.junction_heightmap_bytes_ptr = c.u64()?;
        d.unk_48h = c.u32()?;
        d.unk_4ch = c.u32()?;
        d.junction_refs_ptr = c.u64()?;
        d.junction_refs_count0 = c.u16()?;
        d.junction_refs_count1 = c.u16()?;
        d.unk_5ch = c.u32()?;
        d.junctions_count = c.u32()?;
        d.junction_heightmap_bytes_count = c.u32()?;
        d.unk_68h = c.u32()?;
        d.unk_6ch = c.u32()?;

        d.nodes = r.read_array(d.nodes_pointer, d.nodes_count as usize)?;
        d.links = r.read_array(d.links_ptr, d.links_count as usize)?;
        d.junctions = r.read_array(d.junctions_ptr, d.junctions_count as usize)?;
        d.junction_heightmap_bytes = r.bytes(
            d.junction_heightmap_bytes_ptr,
            d.junction_heightmap_bytes_count as usize,
        )?;
        d.junction_refs = r.read_array(d.junction_refs_ptr, d.junction_refs_count1 as usize)?;
        Ok(d)
    }
}

/// Speed class of a node (`(LinkCountUnk >> 1) & 3`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum YndNodeSpeed {
    Slow = 0,
    Normal = 1,
    Fast = 2,
    Faster = 3,
}

/// Special node type (`Flags1 >> 3`), C# `YndNodeSpecialType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum YndNodeSpecialType {
    None,
    ParkingSpace,
    PedNodeRoadCrossing,
    PedNodeAssistedMovement,
    TrafficLightJunctionStop,
    StopSign,
    Caution,
    PedRoadCrossingNoWait,
    EmergencyVehiclesOnly,
    OffRoadJunction,
    /// Any value not named in the C# enum.
    Other(u8),
}

impl YndNodeSpecialType {
    /// Convert from the raw 5-bit value.
    pub fn from_raw(v: u8) -> Self {
        match v {
            0 => Self::None,
            2 => Self::ParkingSpace,
            10 => Self::PedNodeRoadCrossing,
            14 => Self::PedNodeAssistedMovement,
            15 => Self::TrafficLightJunctionStop,
            16 => Self::StopSign,
            17 => Self::Caution,
            18 => Self::PedRoadCrossingNoWait,
            19 => Self::EmergencyVehiclesOnly,
            20 => Self::OffRoadJunction,
            o => Self::Other(o),
        }
    }
    /// True for the ped node types (10, 14, 18).
    pub fn is_ped_node(self) -> bool {
        matches!(
            self,
            Self::PedNodeRoadCrossing | Self::PedNodeAssistedMovement | Self::PedRoadCrossingNoWait
        )
    }
}

/// A path node with decoded position and its links (C# `YndNode`).
#[derive(Clone, Debug, Default)]
pub struct YndNode {
    /// Raw node record.
    pub raw: Node,
    /// World position.
    pub position: Vec3,
    /// Number of links.
    pub link_count: usize,
    /// Low 3 bits of the link count byte.
    pub link_count_unk: u8,
    /// The node's own links (slice of the file link array).
    pub links: Vec<NodeLink>,
    /// Index into [`YndFile::junctions`] if this node has a junction.
    pub junction: Option<usize>,
}

impl YndNode {
    /// Area id of the node.
    pub fn area_id(&self) -> u16 {
        self.raw.area_id
    }
    /// Node id inside the area.
    pub fn node_id(&self) -> u16 {
        self.raw.node_id
    }
    /// Speed class.
    pub fn speed(&self) -> YndNodeSpeed {
        match (self.link_count_unk >> 1) & 3 {
            0 => YndNodeSpeed::Slow,
            1 => YndNodeSpeed::Normal,
            2 => YndNodeSpeed::Fast,
            _ => YndNodeSpeed::Faster,
        }
    }
    /// Off-road flag (`Flags0 & 8`).
    pub fn off_road(&self) -> bool {
        self.raw.flags0 & 8 > 0
    }
    /// No big vehicles (`Flags0 & 32`).
    pub fn no_big_vehicles(&self) -> bool {
        self.raw.flags0 & 32 > 0
    }
    /// Cannot go left (`Flags0 & 128`).
    pub fn cannot_go_left(&self) -> bool {
        self.raw.flags0 & 128 > 0
    }
    /// Slip road (`Flags1 & 1`).
    pub fn slip_road(&self) -> bool {
        self.raw.flags1 & 1 > 0
    }
    /// Indicate keep left (`Flags1 & 2`).
    pub fn indicate_keep_left(&self) -> bool {
        self.raw.flags1 & 2 > 0
    }
    /// Indicate keep right (`Flags1 & 4`).
    pub fn indicate_keep_right(&self) -> bool {
        self.raw.flags1 & 4 > 0
    }
    /// Left turns only (`Flags1 & 128`).
    pub fn left_turns_only(&self) -> bool {
        self.raw.flags1 & 128 > 0
    }
    /// Special node type (`Flags1 >> 3`).
    pub fn special(&self) -> YndNodeSpecialType {
        YndNodeSpecialType::from_raw(self.raw.flags1 >> 3)
    }
    /// True for ped nodes.
    pub fn is_ped_node(&self) -> bool {
        self.special().is_ped_node()
    }
    /// No GPS (`Flags2 & 1`).
    pub fn no_gps(&self) -> bool {
        self.raw.flags2 & 1 > 0
    }
    /// Junction flag (`Flags2 & 4`).
    pub fn is_junction(&self) -> bool {
        self.raw.flags2 & 4 > 0
    }
    /// Highway (`Flags2 & 64`).
    pub fn highway(&self) -> bool {
        self.raw.flags2 & 64 > 0
    }
    /// `Flags2 & 128`.
    pub fn is_disabled_unk0(&self) -> bool {
        self.raw.flags2 & 128 > 0
    }
    /// `Flags2 & 16`.
    pub fn is_disabled_unk1(&self) -> bool {
        self.raw.flags2 & 16 > 0
    }
    /// Tunnel (`Flags3 & 1`).
    pub fn tunnel(&self) -> bool {
        self.raw.flags3 & 1 > 0
    }
    /// 7-bit heuristic value (`Flags3 >> 1`).
    pub fn heuristic_value(&self) -> u8 {
        self.raw.flags3 >> 1
    }
    /// Density (`Flags4 & 15`).
    pub fn density(&self) -> u8 {
        self.raw.flags4 & 15
    }
    /// Dead-endness (`Flags4 & 112`).
    pub fn dead_endness(&self) -> u8 {
        self.raw.flags4 & 112
    }
    /// Editor display colour (RGBA), as C# `YndNode.GetColour`.
    pub fn colour(&self) -> [f32; 4] {
        if self.is_disabled_unk0() || self.is_disabled_unk1() {
            return [1.0, 0.0, 0.0, 0.5];
        }
        if self.is_ped_node() {
            return [1.0, 0.0, 1.0, 0.5];
        }
        if self.tunnel() {
            return [0.3, 0.3, 0.3, 0.5];
        }
        [
            self.link_count_unk as f32 / 7.0,
            self.raw.flags0 as f32 / 255.0,
            self.raw.flags1 as f32 / 255.0,
            0.5,
        ]
    }
}

/// Heightmap of a junction (C# `YndJunctionHeightmap`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct YndJunctionHeightmap {
    /// Width.
    pub count_x: usize,
    /// Height (number of rows).
    pub count_y: usize,
    /// Row-major rows of `count_x` values.
    pub rows: Vec<Vec<u8>>,
}

impl YndJunctionHeightmap {
    /// Extract this junction's heightmap from the shared byte array. Returns an
    /// empty heightmap (rows empty) when out of range, like C#.
    pub fn new(data: &[u8], junc: &NodeJunction) -> Self {
        let start = junc.heightmap_ptr as usize;
        let cx = junc.heightmap_dim_x as usize;
        let cy = junc.heightmap_dim_y as usize;
        let mut hm = Self {
            count_x: cx,
            count_y: cy,
            rows: Vec::new(),
        };
        if start + cx * cy > data.len() {
            return hm;
        }
        hm.rows = (0..cy)
            .map(|y| data[start + y * cx..start + (y + 1) * cx].to_vec())
            .collect();
        hm
    }
    /// Flatten to bytes (row-major).
    pub fn to_bytes(&self) -> Vec<u8> {
        self.rows.iter().flatten().copied().collect()
    }
    /// Text form: one row per line, values zero-padded to 3 digits separated by spaces.
    pub fn to_data_string(&self) -> String {
        let mut s = String::new();
        for row in &self.rows {
            let line: Vec<String> = row.iter().map(|v| format!("{v:03}")).collect();
            s.push_str(&line.join(" "));
            s.push('\n');
        }
        s
    }
}

/// A junction with its reference and heightmap (C# `YndJunction`).
#[derive(Clone, Debug, Default)]
pub struct YndJunction {
    /// Raw junction record.
    pub raw: NodeJunction,
    /// The node reference of this junction.
    pub ref_data: NodeJunctionRef,
    /// Junction heightmap.
    pub heightmap: YndJunctionHeightmap,
}

/// A loaded YND file.
#[derive(Clone, Debug, Default)]
pub struct YndFile {
    /// The raw resource root.
    pub node_dictionary: NodeDictionary,
    /// Nodes with decoded positions and links.
    pub nodes: Vec<YndNode>,
    /// All links of the file (as in the dictionary).
    pub links: Vec<NodeLink>,
    /// Junctions (one per valid junction reference).
    pub junctions: Vec<YndJunction>,
    /// `(x, y, z, 1)` of every node, for GPU upload.
    pub node_positions: Vec<Vec4>,
    /// World bounding box of the cell.
    pub bb_min: Vec3,
    /// World bounding box of the cell.
    pub bb_max: Vec3,
    /// Cell X (0..32).
    pub cell_x: i32,
    /// Cell Y (0..32).
    pub cell_y: i32,
    /// C# `ShouldRecalculateIndices`: set after nodes were added/removed so saving renumbers the
    /// nodes (vehicle nodes first, ped nodes last).
    pub should_recalculate_indices: bool,
    /// C# `BuildStructsOnSave == false`: write [`Self::node_dictionary`] as it is (used for files
    /// created from XML).
    pub skip_build_structs: bool,
}

impl YndFile {
    /// Parse a YND resource. The cell is taken from the first node's area id;
    /// use [`Self::from_resource_named`] to take it from the file name instead.
    pub fn from_resource(res: &RawResource) -> Result<Self> {
        let r = ResourceReader::new(res);
        let dict: NodeDictionary = r.root().read()?;
        let mut f = Self::from_dictionary(dict);
        let area = f.nodes.first().map(|n| n.raw.area_id as i32).unwrap_or(0);
        f.set_area_id(area);
        Ok(f)
    }

    /// Parse a YND resource and derive the area id from a file name such as
    /// `nodes123.ynd` (as C# `Load`).
    pub fn from_resource_named(res: &RawResource, name: &str) -> Result<Self> {
        let mut f = Self::from_resource(res)?;
        f.set_area_id(area_id_from_name(name));
        Ok(f)
    }

    /// Build the node/junction structures from a dictionary
    /// (C# `InitNodesFromDictionary` + `UpdateAllNodePositions`).
    pub fn from_dictionary(dict: NodeDictionary) -> Self {
        let mut nodes: Vec<YndNode> = dict
            .nodes
            .iter()
            .map(|n| {
                let link_count = n.link_count();
                let start = n.link_id as usize;
                let links = dict
                    .links
                    .get(start..start + link_count)
                    .map(|s| s.to_vec())
                    .unwrap_or_default();
                YndNode {
                    raw: *n,
                    position: n.position(),
                    link_count,
                    link_count_unk: n.link_count_unk(),
                    links,
                    junction: None,
                }
            })
            .collect();

        let mut junctions = Vec::new();
        for jref in &dict.junction_refs {
            let Some(j) = dict.junctions.get(jref.junction_id as usize) else {
                continue;
            };
            let heightmap = YndJunctionHeightmap::new(&dict.junction_heightmap_bytes, j);
            let idx = junctions.len();
            junctions.push(YndJunction {
                raw: *j,
                ref_data: *jref,
                heightmap,
            });
            if let Some(n) = nodes.get_mut(jref.node_id as usize)
                && n.raw.area_id == jref.area_id
            {
                n.junction = Some(idx);
            }
        }

        let node_positions = nodes.iter().map(|n| n.position.extend(1.0)).collect();
        let links = dict.links.clone();
        Self {
            node_dictionary: dict,
            nodes,
            links,
            junctions,
            node_positions,
            bb_min: Vec3::ZERO,
            bb_max: Vec3::ZERO,
            cell_x: 0,
            cell_y: 0,
            should_recalculate_indices: false,
            skip_build_structs: false,
        }
    }

    /// Area id (`CellY * 32 + CellX`).
    pub fn area_id(&self) -> i32 {
        self.cell_y * 32 + self.cell_x
    }

    /// Set the cell from an area id and update the bounding box.
    pub fn set_area_id(&mut self, id: i32) {
        self.cell_x = id.rem_euclid(32);
        self.cell_y = id.div_euclid(32);
        self.update_bounding_box();
    }

    /// Recompute the bounding box from the cell (C# `UpdateBoundingBox`).
    pub fn update_bounding_box(&mut self) {
        let cellsize = Vec3::new(CELL_SIZE_XY, CELL_SIZE_XY, CELL_SIZE_Z);
        self.bb_min =
            CELL_CORNER + cellsize * Vec3::new(self.cell_x as f32, self.cell_y as f32, 0.0);
        self.bb_max = self.bb_min + cellsize;
    }

    /// World positions of all nodes.
    pub fn node_world_positions(&self) -> Vec<Vec3> {
        self.nodes.iter().map(|n| n.position).collect()
    }

    /// Resolve every link to a segment `(from, to)` using `resolve(area_id,
    /// node_id) -> Option<position>` for the link targets. Links whose target
    /// cannot be resolved are skipped. Use this with a lookup over all loaded
    /// YND files to draw links crossing cell borders.
    pub fn link_segments_with(
        &self,
        resolve: impl Fn(u16, u16) -> Option<Vec3>,
    ) -> Vec<(Vec3, Vec3)> {
        let mut out = Vec::new();
        for n in &self.nodes {
            for l in &n.links {
                if let Some(to) = resolve(l.area_id, l.node_id) {
                    out.push((n.position, to));
                }
            }
        }
        out
    }

    /// Link segments `(from, to)` for links that stay inside this file's area.
    pub fn link_segments(&self) -> Vec<(Vec3, Vec3)> {
        let area = self.nodes.first().map(|n| n.raw.area_id);
        self.link_segments_with(|a, n| {
            if Some(a) == area {
                self.nodes.get(n as usize).map(|t| t.position)
            } else {
                None
            }
        })
    }
}

/// Parse the area id from `nodesNNN.ynd` (C#: strip "nodes" and ".ynd", int parse, 0 on failure).
pub fn area_id_from_name(name: &str) -> i32 {
    let s = name.to_lowercase().replace("nodes", "").replace(".ynd", "");
    s.trim().parse().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_core::DataWriter;
    use cw_resource::test_resource;

    #[allow(clippy::too_many_arguments)]
    fn w_node(
        w: &mut DataWriter,
        area: u16,
        id: u16,
        link_id: u16,
        links: u8,
        x: i16,
        y: i16,
        z: i16,
        f1: u8,
    ) {
        for _ in 0..4 {
            w.u32(0);
        }
        w.u16(area);
        w.u16(id);
        w.u32(0x1234);
        w.u16(0);
        w.u16(link_id);
        w.i16(x);
        w.i16(y);
        w.u8(0);
        w.u8(f1);
        w.i16(z);
        w.u8(0);
        w.u8((links << 3) | 2);
        w.u8(0);
        w.u8(0);
    }

    fn build() -> RawResource {
        let mut w = DataWriter::new();
        // header: base (16) + fields up to 112
        w.u32(0);
        w.u32(0);
        w.u64(0);
        w.u64(0x5000_0100); // nodes
        w.u32(2);
        w.u32(2);
        w.u32(0);
        w.u32(0);
        w.u64(0x5000_0200); // links
        w.u32(1);
        w.u32(0);
        w.u64(0); // junctions
        w.u64(0); // heightmap bytes
        w.u32(1);
        w.u32(0);
        w.u64(0); // junction refs
        w.u16(0);
        w.u16(0);
        w.u32(0);
        w.u32(0);
        w.u32(0);
        w.u32(0);
        w.u32(0);
        assert_eq!(w.len(), 112);
        while w.len() < 0x100 {
            w.u8(0);
        }
        w_node(&mut w, 5, 0, 0, 1, 40, 80, 64, 10 << 3);
        w_node(&mut w, 5, 1, 1, 0, 400, 800, -32, 0);
        while w.len() < 0x200 {
            w.u8(0);
        }
        w.u16(5);
        w.u16(1);
        w.u8(1);
        w.u8(0);
        w.u8(0x20 | 0x04);
        w.u8(14);
        test_resource(w.into_inner(), vec![], 1)
    }

    #[test]
    fn parse_two_nodes_one_link() {
        let f = YndFile::from_resource(&build()).unwrap();
        assert_eq!(f.nodes.len(), 2);
        assert_eq!(f.links.len(), 1);
        assert_eq!(f.nodes[0].position, Vec3::new(10.0, 20.0, 2.0));
        assert_eq!(f.nodes[1].position, Vec3::new(100.0, 200.0, -1.0));
        assert_eq!(f.nodes[0].link_count, 1);
        assert_eq!(f.nodes[0].link_count_unk, 2);
        assert_eq!(f.nodes[0].speed(), YndNodeSpeed::Normal);
        assert_eq!(
            f.nodes[0].special(),
            YndNodeSpecialType::PedNodeRoadCrossing
        );
        assert!(f.nodes[0].is_ped_node());
        assert_eq!(f.nodes[1].link_count, 0);
        let l = f.nodes[0].links[0];
        assert_eq!((l.area_id, l.node_id, l.link_length), (5, 1, 14));
        assert_eq!(l.lane_count_forward(), 1);
        assert_eq!(l.lane_count_backward(), 1);
        assert!(l.is_two_way());
        assert!(l.gps_both_ways());
        let segs = f.link_segments();
        assert_eq!(
            segs,
            vec![(Vec3::new(10.0, 20.0, 2.0), Vec3::new(100.0, 200.0, -1.0))]
        );
        assert_eq!(f.node_positions[1], Vec4::new(100.0, 200.0, -1.0, 1.0));
    }

    #[test]
    fn area_and_bounds() {
        assert_eq!(area_id_from_name("nodes100.ynd"), 100);
        assert_eq!(area_id_from_name("junk.ynd"), 0);
        let f = YndFile::from_resource_named(&build(), "nodes35.ynd").unwrap();
        assert_eq!((f.cell_x, f.cell_y), (3, 1));
        assert_eq!(
            f.bb_min,
            Vec3::new(-8192.0 + 3.0 * 512.0, -8192.0 + 512.0, -2048.0)
        );
        assert_eq!(f.bb_max - f.bb_min, Vec3::new(512.0, 512.0, 4096.0));
    }

    #[test]
    fn heightmap_extraction() {
        let j = NodeJunction {
            heightmap_ptr: 2,
            heightmap_dim_x: 2,
            heightmap_dim_y: 2,
            ..Default::default()
        };
        let data = [9u8, 9, 1, 2, 3, 4];
        let hm = YndJunctionHeightmap::new(&data, &j);
        assert_eq!(hm.rows, vec![vec![1, 2], vec![3, 4]]);
        assert_eq!(hm.to_data_string(), "001 002\n003 004\n");
        let bad = YndJunctionHeightmap::new(&data[..4], &j);
        assert!(bad.rows.is_empty());
    }

    #[test]
    fn truncated_is_error_not_panic() {
        let mut res = build();
        res.system.truncate(0x110);
        assert!(YndFile::from_resource(&res).is_err());
    }
}
