use super::*;

pub(super) struct Fixture(pub(super) PrivateDir);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.fixture());
    }
}

pub(super) fn bytes(file: &File) -> io::Result<Vec<u8>> {
    let n = file.metadata()?.len();
    if !(1..=CAP).contains(&n) {
        return Err(io::Error::other("fixture size"));
    }
    let mut bytes = vec![0; usize::try_from(n).map_err(io::Error::other)?];
    file.read_exact_at(&mut bytes, 0)?;
    Ok(bytes)
}

enum Sample {
    English,
    Mexico,
    Video,
}
async fn sample(kind: Sample) -> Result<File, Error> {
    let (src, codec, format) = match kind {
        Sample::Mexico => ("sine=f=610:r=48000:d=0.25", "ac3", "ac3"),
        Sample::English => ("sine=f=320:r=48000:d=0.25", "flac", "flac"),
        Sample::Video => ("color=c=gray:size=16x16:rate=10:d=0.3", "libvpx", "ivf"),
    };
    let sink = anon()?;
    let mut c = limited(Tool::FixtureAudio.path()?)?;
    c.args([
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-filter_threads",
        "1",
        "-threads",
        "1",
        "-f",
        "lavfi",
        "-i",
        src,
        "-threads",
        "1",
        "-c",
        codec,
        "-f",
        format,
    ])
    .arg(held(&sink));
    quiet(c).await?;
    Ok(sink)
}

pub(super) async fn make() -> Result<Fixture, Error> {
    let english = sample(Sample::English).await?;
    let spanish = sample(Sample::Mexico).await?;
    let video = sample(Sample::Video).await?;
    let master = anon()?;
    let mut c = limited(Tool::Muxer.path()?)?;
    c.args([
        "--quiet",
        "--date",
        header::EPOCH,
        "--disable-track-statistics-tags",
        "--track-order",
        "0:0,1:0,2:0",
        "-o",
    ])
    .arg(held(&master));
    for (f, lang, default) in [
        (&english, "0:en-GB", "0:1"),
        (&video, "0:zxx", "0:1"),
        (&spanish, "0:es-MX", "0:0"),
    ] {
        c.args([
            "--language",
            lang,
            "--default-track-flag",
            default,
            "--forced-display-flag",
            "0:0",
            "--commentary-flag",
            "0:0",
            "--hearing-impaired-flag",
            "0:0",
            "--visual-impaired-flag",
            "0:0",
            "--text-descriptions-flag",
            "0:0",
        ])
        .arg(held(f));
    }
    quiet(c).await?;
    // Stamp known IDs on the generated master BEFORE the input exists. Ordinals
    // used in fixture manufacturing never enter lowering or output comparison.
    let mut c = limited(Tool::Editor.path()?)?;
    c.arg("--quiet").arg(held(&master));
    for (selector, id) in [("track:a1", EN), ("track:v1", VID), ("track:a2", ES)] {
        c.args(["--edit", selector, "--set", &format!("track-uid={}", id.0)]);
    }
    quiet(c).await?;
    let fixture = Fixture(PrivateDir::new().map_err(|_| Error::Internal)?);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(fixture.0.fixture())
        .map_err(|_| Error::Internal)?;
    f.write_all(&bytes(&master).map_err(|_| Error::Input)?)
        .map_err(|_| Error::Internal)?;
    Ok(fixture)
}
