//! Chromium's logo in the engine's picture packs, and Oxbow's in its place.
//! Numbers differ between systems, so a picture is recognised by its contents.

/// Checksums of the round logo.
const ICONS: &[u64] = &[
    0x0b2b_4bfc_704d_c121,
    0x1516_c933_04e9_3856,
    0x164e_e9ae_d67f_e720,
    0x23e6_b2fe_b868_9783,
    0x3192_be22_1e03_3a8f,
    0x35df_1734_872f_37e7,
    0x4ab1_e8e1_98c4_345f,
    0x4b9d_10de_9e86_1069,
    0x50d7_3131_b016_aa41,
    0x85a5_a373_fdb5_968b,
    0x9734_4fe4_f5e4_2fb0,
    0xc4d1_ec31_efd8_8cc7,
    0xeafb_7c02_25b4_d4f7,
    0xf67a_f8c7_c62c_6a07,
    0xfb22_1f16_90c9_c5f8,
];

/// The logo with the name in dark letters.
const DARK_TEXT: &[u64] = &[
    0xbd04_b71a_7972_b81d,
    0x2266_3e92_446d_2451,
    0xd9a7_044a_51e6_53a8,
    0xbd8d_c6d1_7875_2837,
];

/// The logo with the name in light letters.
const LIGHT_TEXT: &[u64] = &[
    0xd014_1802_d81f_b5d6,
    0x2fe1_00a3_3193_9dfb,
    0x52fd_15ba_6960_9fcb,
    0x8859_72f9_f640_1fa3,
];

macro_rules! pictures {
    ($($width:literal $name:literal),* $(,)?) => {
        &[$(($width, include_bytes!(concat!("../logos/", $name, ".png")))),*]
    };
}

type Pictures = &'static [(u32, &'static [u8])];

const OUR_ICONS: Pictures = pictures![
    16 "icon-16", 24 "icon-24", 32 "icon-32",
    64 "icon-64", 128 "icon-128", 256 "icon-256",
];
const OUR_DARK_TEXT: Pictures = pictures![
    97 "name-97-dark-text", 171 "name-171-dark-text",
    194 "name-194-dark-text", 342 "name-342-dark-text",
];
const OUR_LIGHT_TEXT: Pictures = pictures![
    97 "name-97-light-text", 171 "name-171-light-text",
    194 "name-194-light-text", 342 "name-342-light-text",
];

/// Oxbow's picture of the same size, if `picture` is Chromium's logo.
pub fn replacement(picture: &[u8]) -> Option<&'static [u8]> {
    // The width in a PNG file's header.
    let width = u32::from_be_bytes(picture.get(16..20)?.try_into().ok()?);
    if !picture.starts_with(b"\x89PNG") {
        return None;
    }
    let sum = checksum(picture);
    let (_, ours) = [
        (ICONS, OUR_ICONS),
        (DARK_TEXT, OUR_DARK_TEXT),
        (LIGHT_TEXT, OUR_LIGHT_TEXT),
    ]
    .into_iter()
    .find(|(theirs, _)| theirs.contains(&sum))?;
    ours.iter().find(|(w, _)| *w == width).map(|(_, png)| *png)
}

/// FNV-1a, enough to tell a few thousand known files apart.
fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |sum, b| {
        (sum ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}
