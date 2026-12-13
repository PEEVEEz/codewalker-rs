//! Vehicle recordings (`*.yvr`, port of `VehicleRecord.cs`).

use cw_core::glam::Vec3;
use cw_core::{RawResource, Result};
use cw_resource::{ListHeader, ResCursor, ResRead, ResourceFileBase, ResourceReader};

/// One recorded sample (`VehicleRecordEntry`, 32 bytes).
#[derive(Clone, Copy, Debug, Default)]
pub struct VehicleRecordEntry {
    /// Time in ms.
    pub time: u32,
    /// Velocity X (divide by 273.0583 for m/s).
    pub velocity_x: i16,
    /// Velocity Y.
    pub velocity_y: i16,
    /// Velocity Z.
    pub velocity_z: i16,
    /// Right vector X (divide by 127).
    pub right_x: i8,
    /// Right vector Y.
    pub right_y: i8,
    /// Right vector Z.
    pub right_z: i8,
    /// Forward vector X (divide by 127).
    pub forward_x: i8,
    /// Forward vector Y.
    pub forward_y: i8,
    /// Forward vector Z.
    pub forward_z: i8,
    /// Steering angle (divide by 20 for radians).
    pub steering_angle: i8,
    /// Gas pedal, -100 to 100.
    pub gas_pedal_power: i8,
    /// Brake pedal, 0 to 100.
    pub brake_pedal_power: i8,
    /// Handbrake used (0 or 1).
    pub handbrake_used: u8,
    /// Position.
    pub position: Vec3,
}

impl VehicleRecordEntry {
    /// Velocity in m/s.
    pub fn velocity(&self) -> Vec3 {
        Vec3::new(
            self.velocity_x as f32 / 273.0583,
            self.velocity_y as f32 / 273.0583,
            self.velocity_z as f32 / 273.0583,
        )
    }
    /// Forward vector.
    pub fn forward(&self) -> Vec3 {
        Vec3::new(
            self.forward_x as f32 / 127.0,
            self.forward_y as f32 / 127.0,
            self.forward_z as f32 / 127.0,
        )
    }
    /// Right vector.
    pub fn right(&self) -> Vec3 {
        Vec3::new(
            self.right_x as f32 / 127.0,
            self.right_y as f32 / 127.0,
            self.right_z as f32 / 127.0,
        )
    }
    /// Steering in radians.
    pub fn steering(&self) -> f32 {
        self.steering_angle as f32 / 20.0
    }
    /// Gas pedal, -1 to 1.
    pub fn gas_pedal(&self) -> f32 {
        self.gas_pedal_power as f32 / 100.0
    }
    /// Brake pedal, 0 to 1.
    pub fn brake_pedal(&self) -> f32 {
        self.brake_pedal_power as f32 / 100.0
    }
    /// Handbrake.
    pub fn handbrake(&self) -> bool {
        self.handbrake_used == 1
    }
}

impl ResRead for VehicleRecordEntry {
    fn read(c: &mut ResCursor<'_>) -> Result<Self> {
        Ok(Self {
            time: c.u32()?,
            velocity_x: c.i16()?,
            velocity_y: c.i16()?,
            velocity_z: c.i16()?,
            right_x: c.i8()?,
            right_y: c.i8()?,
            right_z: c.i8()?,
            forward_x: c.i8()?,
            forward_y: c.i8()?,
            forward_z: c.i8()?,
            steering_angle: c.i8()?,
            gas_pedal_power: c.i8()?,
            brake_pedal_power: c.i8()?,
            handbrake_used: c.u8()?,
            position: c.vec3()?,
        })
    }
}

/// A parsed YVR file (`VehicleRecordList`).
#[derive(Clone, Debug, Default)]
pub struct YvrFile {
    /// Entries.
    pub entries: Vec<VehicleRecordEntry>,
}

impl YvrFile {
    /// Parse a YVR resource.
    pub fn from_resource(res: &RawResource) -> Result<Self> {
        let r = ResourceReader::new(res);
        let mut c = r.root();
        let _base: ResourceFileBase = c.read()?;
        let list: ListHeader = c.read()?;
        let entries = if list.is_empty() {
            Vec::new()
        } else {
            list.items::<VehicleRecordEntry>(&r)?
        };
        Ok(Self { entries })
    }

    /// Duration in seconds.
    pub fn duration_seconds(&self) -> f32 {
        self.entries
            .last()
            .map(|e| e.time as f32 / 1000.0)
            .unwrap_or(0.0)
    }

    /// XML like `YvrXml.GetXml` (position, forward/right/velocity are written as raw values).
    pub fn to_xml(&self) -> String {
        let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        if self.entries.is_empty() {
            s.push_str("<VehicleRecordList />\n");
            return s;
        }
        s.push_str("<VehicleRecordList>\n");
        for e in &self.entries {
            s.push_str(&format!(
                "  <Item>\n    <Time value=\"{}\" />\n    <VelocityX value=\"{}\" />\n    <VelocityY value=\"{}\" />\n    <VelocityZ value=\"{}\" />\n    <RightX value=\"{}\" />\n    <RightY value=\"{}\" />\n    <RightZ value=\"{}\" />\n    <ForwardX value=\"{}\" />\n    <ForwardY value=\"{}\" />\n    <ForwardZ value=\"{}\" />\n    <SteeringAngle value=\"{}\" />\n    <GasPedalPower value=\"{}\" />\n    <BrakePedalPower value=\"{}\" />\n    <HandbrakeUsed value=\"{}\" />\n    <Position x=\"{}\" y=\"{}\" z=\"{}\" />\n  </Item>\n",
                e.time, e.velocity_x, e.velocity_y, e.velocity_z, e.right_x, e.right_y, e.right_z,
                e.forward_x, e.forward_y, e.forward_z, e.steering_angle, e.gas_pedal_power,
                e.brake_pedal_power, e.handbrake_used, e.position.x, e.position.y, e.position.z
            ));
        }
        s.push_str("</VehicleRecordList>\n");
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_core::DataWriter;

    #[test]
    fn parse_yvr() {
        // system segment: base (16) + list header (16) + 2 entries at 0x5000_0020
        let mut w = DataWriter::new();
        w.u32(0);
        w.u32(1);
        w.u64(0);
        w.u64(0x5000_0020);
        w.u16(2);
        w.u16(2);
        w.u32(0);
        for i in 0..2u32 {
            w.u32(i * 100);
            w.u16(273);
            w.u16(0);
            w.u16(0);
            w.bytes(&[127, 0, 0, 0, 127, 0, 20, 100, 0, 1]);
            w.f32(1.0 + i as f32);
            w.f32(2.0);
            w.f32(3.0);
        }
        let res = RawResource {
            version: 1,
            system: w.into_inner(),
            graphics: Vec::new(),
        };
        let y = YvrFile::from_resource(&res).unwrap();
        assert_eq!(y.entries.len(), 2);
        assert_eq!(y.entries[1].time, 100);
        assert!((y.entries[0].velocity().x - 1.0).abs() < 0.01);
        assert!(y.entries[0].handbrake());
        assert_eq!(y.entries[1].position.x, 2.0);
        assert!(y.to_xml().contains("<VehicleRecordList>"));
    }
}
