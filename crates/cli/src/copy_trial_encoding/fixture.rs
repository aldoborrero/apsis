//! Fabrication only: a tiny, never-reused named source (sealed by reopening
//! read-only before the assay). Every intermediate and codec output is anonymous.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Flavor {
    Ordinary,
    Auxiliary,
    Pq,
    DifferentTone,
    DifferentPicture,
}
pub(super) struct Specimen(PrivateDir);
// This type can be minted only for an internally fabricated source.
pub(super) struct Pin<'a>(PinnedFixture<'a>);
impl<'a> std::ops::Deref for Pin<'a> {
    type Target = PinnedFixture<'a>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl Drop for Specimen {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.fixture());
    }
}

/// Exact recipe checks (not classifications of arbitrary tracks).
pub(super) fn explicit_bits(p: &serde_json::Value) -> bool {
    [
        "forced_track",
        "flag_hearing_impaired",
        "flag_visual_impaired",
        "flag_text_descriptions",
        "flag_commentary",
    ]
    .iter()
    .all(|k| p[*k] == false)
        && p["enabled_track"] == true
}
pub(super) fn expected_video_keys(p: &serde_json::Value) -> bool {
    const EXPECTED: &[&str] = &[
        "codec_id",
        "codec_private_length",
        "color_range",
        "color_transfer_characteristics",
        "default_duration",
        "default_track",
        "display_dimensions",
        "display_unit",
        "enabled_track",
        "flag_commentary",
        "flag_hearing_impaired",
        "flag_original",
        "flag_text_descriptions",
        "flag_visual_impaired",
        "forced_track",
        "language",
        "language_ietf",
        "minimum_timestamp",
        "num_index_entries",
        "number",
        "pixel_dimensions",
        "uid",
    ];
    p.as_object()
        .is_some_and(|p| p.len() == EXPECTED.len() && EXPECTED.iter().all(|k| p.contains_key(*k)))
}

pub(super) fn bytes(f: &File) -> Vec<u8> {
    let n = f.metadata().unwrap().len();
    assert!((1..=CAP).contains(&n));
    let mut bytes = vec![0; usize::try_from(n).unwrap()];
    f.read_exact_at(&mut bytes, 0).unwrap();
    bytes
}

impl Specimen {
    pub(super) fn pin(&self) -> Result<Pin<'_>, Error> {
        PinnedFixture::open(&self.0).map(Pin)
    }
    async fn generate_streams(flavor: Flavor) -> Result<File, Error> {
        let raw = scratch()?;
        let mut gen_cmd = limited(Tool::FixtureAudio.path()?)?;
        gen_cmd
            .args([
                "-nostdin",
                "-y",
                "-v",
                "error",
                "-cpucount",
                "1",
                "-filter_threads",
                "1",
                "-filter_complex_threads",
                "1",
                "-f",
                "lavfi",
                "-i",
                if flavor == Flavor::DifferentPicture {
                    "color=c=black:size=64x64:rate=5:duration=1"
                } else {
                    "testsrc2=size=64x64:rate=5:duration=1"
                },
                "-f",
                "lavfi",
                "-i",
                if flavor == Flavor::DifferentTone {
                    "sine=frequency=700:sample_rate=48000:duration=1"
                } else {
                    "sine=frequency=300:sample_rate=48000:duration=1"
                },
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-c:v",
                "libvpx",
                "-threads:v",
                "1",
                "-c:a",
                "flac",
                "-threads:a",
                "1",
                "-f",
                "matroska",
            ])
            .arg(parent_fd(&raw));
        silent(gen_cmd).await?;
        Ok(raw)
    }

    pub(super) async fn new(flavor: Flavor) -> Result<Self, Error> {
        let me = Self(PrivateDir::new().map_err(|_| Error::Internal)?);
        let raw = Self::generate_streams(flavor).await?;
        let mut c = limited(Tool::Muxer.path()?)?;
        // Child accesses only this process's still-pinned private directory.
        let path = PathBuf::from(parent_fd(&me.0.dir)).join("fixture.mkv");
        c.args(["--quiet", "--output"]).arg(&path);
        let (mut chapters, mut blob, mut tags) = (scratch()?, scratch()?, scratch()?);
        if flavor == Flavor::Auxiliary {
            chapters
                .write_all(b"CHAPTER01=00:00:00.000\nCHAPTER01NAME=synthetic\n")
                .map_err(|_| Error::Internal)?;
            blob.write_all(b"synthetic-private-attachment")
                .map_err(|_| Error::Internal)?;
            tags.write_all(b"<Tags><Tag><Targets/><Simple><Name>LAB</Name><String>synthetic</String></Simple></Tag></Tags>").map_err(|_|Error::Internal)?;
            c.arg("--global-tags")
                .arg(parent_fd(&tags))
                .args(["--chapter-charset", "UTF-8", "--chapters"])
                .arg(parent_fd(&chapters))
                .args([
                    "--attachment-mime-type",
                    "application/octet-stream",
                    "--attachment-name",
                    "fixture.bin",
                    "--attach-file",
                ])
                .arg(parent_fd(&blob));
        } else {
            c.arg("--disable-track-statistics-tags");
        }
        c.args([
            "--no-global-tags",
            "--no-track-tags",
            "--language",
            "0:en",
            "--language",
            "1:es-MX",
            "--colour-transfer-characteristics",
            if flavor == Flavor::Pq { "0:16" } else { "0:1" },
        ]);
        for bit in [
            "--commentary-flag",
            "--hearing-impaired-flag",
            "--visual-impaired-flag",
            "--text-descriptions-flag",
        ] {
            c.args([bit, "0:0", bit, "1:0"]);
        }
        c.args(["--original-flag", "0:0"]).arg(parent_fd(&raw));
        silent(c).await?;
        // Fix independent oracle UIDs before pinning; never edit a pinned source.
        let mut uid = limited(Tool::Editor.path()?)?;
        uid.arg("--quiet").arg(path).args([
            "--edit",
            "track:v1",
            "--set",
            "track-uid=701",
            "--edit",
            "track:a1",
            "--set",
            "track-uid=709",
        ]);
        silent(uid).await?;
        Ok(me)
    }
}
