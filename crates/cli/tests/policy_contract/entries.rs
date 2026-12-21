//! Finite EBML envelopes for the mocked probe tests, not decodable media.
pub(super) fn element(id: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    let len = u16::try_from(data.len()).unwrap();
    assert!(len < 0x3fff);
    out.extend((0x4000 | len).to_be_bytes());
    out.extend(data);
    out
}
pub(super) fn media(uid: u64, kind: u8, fields: &[Vec<u8>]) -> Vec<u8> {
    let mut entry = element(&[0x73, 0xc5], &uid.to_be_bytes());
    entry.extend(element(&[0xd7], &[3]));
    entry.extend(element(&[0x83], &[kind]));
    entry.extend(fields.concat());
    let mut segment = element(&[0x15, 0x49, 0xa9, 0x66], &[]);
    segment.extend(element(
        &[0x16, 0x54, 0xae, 0x6b],
        &element(&[0xae], &entry),
    ));
    segment.extend(element(&[0x1f, 0x43, 0xb6, 0x75], &[]));
    let mut doc = b"\x1a\x45\xdf\xa3\x8b\x42\x82\x88matroska".to_vec();
    doc.extend(element(&[0x18, 0x53, 0x80, 0x67], &segment));
    doc
}
