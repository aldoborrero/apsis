//! Fixed technical title emitted by the planner. Generate from facts only;
//! this is neither a title parser nor a configurable presentation template.

fn language_name(code: &str) -> String {
    match code {
        "eng" => "English",
        "spa" => "Spanish",
        "jpn" => "Japanese",
        "fre" => "French",
        "ger" => "German",
        "ita" => "Italian",
        "por" => "Portuguese",
        "chi" => "Chinese",
        "kor" => "Korean",
        "ara" => "Arabic",
        "rus" => "Russian",
        "dut" => "Dutch",
        other => return other.to_uppercase(),
    }
    .to_string()
}

fn channel_name(channels: u32) -> String {
    match channels {
        1 => "Mono".to_string(),
        2 => "Stereo".to_string(),
        6 => "5.1".to_string(),
        8 => "7.1".to_string(),
        n => format!("{n}ch"),
    }
}

pub(crate) fn track_title(language: &str, codec: &str, channels: u32) -> String {
    format!(
        "{} / {} / {}",
        language_name(language),
        codec.to_uppercase(),
        channel_name(channels)
    )
}
