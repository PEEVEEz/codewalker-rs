//! Compiled shader files (`*.fxc`, port of the read side of `FxcFile.cs`).

use cw_core::{DataReader, Error, JenkIndex, Result, joaat_lower};

/// `"rgxe"` magic.
pub const FXC_MAGIC: u32 = 1702389618;

/// Shader stage in file order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FxcShaderType {
    /// 0.
    Vertex,
    /// 1.
    Pixel,
    /// 2.
    Compute,
    /// 3.
    Domain,
    /// 4.
    Geometry,
    /// 5.
    Hull,
}

impl FxcShaderType {
    /// From the group index.
    pub fn from_index(i: usize) -> Self {
        match i {
            0 => Self::Vertex,
            1 => Self::Pixel,
            2 => Self::Compute,
            3 => Self::Domain,
            4 => Self::Geometry,
            _ => Self::Hull,
        }
    }
    /// Name as in CodeWalker (`VertexShader`, ...).
    pub fn name(self) -> &'static str {
        match self {
            Self::Vertex => "VertexShader",
            Self::Pixel => "PixelShader",
            Self::Compute => "ComputeShader",
            Self::Domain => "DomainShader",
            Self::Geometry => "GeometryShader",
            Self::Hull => "HullShader",
        }
    }
    /// Short tag (`VS`, `PS`, ...).
    pub fn short(self) -> &'static str {
        match self {
            Self::Vertex => "VS",
            Self::Pixel => "PS",
            Self::Compute => "CS",
            Self::Domain => "DS",
            Self::Geometry => "GS",
            Self::Hull => "HS",
        }
    }
}

/// A preset parameter (`FxcPresetParam`).
#[derive(Clone, Debug, Default)]
pub struct FxcPresetParam {
    /// Name.
    pub name: String,
    /// Always 0.
    pub unused0: u8,
    /// Value.
    pub value: u32,
}

/// Reference to a cbuffer from a shader.
#[derive(Clone, Debug, Default)]
pub struct FxcShaderBufferRef {
    /// Buffer name.
    pub name: String,
    /// Slot.
    pub slot: u16,
}

/// A compiled shader (`FxcShader`).
#[derive(Clone, Debug)]
pub struct FxcShader {
    /// Stage.
    pub ty: FxcShaderType,
    /// File offset (informational).
    pub offset: u64,
    /// Offset by one byte (geometry shaders).
    pub offset_by1: bool,
    /// Name.
    pub name: String,
    /// Variable names.
    pub variables: Vec<String>,
    /// cbuffer references.
    pub buffers: Vec<FxcShaderBufferRef>,
    /// Shader model major.
    pub version_major: u8,
    /// Shader model minor.
    pub version_minor: u8,
    /// DXBC byte code.
    pub byte_code: Vec<u8>,
}

/// A group of shaders of one stage (`FxcShaderGroup`).
#[derive(Clone, Debug)]
pub struct FxcShaderGroup {
    /// Stage.
    pub ty: FxcShaderType,
    /// Count + 1.
    pub shader_count: u8,
    /// Offset by one byte.
    pub offset_by1: bool,
    /// Always "NULL".
    pub name: String,
    /// Unknown.
    pub unk1: u8,
    /// Unknown.
    pub unk2: u8,
    /// Unknown.
    pub unk3: u32,
    /// Shaders.
    pub shaders: Vec<FxcShader>,
}

/// A constant buffer (`FxcCBuffer`).
#[derive(Clone, Debug, Default)]
pub struct FxcCBuffer {
    /// Size in bytes.
    pub size: u32,
    /// Slots VS, PS, CS, DS, GS, HS.
    pub slots: [u16; 6],
    /// Name.
    pub name: String,
    /// Variables stored in this buffer (indices into [`FxcFile::all_variables`]).
    pub variables: Vec<usize>,
}

impl FxcCBuffer {
    /// Lowercase name hash.
    pub fn name_hash(&self) -> u32 {
        joaat_lower(&self.name)
    }
}

/// Variable type names (`FxcVariableType`).
pub fn variable_type_name(t: u8) -> String {
    match t {
        2 => "Float",
        3 => "Float2",
        4 => "Float3",
        5 => "Float4",
        6 => "Texture",
        7 => "Boolean",
        8 => "Float3x4",
        9 => "Float4x4",
        11 => "Int",
        14 => "Int4",
        15 => "Buffer",
        17 => "Unused1",
        18 => "Unused2",
        19 => "Unused3",
        20 => "Unused4",
        21 => "UAVBuffer",
        22 => "UAVTexture",
        o => return format!("Type{o}"),
    }
    .to_string()
}

/// Variable parameter value.
#[derive(Clone, Debug)]
pub enum FxcParamValue {
    /// Int.
    Int(i32),
    /// Float.
    Float(f32),
    /// String.
    String(String),
    /// Unknown type, nothing read.
    None,
}

/// A variable parameter (`FxcVariableParam`).
#[derive(Clone, Debug)]
pub struct FxcVariableParam {
    /// Name.
    pub name: String,
    /// Type byte.
    pub ty: u8,
    /// Value.
    pub value: FxcParamValue,
}

/// A shader variable (`FxcVariable`).
#[derive(Clone, Debug, Default)]
pub struct FxcVariable {
    /// Type (`FxcVariableType`).
    pub ty: u8,
    /// Array size.
    pub count: u8,
    /// Slot.
    pub slot: u8,
    /// Group.
    pub group: u8,
    /// Name 1.
    pub name1: String,
    /// Name 2.
    pub name2: String,
    /// Offset in the buffer.
    pub offset: u8,
    /// Variant.
    pub variant: u8,
    /// Hash of the owning cbuffer name.
    pub cbuffer_name: u32,
    /// Parameters.
    pub params: Vec<FxcVariableParam>,
    /// Default values (float types).
    pub values_f: Vec<f32>,
    /// Default values (int/bool/texture types).
    pub values_u: Vec<u32>,
}

impl FxcVariable {
    fn use_uint_values(&self) -> bool {
        matches!(self.ty, 11 | 14 | 7 | 6 | 15 | 22 | 21)
    }
    /// Type name.
    pub fn type_name(&self) -> String {
        variable_type_name(self.ty)
    }
}

/// A pass parameter.
#[derive(Clone, Debug, Default)]
pub struct FxcPassParam {
    /// Type.
    pub ty: u32,
    /// Value.
    pub value: u32,
}

/// A pass (`FxcPass`).
#[derive(Clone, Debug, Default)]
pub struct FxcPass {
    /// Shader indices (1 based): VS, PS, CS, DS, GS, HS.
    pub indices: [u8; 6],
    /// Parameters.
    pub params: Vec<FxcPassParam>,
    /// Shader names resolved from the indices.
    pub names: [Option<String>; 6],
}

/// A technique (`FxcTechnique`).
#[derive(Clone, Debug, Default)]
pub struct FxcTechnique {
    /// Name.
    pub name: String,
    /// Passes.
    pub passes: Vec<FxcPass>,
}

/// A parsed FXC file.
#[derive(Clone, Debug, Default)]
pub struct FxcFile {
    /// File name.
    pub name: String,
    /// Vertex type.
    pub vertex_type: u32,
    /// Preset parameters.
    pub preset_params: Vec<FxcPresetParam>,
    /// The 6 shader groups.
    pub shader_groups: Vec<FxcShaderGroup>,
    /// cbuffers (first list then second list).
    pub cbuffers: Vec<FxcCBuffer>,
    /// Number of cbuffers in the first list.
    pub cbuffers1_count: usize,
    /// All variables (first list then second list).
    pub all_variables: Vec<FxcVariable>,
    /// Number of variables in the first list.
    pub variables1_count: usize,
    /// Techniques.
    pub techniques: Vec<FxcTechnique>,
    /// Indices into `all_variables` of variables without a cbuffer.
    pub global_variables: Vec<usize>,
}

fn read_string(r: &mut DataReader<'_>) -> Result<String> {
    let sl = r.u8()? as usize;
    if sl == 0 {
        return Ok(String::new());
    }
    let b = r.bytes(sl)?;
    Ok(if sl > 1 {
        b[..sl - 1].iter().map(|&c| c as char).collect()
    } else {
        String::new()
    })
}

impl FxcShader {
    fn read(r: &mut DataReader<'_>, gindex: usize) -> Result<Self> {
        let ty = FxcShaderType::from_index(gindex);
        let offset = r.position() as u64;
        let mut offset_by1 = false;
        let mut name = read_string(r)?;
        if name.is_empty() {
            name = read_string(r)?;
            offset_by1 = true;
        }
        let vc = r.u8()?;
        let mut variables = Vec::new();
        for _ in 0..vc {
            variables.push(read_string(r)?);
        }
        let bc = r.u8()?;
        let mut buffers = Vec::new();
        for _ in 0..bc {
            buffers.push(FxcShaderBufferRef {
                name: read_string(r)?,
                slot: r.u16()?,
            });
        }
        if ty == FxcShaderType::Geometry {
            r.u8()?;
        }
        let datalen = r.u32()? as usize;
        let mut s = FxcShader {
            ty,
            offset,
            offset_by1,
            name,
            variables,
            buffers,
            version_major: 0,
            version_minor: 0,
            byte_code: Vec::new(),
        };
        if datalen > 0 {
            let pos = r.position();
            let magic = r.u32()?;
            if magic != 1128421444 {
                return Err(Error::invalid(format!(
                    "unexpected data at DXBC header in shader {}",
                    s.name
                )));
            }
            r.set_position(pos);
            s.byte_code = r.bytes(datalen)?.to_vec();
            if matches!(
                ty,
                FxcShaderType::Vertex | FxcShaderType::Pixel | FxcShaderType::Geometry
            ) {
                s.version_major = r.u8()?;
                s.version_minor = r.u8()?;
            }
        }
        Ok(s)
    }
}

impl FxcFile {
    /// Parse an FXC file.
    pub fn from_bytes(data: &[u8], name: &str) -> Result<Self> {
        let mut r = DataReader::new(data);
        let magic = r.u32()?;
        if magic != FXC_MAGIC {
            return Err(Error::BadMagic {
                expected: "rgxe",
                found: magic,
            });
        }
        let mut f = FxcFile {
            name: name.to_string(),
            vertex_type: r.u32()?,
            ..Default::default()
        };
        let pp = r.u8()?;
        for _ in 0..pp {
            f.preset_params.push(FxcPresetParam {
                name: read_string(&mut r)?,
                unused0: r.u8()?,
                value: r.u32()?,
            });
        }
        for gi in 0..6 {
            let mut shader_count = r.u8()?;
            let mut offset_by1 = false;
            if shader_count == 0 {
                shader_count = r.u8()?;
                offset_by1 = true;
            }
            let mut g = FxcShaderGroup {
                ty: FxcShaderType::from_index(gi),
                shader_count,
                offset_by1,
                name: read_string(&mut r)?,
                unk1: r.u8()?,
                unk2: r.u8()?,
                unk3: r.u32()?,
                shaders: Vec::new(),
            };
            for _ in 1..shader_count {
                g.shaders.push(FxcShader::read(&mut r, gi)?);
            }
            f.shader_groups.push(g);
        }
        let read_cbuf = |r: &mut DataReader<'_>| -> Result<FxcCBuffer> {
            let size = r.u32()?;
            let mut slots = [0u16; 6];
            for s in &mut slots {
                *s = r.u16()?;
            }
            let name = read_string(r)?;
            JenkIndex::global().ensure(&name.to_lowercase());
            Ok(FxcCBuffer {
                size,
                slots,
                name,
                variables: Vec::new(),
            })
        };
        let read_var = |r: &mut DataReader<'_>| -> Result<FxcVariable> {
            let mut v = FxcVariable {
                ty: r.u8()?,
                count: r.u8()?,
                slot: r.u8()?,
                group: r.u8()?,
                name1: read_string(r)?,
                name2: read_string(r)?,
                offset: r.u8()?,
                variant: r.u8()?,
                ..Default::default()
            };
            r.skip(2);
            v.cbuffer_name = r.u32()?;
            let pc = r.u8()?;
            for _ in 0..pc {
                let name = read_string(r)?;
                let ty = r.u8()?;
                let value = match ty {
                    0 => FxcParamValue::Int(r.i32()?),
                    1 => FxcParamValue::Float(r.f32()?),
                    2 => FxcParamValue::String(read_string(r)?),
                    _ => FxcParamValue::None,
                };
                v.params.push(FxcVariableParam { name, ty, value });
            }
            let vc = r.u8()?;
            for _ in 0..vc {
                if v.use_uint_values() {
                    v.values_u.push(r.u32()?);
                } else {
                    v.values_f.push(r.f32()?);
                }
            }
            Ok(v)
        };
        for list in 0..2 {
            let n = r.u8()?;
            for _ in 0..n {
                f.cbuffers.push(read_cbuf(&mut r)?);
            }
            if list == 0 {
                f.cbuffers1_count = f.cbuffers.len();
            }
            let n = r.u8()?;
            for _ in 0..n {
                f.all_variables.push(read_var(&mut r)?);
            }
            if list == 0 {
                f.variables1_count = f.all_variables.len();
            }
        }
        // distribute the variables over the cbuffers
        for (vi, v) in f.all_variables.iter().enumerate() {
            match f
                .cbuffers
                .iter_mut()
                .find(|c| c.name_hash() == v.cbuffer_name)
            {
                Some(c) => c.variables.push(vi),
                None => f.global_variables.push(vi),
            }
        }
        let tc = r.u8()?;
        for _ in 0..tc {
            let mut t = FxcTechnique {
                name: read_string(&mut r)?,
                passes: Vec::new(),
            };
            let pc = r.u8()?;
            for _ in 0..pc {
                let mut p = FxcPass::default();
                for i in &mut p.indices {
                    *i = r.u8()?;
                }
                let n = r.u8()?;
                for _ in 0..n {
                    p.params.push(FxcPassParam {
                        ty: r.u32()?,
                        value: r.u32()?,
                    });
                }
                for (gi, idx) in p.indices.iter().enumerate() {
                    p.names[gi] = (*idx as usize)
                        .checked_sub(1)
                        .and_then(|i| f.shader_groups.get(gi)?.shaders.get(i))
                        .map(|s| s.name.clone());
                }
                t.passes.push(p);
            }
            f.techniques.push(t);
        }
        Ok(f)
    }

    /// All shaders in file order.
    pub fn shaders(&self) -> impl Iterator<Item = &FxcShader> {
        self.shader_groups.iter().flat_map(|g| g.shaders.iter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_core::DataWriter;

    fn wstr(w: &mut DataWriter, s: &str) {
        if s.is_empty() {
            w.u8(0);
        } else {
            w.u8(s.len() as u8 + 1);
            w.bytes(s.as_bytes());
            w.u8(0);
        }
    }

    #[test]
    fn parse_minimal() {
        let mut w = DataWriter::new();
        w.u32(FXC_MAGIC);
        w.u32(89);
        w.u8(1);
        wstr(&mut w, "__rage_drawbucket");
        w.u8(0);
        w.u32(2);
        for gi in 0..6 {
            if gi == 0 {
                w.u8(2); // one shader
                wstr(&mut w, "NULL");
                w.u8(0);
                w.u8(0);
                w.u32(0);
                wstr(&mut w, "VS_main");
                w.u8(0); // variables
                w.u8(0); // buffers
                w.u32(8);
                w.bytes(b"DXBC1234");
                w.u8(5);
                w.u8(0);
            } else {
                w.u8(1);
                wstr(&mut w, "NULL");
                w.u8(0);
                w.u8(0);
                w.u32(0);
            }
        }
        w.u8(0);
        w.u8(0);
        w.u8(0);
        w.u8(0);
        w.u8(1); // technique
        wstr(&mut w, "draw");
        w.u8(1);
        w.bytes(&[1, 0, 0, 0, 0, 0]);
        w.u8(0);
        let f = FxcFile::from_bytes(&w.into_inner(), "test.fxc").unwrap();
        assert_eq!(f.preset_params[0].name, "__rage_drawbucket");
        assert_eq!(f.preset_params[0].value, 2);
        assert_eq!(f.shader_groups[0].shaders[0].name, "VS_main");
        assert_eq!(f.shader_groups[0].shaders[0].version_major, 5);
        assert_eq!(
            f.techniques[0].passes[0].names[0].as_deref(),
            Some("VS_main")
        );
        assert!(FxcFile::from_bytes(b"nope", "x").is_err());
    }
}
