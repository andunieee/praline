//! The NDEF messages of NFC tags (NFC Forum Type 4): the text a terminal offers on its tag, and the
//! file a token is written back to it as. The terminal's side is that of Numo, see
//! <https://github.com/cashubtc/Numo/blob/main/docs/NDEF_Payer_Side_Spec.md>.

/// The text of the first Text or URI record of an NDEF message, if it has one.
pub fn read_text(message: &[u8]) -> Option<String> {
    let mut rest = message;
    while !rest.is_empty() {
        let (record, after) = Record::parse(rest)?;
        // Well-known types (TNF 1) only.
        if record.tnf == 1 {
            match record.kind {
                b"T" => return text_payload(record.payload),
                b"U" => return uri_payload(record.payload),
                _ => {}
            }
        }
        if record.last {
            break;
        }
        rest = after;
    }
    None
}

/// The NDEF file holding `text` as one Text record in English: its length in two bytes, then the
/// message.
pub fn text_file(text: &str) -> Vec<u8> {
    let mut payload = vec![2, b'e', b'n'];
    payload.extend_from_slice(text.as_bytes());

    let mut message = Vec::with_capacity(payload.len() + 7);
    // Message begin and end, well-known type; short when the payload fits in a byte.
    match u8::try_from(payload.len()) {
        Ok(len) => message.extend_from_slice(&[0xD1, 1, len]),
        Err(_) => {
            message.extend_from_slice(&[0xC1, 1]);
            message.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        }
    }
    message.push(b'T');
    message.extend_from_slice(&payload);

    let mut file = (message.len() as u16).to_be_bytes().to_vec();
    file.extend_from_slice(&message);
    file
}

struct Record<'a> {
    tnf: u8,
    last: bool,
    kind: &'a [u8],
    payload: &'a [u8],
}

impl<'a> Record<'a> {
    /// The record at the start of `bytes`, and what follows it.
    fn parse(bytes: &'a [u8]) -> Option<(Self, &'a [u8])> {
        let (&header, rest) = bytes.split_first()?;
        let (&type_len, rest) = rest.split_first()?;
        let (payload_len, rest) = if header & 0x10 != 0 {
            let (&len, rest) = rest.split_first()?;
            (len as usize, rest)
        } else {
            let (len, rest) = rest.split_first_chunk::<4>()?;
            (u32::from_be_bytes(*len) as usize, rest)
        };
        let (id_len, rest) = if header & 0x08 != 0 {
            let (&len, rest) = rest.split_first()?;
            (len as usize, rest)
        } else {
            (0, rest)
        };
        let (kind, rest) = rest.split_at_checked(type_len as usize)?;
        let (_, rest) = rest.split_at_checked(id_len)?;
        let (payload, rest) = rest.split_at_checked(payload_len)?;
        let record = Record {
            tnf: header & 0x07,
            last: header & 0x40 != 0,
            kind,
            payload,
        };
        Some((record, rest))
    }
}

/// A Text record's payload: a status byte (UTF-16 if its top bit is set, then the length of the
/// language code), the language code, and the text.
fn text_payload(payload: &[u8]) -> Option<String> {
    let (&status, rest) = payload.split_first()?;
    let text = rest.get((status & 0x3F) as usize..)?;
    if status & 0x80 != 0 {
        let units: Vec<u16> = text
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16(&units).ok()
    } else {
        String::from_utf8(text.to_vec()).ok()
    }
}

/// A URI record's payload: the code of a prefix the URI is shortened by, then the rest of it.
fn uri_payload(payload: &[u8]) -> Option<String> {
    const PREFIXES: [&str; 36] = [
        "",
        "http://www.",
        "https://www.",
        "http://",
        "https://",
        "tel:",
        "mailto:",
        "ftp://anonymous:anonymous@",
        "ftp://ftp.",
        "ftps://",
        "sftp://",
        "smb://",
        "nfs://",
        "ftp://",
        "dav://",
        "news:",
        "telnet://",
        "imap:",
        "rtsp://",
        "urn:",
        "pop:",
        "sip:",
        "sips:",
        "tftp:",
        "btspp://",
        "btl2cap://",
        "btgoep://",
        "tcpobex://",
        "irdaobex://",
        "file://",
        "urn:epc:id:",
        "urn:epc:tag:",
        "urn:epc:pat:",
        "urn:epc:raw:",
        "urn:epc:",
        "urn:nfc:",
    ];
    let (&code, rest) = payload.split_first()?;
    let prefix = PREFIXES.get(code as usize).copied().unwrap_or("");
    Some(format!("{prefix}{}", std::str::from_utf8(rest).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trip() {
        for text in ["cashuBshort", &"cashuB".repeat(100)] {
            let file = text_file(text);
            let len = u16::from_be_bytes([file[0], file[1]]) as usize;
            assert_eq!(len, file.len() - 2);
            assert_eq!(read_text(&file[2..]).as_deref(), Some(text));
        }
    }

    #[test]
    fn uri_record() {
        // A URI record with the `https://` prefix.
        let mut message = vec![0xD1, 1, 12, b'U', 4];
        message.extend_from_slice(b"example.com");
        assert_eq!(read_text(&message).as_deref(), Some("https://example.com"));
    }

    #[test]
    fn skips_other_records() {
        // A MIME record first, then a Text record.
        let mut message = vec![0x92, 3, 1, b'a', b'/', b'b', 0];
        message.extend_from_slice(&text_file("creqA1")[2..]);
        message[7] &= !0x80;
        assert_eq!(read_text(&message).as_deref(), Some("creqA1"));
        assert_eq!(read_text(&[0xD1, 1, 9]), None);
    }
}
