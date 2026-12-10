//! I²C protocol decoder (roadmap B1): line level changes in, [`I2cEvent`]s
//! out, by the rules of NXP UM10204 §3.1: SDA falling while SCL is high is
//! START (repeated if no STOP came first), SDA rising while SCL is high is
//! STOP, data is sampled on SCL rising, MSB first, and the ninth bit is the
//! acknowledge (low = ACK). The first byte after a START is the address.
//!
//! Feed it levels decided with the Table 10 thresholds (high above
//! 0.7 VDD, low below 0.3 VDD), such as `slabvolt_components::i2c::I2cMonitor`'s
//! edges or a logic analyser channel pair.

use slabvolt_component_api::bus::i2c::{I2cEvent, I2cLine};

/// Streaming I²C decoder.
#[derive(Debug, Clone)]
pub struct I2cDecoder {
    scl: bool,
    sda: bool,
    in_transfer: bool,
    address_next: bool,
    shift: u8,
    n: u8,
}

impl Default for I2cDecoder {
    fn default() -> Self {
        Self::new(true, true)
    }
}

impl I2cDecoder {
    /// A decoder whose lines start at the given levels.
    pub fn new(scl: bool, sda: bool) -> Self {
        Self {
            scl,
            sda,
            in_transfer: false,
            address_next: false,
            shift: 0,
            n: 0,
        }
    }

    /// One level change. Returns the event it completes, if any.
    pub fn feed(&mut self, line: I2cLine, high: bool) -> Option<I2cEvent> {
        match line {
            I2cLine::Sda => {
                if self.sda == high {
                    return None;
                }
                self.sda = high;
                if !self.scl {
                    return None;
                }
                if high {
                    let was = std::mem::replace(&mut self.in_transfer, false);
                    was.then_some(I2cEvent::Stop)
                } else {
                    let repeated = std::mem::replace(&mut self.in_transfer, true);
                    self.address_next = true;
                    self.shift = 0;
                    self.n = 0;
                    Some(I2cEvent::Start { repeated })
                }
            }
            I2cLine::Scl => {
                if self.scl == high {
                    return None;
                }
                self.scl = high;
                if !high || !self.in_transfer {
                    return None;
                }
                if self.n < 8 {
                    self.shift = self.shift << 1 | u8::from(self.sda);
                    self.n += 1;
                    return None;
                }
                let ack = !self.sda;
                let byte = self.shift;
                self.shift = 0;
                self.n = 0;
                if std::mem::replace(&mut self.address_next, false) {
                    Some(I2cEvent::Address {
                        addr: byte >> 1,
                        read: byte & 1 != 0,
                        ack,
                    })
                } else {
                    Some(I2cEvent::Data { byte, ack })
                }
            }
        }
    }
}

/// Decode a whole capture (both lines idle high at the start).
pub fn decode(edges: impl IntoIterator<Item = (I2cLine, bool)>) -> Vec<I2cEvent> {
    let mut d = I2cDecoder::default();
    edges.into_iter().filter_map(|(l, h)| d.feed(l, h)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ideal waveform of one transfer: START, `bytes` with their ninth
    /// bits, STOP.
    fn wave(bytes: &[(u8, bool)]) -> Vec<(I2cLine, bool)> {
        use I2cLine::{Scl, Sda};
        let mut w = vec![(Sda, false), (Scl, false)];
        let mut sda = false;
        let mut put = |w: &mut Vec<(I2cLine, bool)>, bit: bool| {
            if bit != sda {
                w.push((Sda, bit));
                sda = bit;
            }
            w.push((Scl, true));
            w.push((Scl, false));
        };
        for &(b, ack) in bytes {
            for i in (0..8).rev() {
                put(&mut w, b >> i & 1 != 0);
            }
            put(&mut w, !ack);
        }
        if sda {
            w.push((Sda, false));
        }
        w.extend([(Scl, true), (Sda, true)]);
        w
    }

    #[test]
    fn decodes_a_write() {
        let ev = decode(wave(&[(0x50 << 1, true), (0x12, true), (0xFF, false)]));
        assert_eq!(
            ev,
            vec![
                I2cEvent::Start { repeated: false },
                I2cEvent::Address {
                    addr: 0x50,
                    read: false,
                    ack: true
                },
                I2cEvent::Data { byte: 0x12, ack: true },
                I2cEvent::Data { byte: 0xFF, ack: false },
                I2cEvent::Stop,
            ]
        );
    }

    #[test]
    fn sda_changes_while_scl_low_are_data_not_conditions() {
        // A target driving SDA between clocks must not look like START/STOP.
        let ev = decode(wave(&[(0xA1, false)]));
        assert_eq!(ev.len(), 3);
        assert_eq!(
            ev[1],
            I2cEvent::Address {
                addr: 0x50,
                read: true,
                ack: false
            }
        );
    }

    #[test]
    fn repeated_start_is_flagged() {
        let mut d = I2cDecoder::default();
        assert_eq!(d.feed(I2cLine::Sda, false), Some(I2cEvent::Start { repeated: false }));
        d.feed(I2cLine::Scl, false);
        d.feed(I2cLine::Sda, true);
        d.feed(I2cLine::Scl, true);
        assert_eq!(d.feed(I2cLine::Sda, false), Some(I2cEvent::Start { repeated: true }));
    }
}
