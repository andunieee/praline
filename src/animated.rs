//! Animated QR codes: a text too long for one code, shown as a loop of BC-UR parts
//! (`ur:bytes/3-9/…`). Cashu wallets show long tokens this way (NUT-16), the text being a CBOR
//! byte string, as the reference `bc-ur` library makes it.

// Only Android scans, so elsewhere only the encoder is used.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]

/// The most bytes of the text one part carries, as the reference wallets show it.
const PART_BYTES: usize = 150;

/// The parts that show `text` as an animated code, to be shown in a loop. Each fragment comes
/// once alone, then once mixed into others, which makes up for frames the camera misses.
pub fn parts(text: &str) -> Vec<String> {
    let Ok(mut encoder) = ur::Encoder::bytes(&cbor(text.as_bytes()), PART_BYTES) else {
        return Vec::new();
    };
    let count = encoder.fragment_count() * 2;
    (0..count)
        // Capitals, which QR codes hold more compactly; parts read the same either way.
        .filter_map(|_| {
            encoder
                .next_part()
                .ok()
                .map(|part| part.to_ascii_uppercase())
        })
        .collect()
}

/// `data` as a CBOR byte string.
fn cbor(data: &[u8]) -> Vec<u8> {
    let len = data.len() as u64;
    let mut out = match len {
        0..=23 => vec![0x40 | len as u8],
        24..=0xff => vec![0x58, len as u8],
        0x100..=0xffff => [&[0x59][..], &(len as u16).to_be_bytes()].concat(),
        0x1_0000..=0xffff_ffff => [&[0x5a][..], &(len as u32).to_be_bytes()].concat(),
        _ => [&[0x5b][..], &len.to_be_bytes()].concat(),
    };
    out.extend_from_slice(data);
    out
}

/// What a scanned code adds up to.
#[derive(Debug, PartialEq)]
pub enum Assembled {
    /// A text: a code of its own, or the last part an animated code needed.
    Text(String),
    /// A part of an animated code, with how many of its parts are known so far.
    Part { known: usize, total: usize },
}

/// Puts animated codes together from their parts, in any order.
#[derive(Default)]
pub struct Assembler {
    decoder: ur::Decoder,
}

impl Assembler {
    /// Takes a scanned code. Parts that do not fit the code being assembled start a new one.
    pub fn receive(&mut self, contents: String) -> Assembled {
        if !contents
            .get(..3)
            .is_some_and(|s| s.eq_ignore_ascii_case("ur:"))
        {
            return Assembled::Text(contents);
        }
        let contents = contents.trim();
        if let Ok((ur::ur::Kind::SinglePart, message)) = ur::decode(contents) {
            return text(message).map_or(Assembled::Text(contents.to_owned()), Assembled::Text);
        }
        if self.decoder.receive(contents).is_err() {
            // Another code than the one being assembled, or one the previous parts got wrong.
            self.decoder = ur::Decoder::default();
            if self.decoder.receive(contents).is_err() {
                return Assembled::Text(contents.to_owned());
            }
        }
        if let Ok(Some(message)) = self.decoder.message() {
            self.decoder = ur::Decoder::default();
            if let Some(text) = text(message) {
                return Assembled::Text(text);
            }
            return Assembled::Part { known: 0, total: 0 };
        }
        Assembled::Part {
            known: self.decoder.resolved_fragment_count().unwrap_or(0),
            total: self.decoder.fragment_count(),
        }
    }

    /// Forgets the parts received so far.
    pub fn reset(&mut self) {
        self.decoder = ur::Decoder::default();
    }
}

/// The text in a `bytes` message: a CBOR byte string, or the bytes as they are.
fn text(message: Vec<u8>) -> Option<String> {
    let bytes = cbor_bytes(&message).unwrap_or(&message);
    String::from_utf8(bytes.to_vec()).ok()
}

/// The contents of `data` if it is exactly one CBOR byte string.
fn cbor_bytes(data: &[u8]) -> Option<&[u8]> {
    let (&head, rest) = data.split_first()?;
    if head >> 5 != 2 {
        return None;
    }
    let (len, rest) = match head & 0x1f {
        n @ 0..=23 => (u64::from(n), rest),
        n @ 24..=27 => {
            let width = 1usize << (n - 24);
            let (len, rest) = rest.split_at_checked(width)?;
            (len.iter().fold(0, |acc, &b| acc << 8 | u64::from(b)), rest)
        }
        _ => return None,
    };
    (usize::try_from(len).ok()? == rest.len()).then_some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "cashuBo2FteBtodHRwczovL3Rlc3RudXQuY2FzaHUuc3BhY2VhdWNzYXRhdIGiYWlIAJofKTJT5B5hcIOkYWEBYXN4QDdlZjg0ZDU4ZDNlNWYzMzRjNzQ0YmZiYmRmYmI0ZDZiODU2MzE3NDc0NmQ1ZjNlOTE2NmNlM2ZjYmVmYmIwZmZhY1ghAkzR8uTTE6P0aC2IFV4hZjuXK3fOkPxe1GCSnqhB9gDgYWSjYWVYIGu8FYGvoyAFv6qy2Uv0SikCXCq2FGT8pkS7bfPOUSq5YXNYIMXcmaJLHVvxdPNs5HcBC4hO3hMPXtEcCLsNkg1ydFamYXJYIIM4zxSFuK7wo1kAiZDGzsE4QmJE9pWqQUbuYpTRP9hj";

    #[test]
    fn plain_codes_pass_through() {
        let mut assembler = Assembler::default();
        assert_eq!(
            assembler.receive("lnbc1…".into()),
            Assembled::Text("lnbc1…".into())
        );
    }

    #[test]
    fn single_part() {
        let mut assembler = Assembler::default();
        let code = ur::encode(&cbor(TOKEN.as_bytes()), &ur::Type::Bytes);
        assert_eq!(assembler.receive(code), Assembled::Text(TOKEN.into()));
    }

    #[test]
    fn animated_out_of_order() {
        let message = cbor(TOKEN.as_bytes());
        let mut encoder = ur::Encoder::bytes(&message, 60).unwrap();
        let parts: Vec<String> = (0..40).map(|_| encoder.next_part().unwrap()).collect();
        let total = encoder.fragment_count();
        assert!(total > 3);

        let mut assembler = Assembler::default();
        // Another code's part first, as when the camera passes over it.
        let other = ur::Encoder::bytes(&cbor(b"something else entirely, and long"), 10)
            .unwrap()
            .next_part()
            .unwrap();
        assert!(matches!(assembler.receive(other), Assembled::Part { .. }));
        // Skip some and take the rest, the fountain parts making up for those missed.
        for part in parts.into_iter().skip(2).step_by(2) {
            match assembler.receive(part.to_uppercase()) {
                Assembled::Text(text) => {
                    assert_eq!(text, TOKEN);
                    return;
                }
                Assembled::Part { known, total: t } => {
                    assert_eq!(t, total);
                    assert!(known <= total);
                }
            }
        }
        panic!("never assembled");
    }

    #[test]
    fn cbor_lengths() {
        for len in [0, 23, 24, 255, 256, 65_535, 65_536] {
            let data = vec![7; len];
            assert_eq!(cbor_bytes(&cbor(&data)), Some(&data[..]), "{len}");
        }
    }

    #[test]
    fn own_parts_read_back() {
        let parts = parts(TOKEN);
        assert!(parts.len() > 2);
        assert!(parts.iter().all(|p| p.starts_with("UR:BYTES/")));
        let mut assembler = Assembler::default();
        let read = parts
            .into_iter()
            .map(|part| assembler.receive(part))
            .find(|a| matches!(a, Assembled::Text(_)));
        assert_eq!(read, Some(Assembled::Text(TOKEN.into())));
    }

    #[test]
    fn raw_bytes() {
        let mut encoder = ur::Encoder::bytes(TOKEN.as_bytes(), 80).unwrap();
        let mut assembler = Assembler::default();
        for _ in 0..40 {
            if let Assembled::Text(text) = assembler.receive(encoder.next_part().unwrap()) {
                assert_eq!(text, TOKEN);
                return;
            }
        }
        panic!("never assembled");
    }
}
