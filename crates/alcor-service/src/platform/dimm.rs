//! JEDEC memory module temperature decoders: DDR4 TSOD (JC42.4 / TSE2004av)
//! and DDR5 SPD5118 hub thermal sensor (JESD300-5).
//!
//! All functions are pure decoders of raw SMBus/I2C register values read
//! through PawnIO's `SmbusI801` and `SmbusPIIX4` modules.

/// Standard 7-bit SMBus base address for DDR4 TSOD sensors (`0x18..=0x1F`).
pub const DDR4_TSOD_ADDR_BASE: u8 = 0x18;
/// Standard 7-bit SMBus base address for DDR5 SPD5118 hubs (`0x50..=0x57`).
pub const DDR5_SPD5118_ADDR_BASE: u8 = 0x50;

/// DDR4 JC42.4 ambient temperature register index.
pub const DDR4_TSOD_REG_TEMP: u8 = 0x05;
/// DDR5 SPD5118 MR49 (temperature LSB) and MR50 (temperature MSB) registers.
pub const DDR5_SPD5118_REG_TEMP_LSB: u8 = 0x31;
pub const DDR5_SPD5118_REG_TEMP_MSB: u8 = 0x32;

/// Decoded DDR4 JC42.4 / TSE2004av temperature reading and thermal trip flags.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ddr4Thermal {
    /// Temperature in degrees Celsius (`0.0625 °C` resolution).
    pub celsius: f32,
    /// Bit 15: temperature is at or above `T_crit`.
    pub above_critical: bool,
    /// Bit 14: temperature is above `T_upper`.
    pub above_upper: bool,
    /// Bit 13: temperature is below `T_lower`.
    pub below_lower: bool,
}

/// Decodes the big-endian 16-bit ambient temperature register (`0x05`) of a
/// JEDEC JC42.4 / TSE2004av DDR4 DIMM thermal sensor.
///
/// Pass the value in logical register order (`(msb << 8) | lsb` where `msb` is
/// the first byte returned on SMBus).
pub fn decode_ddr4_tsod(be_register: u16) -> Option<Ddr4Thermal> {
    if be_register == 0xFFFF {
        return None;
    }
    let above_critical = be_register & (1 << 15) != 0;
    let above_upper = be_register & (1 << 14) != 0;
    let below_lower = be_register & (1 << 13) != 0;
    // Bits 12..=0 are a 13-bit two's-complement signed fixed-point number in 1/16 °C.
    let raw_signed = ((be_register as i16) << 3) >> 3;
    let celsius = f32::from(raw_signed) * 0.0625;
    (-40.0..=150.0).contains(&celsius).then_some(Ddr4Thermal {
        celsius,
        above_critical,
        above_upper,
        below_lower,
    })
}

/// Decodes a JEDEC JESD300-5 DDR5 SPD5118 hub temperature from MR49 (`lsb`)
/// and MR50 (`msb`) in `0.25 °C` steps.
///
/// SPD5118 stores a signed 11-bit value in bits `12..=2` (`bit 12` = sign,
/// bits `11..=4` = integer °C, bits `3..=2` = `0.25 °C` fraction; bits `1..=0`
/// are reserved).
pub fn decode_ddr5_spd5118_temp(lsb: u8, msb: u8) -> Option<f32> {
    // Per JESD300-5, MR50 bits 7..=5 and MR49 bits 1..=0 are reserved 0; nonzero bits
    // indicate unpopulated SMBus reads or bus noise.
    if (msb & 0xE0) != 0 || (lsb & 0x03) != 0 {
        return None;
    }
    let word = u16::from_le_bytes([lsb, msb]);
    let signed_quarters = (((word as i16) << 3) >> 5) as f32;
    let celsius = signed_quarters * 0.25;
    (-40.0..=150.0).contains(&celsius).then_some(celsius)
}

/// Decodes a DDR4 SPD DRAM manufacturer ID from bytes 350 (`lsb`, continuation count with parity)
/// and 351 (`msb`, manufacturer code) per JEDEC JESD21-C / JEP106.
pub fn decode_ddr4_spd_dram_vendor(byte_350: u8, byte_351: u8) -> Option<&'static str> {
    if (byte_350 == 0 && byte_351 == 0) || (byte_350 == 0xFF && byte_351 == 0xFF) {
        return None;
    }
    alcor_core::hardware::decode_jedec_vendor(byte_350 & 0x7F, byte_351)
}

/// Decodes a DDR5 SPD DRAM manufacturer ID from bytes 552 (`lsb`, continuation count)
/// and 553 (`msb`, manufacturer code) per JEDEC JESD400-5.
pub fn decode_ddr5_spd_dram_vendor(byte_552: u8, byte_553: u8) -> Option<&'static str> {
    if (byte_552 == 0 && byte_553 == 0) || (byte_552 == 0xFF && byte_553 == 0xFF) {
        return None;
    }
    alcor_core::hardware::decode_jedec_vendor(byte_552 & 0x7F, byte_553)
}

/// Detects Intel XMP 2.0 / 3.0 or AMD EXPO magic header signatures inside a raw SPD profile block.
///
/// DDR5 XMP 3.0 stores the version nibble (`0x30`) at byte offset `2`, whereas DDR4 XMP 2.0 stores
/// organization flags at offset `2` and the version nibble (`0x20`) at byte offset `3`.
pub fn detect_xmp_expo_signature(header: &[u8], is_ddr5: bool) -> Option<&'static str> {
    // DDR5 / DDR4 Intel XMP header magic: 0x0C 0x4A
    if header.len() >= 3 && header[0] == 0x0C && header[1] == 0x4A {
        if is_ddr5 {
            return match header[2] >> 4 {
                3 => Some("XMP 3.0"),
                2 => Some("XMP 2.0"),
                _ => Some("XMP"),
            };
        } else if header.len() >= 4 {
            return match header[3] >> 4 {
                2 => Some("XMP 2.0"),
                3 => Some("XMP 3.0"),
                _ => Some("XMP"),
            };
        } else {
            return Some("XMP");
        }
    }
    // DDR5 AMD EXPO header magic: ASCII "EXPO" (0x45 0x58 0x50 0x4F)
    if header.len() >= 4 && &header[..4] == b"EXPO" {
        return Some("EXPO");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ddr4_tsod_decodes_positive_negative_fractional_and_trip_flags() {
        // +42.5 C = 680 * 0.0625 = 0x02A8, with T_upper set (bit 14).
        let warm = decode_ddr4_tsod(0x42A8).unwrap();
        assert!((warm.celsius - 42.5).abs() < 1e-6);
        assert!(warm.above_upper);
        assert!(!warm.above_critical);

        // -10.25 C = -164 * 0.0625 -> 13-bit two's complement = 0x1F5C.
        let cold = decode_ddr4_tsod(0x1F5C).unwrap();
        assert!((cold.celsius - (-10.25)).abs() < 1e-6);
        assert!(!cold.above_upper);

        // Unpopulated SMBus slot reads 0xFFFF.
        assert_eq!(decode_ddr4_tsod(0xFFFF), None);
    }

    #[test]
    fn ddr5_spd5118_decodes_quarter_degree_positive_and_negative_temperatures() {
        // +45.75 C = 183 quarters -> shifted left by 2 = 732 = 0x02DC (lsb=0xDC, msb=0x02).
        let warm = decode_ddr5_spd5118_temp(0xDC, 0x02).unwrap();
        assert!((warm - 45.75).abs() < 1e-6);

        // -5.5 C = -22 quarters -> 11-bit two's complement 0x7EA << 2 = 0x1FA8 (lsb=0xA8, msb=0x1F).
        let cold = decode_ddr5_spd5118_temp(0xA8, 0x1F).unwrap();
        assert!((cold - (-5.5)).abs() < 1e-6);

        assert_eq!(decode_ddr5_spd5118_temp(0xFF, 0xFF), None);
        assert_eq!(decode_ddr5_spd5118_temp(0xFE, 0xFF), None);
        assert_eq!(decode_ddr5_spd5118_temp(0x01, 0x02), None);
    }

    #[test]
    fn xmp_and_expo_signatures_respect_ddr4_vs_ddr5_version_offsets() {
        // DDR4 XMP 2.0: byte 2 = org flags (0x33), byte 3 = version 2.0 (0x20).
        assert_eq!(detect_xmp_expo_signature(&[0x0C, 0x4A, 0x33, 0x20], false), Some("XMP 2.0"));
        // DDR5 XMP 3.0: byte 2 = version 3.0 (0x30).
        assert_eq!(detect_xmp_expo_signature(&[0x0C, 0x4A, 0x30, 0x00], true), Some("XMP 3.0"));
        assert_eq!(detect_xmp_expo_signature(b"EXPO", true), Some("EXPO"));
    }
}
