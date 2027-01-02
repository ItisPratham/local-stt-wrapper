//! The speech models tinyasr offers, and getting the ones that aren't on this Mac yet.
use std::{fs, io, path::{Path, PathBuf}, process::{Command, Stdio}, thread, time::Duration};

/// One file, for a few languages.
pub struct Model {
    file: &'static str,
    size: u64,            // packed (.gz), like the checksum
    sha256: &'static str,
    languages: &'static [(&'static str, &'static str)], // tinyasr's code, name
}

/// A language, or one way of writing or speaking it.
#[derive(Clone, Copy)]
pub struct Language {
    pub code: &'static str,
    pub name: &'static str,
    pub model: &'static Model,
}

/// The version of tinyasr the checksums are for. A later one may need a newer app.
const SOURCE: &str = "https://raw.githubusercontent.com/dkaraush/tinyasr/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/models/";

pub fn all() -> impl Iterator<Item = Language> {
    MODELS.iter().flat_map(|model| model.languages.iter().map(move |&(code, name)| Language { code, name, model }))
}

/// Where downloaded models and the user's word list are kept.
pub fn support_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Application Support/Dictate")
}

/// What comes with the app; the tinyasr folder when run with cargo.
pub fn bundled(file: &str) -> PathBuf {
    let inside = std::env::current_exe().unwrap_or_default().with_file_name("../Resources").join(file);
    // cargo says where the code is when it runs it; built in with env!, the path would name whoever built the app
    match std::env::var_os("CARGO_MANIFEST_DIR") {
        Some(code) if !inside.exists() => Path::new(&code).join("../tinyasr/models").join(file),
        _ => inside,
    }
}

impl Model {
    /// The unpacked file, if it is on this Mac.
    pub fn path(&self) -> Option<PathBuf> {
        [bundled(self.file), support_dir().join(self.file)].into_iter().find(|p| p.exists())
    }

    pub fn megabytes(&self) -> u64 {
        self.size.div_ceil(1_000_000)
    }

    /// Gets it from tinyasr's GitHub. `progress` is told the percentage.
    pub fn download(&self, progress: impl Fn(u64)) -> Result<(), String> {
        self.fetch(SOURCE, &support_dir(), progress)
    }

    fn fetch(&self, source: &str, dir: &Path, progress: impl Fn(u64)) -> Result<(), String> {
        let (packed, unpacked) = (dir.join("download.gz"), dir.join("download"));
        let get = || -> io::Result<()> {
            fs::create_dir_all(dir)?;
            // gives up after 30 s of (nearly) nothing
            let mut curl = Command::new("curl").args(["-sSfL", "--connect-timeout", "20", "--speed-time", "30", "--speed-limit", "1000", "-o"])
                .arg(&packed).arg(format!("{source}{}.gz", self.file)).stderr(Stdio::piped()).spawn()?;
            while curl.try_wait()?.is_none() {
                progress(fs::metadata(&packed).map_or(0, |m| m.len()) * 100 / self.size);
                thread::sleep(Duration::from_millis(250));
            }
            let curl = curl.wait_with_output()?;
            if !curl.status.success() {
                let error = String::from_utf8_lossy(&curl.stderr); // "curl: (6) Could not resolve host: ..."
                return Err(io::Error::other(error.split_once(") ").map_or(&*error, |(_, e)| e).trim()));
            }
            let sum = Command::new("shasum").args(["-a", "256"]).arg(&packed).output()?.stdout;
            if !sum.starts_with(self.sha256.as_bytes()) {
                return Err(io::Error::other("the file isn't the one expected"));
            }
            if !Command::new("gunzip").arg("-c").arg(&packed).stdout(fs::File::create(&unpacked)?).status()?.success() {
                return Err(io::Error::other("not enough space to unpack it"));
            }
            fs::rename(&unpacked, dir.join(self.file))
        };
        let result = get().map_err(|e| e.to_string());
        fs::remove_file(&packed).ok();
        fs::remove_file(&unpacked).ok();
        result
    }
}

/// English first: it comes with the app. Of a language's variants, the first is the default. Bengali is also in the
/// Gujarati file and English in several, but tinyasr publishes results for the ones listed here.
#[rustfmt::skip]
const MODELS: &[Model] = &[
    Model { file: "en-ru-uk.tzf", size: 33400935, sha256: "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53",
        languages: &[("en", "English"), ("ru", "Russian"), ("uk", "Ukrainian")] },
    Model { file: "en-es-it-pt.tzf", size: 32201841, sha256: "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20",
        languages: &[("es", "Spanish"), ("it", "Italian"), ("pt", "Portuguese")] },
    Model { file: "fr-de.tzf", size: 32274593, sha256: "bad824503ae2250abab9004e36e863746e540209e01200a2294314e185a6b226",
        languages: &[("fr", "French"), ("de", "German")] },
    Model { file: "hi-mr-ur.tzf", size: 31845599, sha256: "5f537351717b1770462a9d5b5c073e02a8f861b7610afcf517f7b7127cff3840",
        languages: &[("hi", "Hindi"), ("hi-Deva", "Hindi (Devanagari only)"), ("mr", "Marathi"), ("mr-Deva", "Marathi (Devanagari only)"), ("ur", "Urdu")] },
    Model { file: "zh.tzf", size: 37248441, sha256: "5c381dab6ed388ac485c957835e3fe0d67edaebf00c98163b0666dabab478eea",
        languages: &[("zh-Hans", "Chinese (Simplified)"), ("zh-Hant", "Chinese (Traditional)")] },
    Model { file: "yue.tzf", size: 39728127, sha256: "8e7cce5aed5c546930259bb7f0eb5073b72194c2a403775b5b30e00c32fec29e",
        languages: &[("yue", "Cantonese")] },
    Model { file: "ja.tzf", size: 38764152, sha256: "a45ae9ceefd835f445129186d305162ee40a2c7603b2c8bd762e4a51cbb303d7",
        languages: &[("ja", "Japanese"), ("ja-Hira", "Japanese (Hiragana)"), ("ja-Kana", "Japanese (Katakana)")] },
    Model { file: "ko.tzf", size: 37771646, sha256: "90628502ceb88b0d06f7d47a0d01f2a2c5be7ff5df940050c8a58837396a24f0",
        languages: &[("ko", "Korean")] },
    Model { file: "vi.tzf", size: 36794081, sha256: "3181dd5e2382c447fb09e204b90dd43f5cf93d44dab32ee20bb2b162cee139bb",
        languages: &[("vi", "Vietnamese")] },
    Model { file: "th-lo.tzf", size: 36804890, sha256: "eb8454822468b5d6b84846cd51ad92b1714278d435cefb818f8b43de68916e5c",
        languages: &[("th", "Thai"), ("lo", "Lao")] },
    Model { file: "id-ms.tzf", size: 31307751, sha256: "6182c427226c7ac59e92690fb86cde8414eba8ecb41af1d048bfb19d0e552756",
        languages: &[("id", "Indonesian"), ("ms", "Malay")] },
    Model { file: "en-km.tzf", size: 30127841, sha256: "3c967ecf85208ef859f8610084df306b844f01a82f072aeda1413f960774d590",
        languages: &[("km", "Khmer")] },
    Model { file: "my.tzf", size: 35838550, sha256: "d0deec7b8c745e5f66424c3b98e745d300b0c5f881372a040216dfcbdffda7ce",
        languages: &[("my", "Burmese")] },
    Model { file: "bn.tzf", size: 35834382, sha256: "acf676cdf33b97072f83224a5af7af105f1a4d86d7e448b6a4afc5d387cba791",
        languages: &[("bn", "Bengali")] },
    Model { file: "gu-bn-pa-si-or-as.tzf", size: 38290793, sha256: "5199fb8981ed019731d7baa1b078043607814b9c10ee76f0ef741a4583d9c83d",
        languages: &[("gu", "Gujarati"), ("pa", "Punjabi"), ("si", "Sinhala"), ("or", "Odia"), ("as", "Assamese")] },
    Model { file: "ta-te-kn-ml.tzf", size: 38749394, sha256: "650a602c38c3472f0edc7aed79419fa059dc1b8887dc2e49e2333503add04853",
        languages: &[("ta", "Tamil"), ("te", "Telugu"), ("kn", "Kannada"), ("ml", "Malayalam")] },
    Model { file: "ar.tzf", size: 31288207, sha256: "5fe1ead077de58c3ad899b9ca8f25bf64797872ca8f8a380d41a8ed927e8cbb4",
        languages: &[("ar", "Arabic"), ("ar-DZ", "Arabic (Algeria)"), ("ar-EG", "Arabic (Egypt)"), ("ar-Gulf", "Arabic (Gulf)"), ("ar-IQ", "Arabic (Iraq)"), ("ar-Levantine", "Arabic (Levant)"), ("ar-LY", "Arabic (Libya)"), ("ar-MR", "Arabic (Mauritania)"), ("ar-MA", "Arabic (Morocco)"), ("ar-SD", "Arabic (Sudan)"), ("ar-TN", "Arabic (Tunisia)"), ("ar-YE", "Arabic (Yemen)")] },
    Model { file: "fa.tzf", size: 35815700, sha256: "aaec798b1752cac92070a21f76ade1eb5773d118990345006f92891978a81514",
        languages: &[("fa", "Persian")] },
    Model { file: "he.tzf", size: 37799563, sha256: "dcda824d137c690816796803af6dfccaab82beb3a1d9387e446803b12aa2d365",
        languages: &[("he", "Hebrew")] },
    Model { file: "ku.tzf", size: 36787172, sha256: "9036cad19914bbdef6e57e75632c397bfea8a38fa2c247ac07098deb73e4b04a",
        languages: &[("ku-Kurmanji", "Kurdish (Kurmanji)"), ("ku-Sorani", "Kurdish (Sorani)")] },
    Model { file: "tr-az.tzf", size: 31313514, sha256: "84120b4649fa4d0d44888ef149d03cac9e4cdfd895d3dd17739f07cc63c85f67",
        languages: &[("tr", "Turkish"), ("az", "Azerbaijani")] },
    Model { file: "tk.tzf", size: 36778359, sha256: "17c8a03f92f6a80f3d20536fea81b685b8fe801f7b2226c767cf0f27fb27c967",
        languages: &[("tk", "Turkmen")] },
    Model { file: "uz.tzf", size: 34192850, sha256: "525696fb30a35ca5adb5615faec55553f451b9c2aa5401b33fa15bec2ae833b6",
        languages: &[("uz-Latn", "Uzbek (Latin)"), ("uz-Cyrl", "Uzbek (Cyrillic)"), ("uz-Latin-Russian", "Uzbek (Mixed)")] },
    Model { file: "kk-ky.tzf", size: 37766871, sha256: "8cebf29c2f128fbbeed46a93681f47303dc80d0418a723671ba56fe2c2da1f06",
        languages: &[("kk", "Kazakh"), ("ky", "Kyrgyz")] },
    Model { file: "tg.tzf", size: 36742404, sha256: "33eaf337b15c98673606e8865be06aa5847c329aed16fd623ac80cdf46592785",
        languages: &[("tg", "Tajik")] },
    Model { file: "tt-ba.tzf", size: 37754690, sha256: "ef115fb5378a2dfed47504c39383fb64a57561fdc417044e1732a2959b7feb7c",
        languages: &[("tt", "Tatar"), ("ba", "Bashkir")] },
    Model { file: "mn.tzf", size: 36715471, sha256: "4ad0c074a4996f2e7de27a96504b5967fb53dc218b1c701c7c7b34d87f50f295",
        languages: &[("mn", "Mongolian")] },
    Model { file: "ka-hy.tzf", size: 36813389, sha256: "28977ea8f4dae34968e1bc8f717dc8c34773fdbad97e5991c4fa369e22e5d73b",
        languages: &[("ka", "Georgian"), ("hy", "Armenian")] },
    Model { file: "am.tzf", size: 36730123, sha256: "51a75b6df8bdc1b1d220015c5a9849499dfe63b8e1c59b7e9d4fa5777f6bb827",
        languages: &[("am", "Amharic")] },
    Model { file: "pl-cs-sk.tzf", size: 31813790, sha256: "571550b959e5214de3d8426db75cf108eda63bb532795200c32f0838fbb91849",
        languages: &[("pl", "Polish"), ("cs", "Czech"), ("sk", "Slovak")] },
    Model { file: "bg-sr-hr-bs-sl-mk.tzf", size: 36792926, sha256: "633afa5ce0d5f8395bf340c40d74135e8c688e9039d7a29b2f3793ceb1fe55a9",
        languages: &[("bg", "Bulgarian"), ("sr", "Serbian (Cyrillic)"), ("sr_latn", "Serbian (Latin)"), ("hr", "Croatian"), ("bs", "Bosnian"), ("sl", "Slovenian"), ("mk", "Macedonian")] },
    Model { file: "be.tzf", size: 36771925, sha256: "550c75a2e67f7d9a8f9a294a30d174ea3d4e6823035ce7905581f034c406f744",
        languages: &[("be", "Belarusian")] },
    Model { file: "nl-sv-no-da-is-af.tzf", size: 38278216, sha256: "f3953e13b986071c11fc333ae6d9ca973fc0a67e9364fb5203e4ac7082e8d234",
        languages: &[("nl", "Dutch"), ("sv", "Swedish"), ("no-Bokmål", "Norwegian (Bokmål)"), ("no-Nynorsk", "Norwegian (Nynorsk)"), ("da", "Danish"), ("is", "Icelandic"), ("af", "Afrikaans")] },
    Model { file: "hu-fi-et.tzf", size: 37774766, sha256: "1a9748a89206e1dd0d34111d36e9c26e6ce81118da9258287601adcaaebca353",
        languages: &[("hu", "Hungarian"), ("fi", "Finnish"), ("et", "Estonian")] },
    Model { file: "ro-sq.tzf", size: 36809390, sha256: "3ded1e7a2330cf38ebabbf1521d90f91ab6f3c32fbf01be009910fc190546d91",
        languages: &[("ro", "Romanian"), ("sq", "Albanian")] },
    Model { file: "el.tzf", size: 35845004, sha256: "d3f8672c1908d2bcc34c92ee33b32ea89deea0c0e94559b923d5b4a7f3cc2361",
        languages: &[("el", "Greek")] },
    Model { file: "lt-lv.tzf", size: 36807639, sha256: "908d833e27a77289c20ff114b9567e45836d33eb7b79af037df649906b7d6991",
        languages: &[("lt", "Lithuanian"), ("lv", "Latvian")] },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_are_listed_once() {
        for (i, a) in all().enumerate() {
            assert!(all().skip(i + 1).all(|b| a.code != b.code && a.name != b.name), "{} twice", a.name);
            assert!(a.model.sha256.len() == 64 && a.model.file.ends_with(".tzf"), "{}", a.model.file);
        }
    }

    #[test]
    fn only_the_expected_file_is_kept() {
        let dir = std::env::temp_dir().join(format!("dictate-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("x.tzf"), "a model").unwrap();
        assert!(Command::new("gzip").arg(dir.join("x.tzf")).status().unwrap().success());
        let sum = Command::new("shasum").args(["-a", "256"]).arg(dir.join("x.tzf.gz")).output().unwrap().stdout;
        let sum: &'static str = String::from_utf8(sum[..64].to_vec()).unwrap().leak();
        let source = format!("file://{}/", dir.display());
        let model = |file, sha256| Model { file, size: 1, sha256, languages: &[] };

        let to = dir.join("good");
        model("x.tzf", sum).fetch(&source, &to, |_| {}).unwrap();
        assert_eq!(fs::read_to_string(to.join("x.tzf")).unwrap(), "a model");
        assert_eq!(fs::read_dir(&to).unwrap().count(), 1, "nothing else is left behind");

        for (file, sha256) in [("x.tzf", "0000"), ("missing.tzf", sum)] {
            let to = dir.join("bad");
            assert!(model(file, sha256).fetch(&source, &to, |_| {}).is_err());
            assert_eq!(fs::read_dir(&to).unwrap().count(), 0, "nothing is left behind");
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
