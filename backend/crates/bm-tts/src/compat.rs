//! Minimal copies of the `bm-core` helpers the TTS sidecar calls into.
//!
//! `bm-core` was removed from this workspace; these definitions are kept
//! faithful to the commit they came from so the sidecar's behaviour is unchanged.

pub(crate) mod util {
    //! Whether a string is speakable and the Vietnamese diacritic folding.

    pub(crate) fn has_speakable_content(s: &str) -> bool {
        s.chars().any(|c| c.is_alphanumeric())
    }

    fn fold_char(c: char) -> char {
        match c {
            'à' | 'á' | 'ạ' | 'ả' | 'ã' | 'â' | 'ầ' | 'ấ' | 'ậ' | 'ẩ' | 'ẫ' | 'ă' | 'ằ' | 'ắ'
            | 'ặ' | 'ẳ' | 'ẵ' => 'a',
            'À' | 'Á' | 'Ạ' | 'Ả' | 'Ã' | 'Â' | 'Ầ' | 'Ấ' | 'Ậ' | 'Ẩ' | 'Ẫ' | 'Ă' | 'Ằ' | 'Ắ'
            | 'Ặ' | 'Ẳ' | 'Ẵ' => 'a',
            'è' | 'é' | 'ẹ' | 'ẻ' | 'ẽ' | 'ê' | 'ề' | 'ế' | 'ệ' | 'ể' | 'ễ' => 'e',
            'È' | 'É' | 'Ẹ' | 'Ẻ' | 'Ẽ' | 'Ê' | 'Ề' | 'Ế' | 'Ệ' | 'Ể' | 'Ễ' => 'e',
            'ì' | 'í' | 'ị' | 'ỉ' | 'ĩ' => 'i',
            'Ì' | 'Í' | 'Ị' | 'Ỉ' | 'Ĩ' => 'i',
            'ò' | 'ó' | 'ọ' | 'ỏ' | 'õ' | 'ô' | 'ồ' | 'ố' | 'ộ' | 'ổ' | 'ỗ' | 'ơ' | 'ờ' | 'ớ'
            | 'ợ' | 'ở' | 'ỡ' => 'o',
            'Ò' | 'Ó' | 'Ọ' | 'Ỏ' | 'Õ' | 'Ô' | 'Ồ' | 'Ố' | 'Ộ' | 'Ổ' | 'Ỗ' | 'Ơ' | 'Ờ' | 'Ớ'
            | 'Ợ' | 'Ở' | 'Ỡ' => 'o',
            'ù' | 'ú' | 'ụ' | 'ủ' | 'ũ' | 'ư' | 'ừ' | 'ứ' | 'ự' | 'ử' | 'ữ' => 'u',
            'Ù' | 'Ú' | 'Ụ' | 'Ủ' | 'Ũ' | 'Ư' | 'Ừ' | 'Ứ' | 'Ự' | 'Ử' | 'Ữ' => 'u',
            'ỳ' | 'ý' | 'ỵ' | 'ỷ' | 'ỹ' => 'y',
            'Ỳ' | 'Ý' | 'Ỵ' | 'Ỷ' | 'Ỹ' => 'y',
            'đ' => 'd',
            'Đ' => 'd',
            c => c.to_ascii_lowercase(),
        }
    }

    pub(crate) fn fold(s: &str) -> String {
        s.chars().map(fold_char).collect()
    }
}

pub(crate) mod voices {
    //! Voice roster parsing and the shipped per-engine voice policies.

    use crate::compat::assemble::Mood;
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub(crate) struct VoiceInfo {
        pub key: String,
        pub name: String,
        pub label: String,
        pub gender: String,
        pub accent: String,
        pub language: String,
        pub style: String,
        pub pool_tags: Vec<String>,
        pub enrolled: bool,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub(crate) struct VoicePolicy {
        pub engine: String,
        pub male: Vec<String>,
        pub female: Vec<String>,
        pub neutral: Vec<String>,
        pub default_cast: Vec<(String, String)>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum LabelStyle {
        PresetFields,
        ReferenceClip,
    }

    fn label_style(engine: &str) -> LabelStyle {
        if engine == "chatterbox" {
            LabelStyle::ReferenceClip
        } else {
            LabelStyle::PresetFields
        }
    }

    fn default_language(engine: &str) -> &'static str {
        match engine {
            "pocket" | "chatterbox" => "en-US",
            _ => "vi-VN",
        }
    }

    fn gender_of(field: &str) -> &'static str {
        let f = field.to_lowercase();
        if f.contains("female") || f.contains("nữ") {
            "female"
        } else if f.contains("male") || f.contains("nam") {
            "male"
        } else if f.contains("neutral") || f.contains("trung tính") {
            "neutral"
        } else {
            "unknown"
        }
    }

    fn accent_of(field: &str) -> &'static str {
        let f = field.to_lowercase();
        if f.contains("bắc") || f.contains("bac") {
            "Northern"
        } else if f.contains("trung") {
            "Central"
        } else if f.contains("nam") {
            "South"
        } else {
            "unknown"
        }
    }

    fn split_label(label: &str) -> (String, Vec<String>) {
        for sep in ['—', '–'] {
            if let Some((name, rest)) = label.split_once(sep) {
                let fields = rest
                    .split('·')
                    .map(|f| f.trim().to_string())
                    .filter(|f| !f.is_empty())
                    .collect();
                return (name.trim().to_string(), fields);
            }
        }
        if let Some((name, rest)) = label.split_once(" - ") {
            let fields = rest
                .split('·')
                .map(|f| f.trim().to_string())
                .filter(|f| !f.is_empty())
                .collect();
            return (name.trim().to_string(), fields);
        }
        (label.trim().to_string(), Vec::new())
    }

    pub(crate) fn voice_name(label: &str) -> String {
        split_label(label).0
    }

    fn voice_from_label(label: &str, id: &str, engine: &str) -> VoiceInfo {
        let language = default_language(engine).to_string();
        if label_style(engine) == LabelStyle::ReferenceClip {
            let name = voice_name(label);
            let name = if name.is_empty() {
                id.to_string()
            } else {
                name
            };
            return VoiceInfo {
                key: String::new(),
                enrolled: true,
                name,
                label: String::new(),
                gender: "unknown".into(),
                accent: "unknown".into(),
                language,
                style: "reference clip".into(),
                pool_tags: Vec::new(),
            };
        }
        let (name, fields) = split_label(label);
        let name = if name.is_empty() {
            id.to_string()
        } else {
            name
        };
        let enrolled = label == id;
        let gender = fields.first().map(|f| gender_of(f)).unwrap_or("unknown");
        let accent = fields.get(1).map(|f| accent_of(f)).unwrap_or("unknown");
        let style = if fields.len() > 2 {
            fields[2..].join(" · ")
        } else {
            String::new()
        };
        VoiceInfo {
            key: String::new(),
            enrolled,
            name,
            label: String::new(),
            gender: gender.to_string(),
            accent: accent.to_string(),
            language,
            style,
            pool_tags: Vec::new(),
        }
    }

    pub(crate) fn voices_from_labels(engine: &str, labels: &[(String, String)]) -> Vec<VoiceInfo> {
        labels
            .iter()
            .map(|(label, id)| voice_from_label(label, id, engine))
            .collect()
    }

    const VIENEU_MALE: [&str; 12] = [
        "Minh Đức",
        "Phạm Tuyên",
        "Thái Sơn",
        "Xuân Vĩnh",
        "Thanh Bình",
        "Minh Triết",
        "Quang Sơn",
        "Đức Trí",
        "Adam",
        "Mạnh Dũng",
        "Minh Quân",
        "Anh Khôi",
    ];

    const VIENEU_FEMALE: [&str; 11] = [
        "Trúc Ly",
        "Ngọc Linh",
        "Đoan Trang",
        "Mai Anh",
        "Thục Đoan",
        "Thùy Dung",
        "Ngọc Trân",
        "Mỹ Duyên",
        "Quỳnh Anh",
        "Kim Thanh",
        "Ngọc Huyền",
    ];

    pub(crate) fn vieneu_policy() -> VoicePolicy {
        let male: Vec<String> = VIENEU_MALE.iter().map(|s| s.to_string()).collect();
        let female: Vec<String> = VIENEU_FEMALE.iter().map(|s| s.to_string()).collect();
        let neutral: Vec<String> = male.iter().chain(female.iter()).cloned().collect();
        VoicePolicy {
            engine: "vieneu".into(),
            neutral,
            male,
            female,
            default_cast: Vec::new(),
        }
    }

    #[cfg(feature = "pocket")]
    const POCKET_MALE: [&str; 10] = [
        "bill-boerst",
        "charles",
        "george",
        "jean",
        "javert",
        "marius",
        "michael",
        "paul",
        "peter-yearsley",
        "stuart-bell",
    ];

    #[cfg(feature = "pocket")]
    const POCKET_FEMALE: [&str; 11] = [
        "alba", "anna", "azelma", "cosette", "eponine", "eve", "fantine", "jane", "lola", "mary",
        "vera",
    ];

    #[cfg(feature = "pocket")]
    const POCKET_NEUTRAL: [&str; 1] = ["caro-davy"];

    #[cfg(feature = "pocket")]
    pub(crate) fn pocket_policy() -> VoicePolicy {
        VoicePolicy {
            engine: "pocket".into(),
            male: POCKET_MALE.iter().map(|s| s.to_string()).collect(),
            female: POCKET_FEMALE.iter().map(|s| s.to_string()).collect(),
            neutral: POCKET_NEUTRAL.iter().map(|s| s.to_string()).collect(),
            default_cast: Vec::new(),
        }
    }

    pub(crate) fn chatterbox_policy() -> VoicePolicy {
        VoicePolicy {
            engine: "chatterbox".into(),
            male: Vec::new(),
            female: Vec::new(),
            neutral: Vec::new(),
            default_cast: Vec::new(),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn expression(engine: &str, mood: &Mood) -> &'static [&'static str] {
        if engine != "chatterbox" {
            return &[];
        }
        match mood {
            Mood::Angry => &["[angry]"],
            Mood::Panicked => &["[fear]"],
            Mood::Surprised | Mood::Shocked => &["[surprised]"],
            Mood::Sarcastic | Mood::Ironic | Mood::Smug => &["[sarcastic]"],
            Mood::Excited | Mood::Happy => &["[happy]"],
            Mood::Grand => &["[dramatic]"],
            Mood::Reflective => &["[narration]"],
            Mood::Whispering => &["[whispering]"],
            _ => &[],
        }
    }
}

#[allow(dead_code)]
pub(crate) mod assemble {
    //! The acting-mood vocabulary the expression directives are keyed on.

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum Mood {
        Neutral,
        Calm,
        Reflective,
        Grand,
        Sarcastic,
        Ironic,
        Amused,
        Excited,
        Happy,
        Smug,
        Sad,
        Angry,
        Cold,
        Stern,
        Urgent,
        Surprised,
        Shocked,
        Gossipy,
        Panicked,
        Whispering,
        Other(String),
    }

    impl Mood {
        pub(crate) fn parse(raw: &str) -> Mood {
            let first = raw
                .split_whitespace()
                .next()
                .unwrap_or("neutral")
                .to_lowercase();
            let first = first.trim_matches(|c| c == ',' || c == '.');
            match first {
                "" | "flat" | "monotone" | "expository" | "narrative" | "matter-of-fact"
                | "mildly" | "observant" | "descriptive" | "indifferent" | "awkward"
                | "pragmatic" | "casual" | "neutral" => Mood::Neutral,
                "calm" | "serene" | "unconcerned" => Mood::Calm,
                "reflective" => Mood::Reflective,
                "grand" => Mood::Grand,
                "sarcastic" => Mood::Sarcastic,
                "ironic" => Mood::Ironic,
                "amused" => Mood::Amused,
                "excited" | "amazed" | "earnest" | "playful" | "pleading" | "warm"
                | "admiring" => Mood::Excited,
                "happy" => Mood::Happy,
                "smug" | "satisfied" | "self-satisfied" => Mood::Smug,
                "sad" | "helpless" | "resigned" | "subdued" | "pouting" => Mood::Sad,
                "angry" | "annoyed" => Mood::Angry,
                "cold" | "aloof" | "arrogant" | "strict" => Mood::Cold,
                "stern" => Mood::Stern,
                "urgent" | "hasty" => Mood::Urgent,
                "surprised" => Mood::Surprised,
                "shocked" => Mood::Shocked,
                "gossipy" => Mood::Gossipy,
                "panicked" | "panic" | "fear" | "fearful" | "terrified" | "scared" | "afraid" => {
                    Mood::Panicked
                }
                "whispering" | "whisper" => Mood::Whispering,
                other => Mood::Other(other.to_string()),
            }
        }
    }
}
