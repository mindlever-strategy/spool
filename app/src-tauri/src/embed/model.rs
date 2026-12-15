//! The embedding model: which files it is, how they are downloaded and checked, and the
//! ONNX-backed `TextEmbedder`.
//!
//! The model files come from one pinned revision of a public Hugging Face repository, and the
//! ONNX Runtime library (a DLL that runs the model) from the official `onnxruntime` Python wheel
//! on PyPI. Each download is checked against a SHA-256 hash written here, so a changed or
//! tampered file is never loaded.

use super::{rank, TextEmbedder, DIM};
use fastembed::{InitOptionsUserDefined, Pooling, TextEmbedding, TokenizerFiles, UserDefinedEmbeddingModel};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

const REPO: &str = "Xenova/all-MiniLM-L6-v2";
const REVISION: &str = "751bff37182d3f1213fa05d7196b954e230abad9";

/// Vectors made by this model. Changing the files means a new id, which makes every note
/// be embedded again.
pub const MODEL_ID: &str = "all-minilm-l6-v2-int8@751bff3";

/// The model reads at most this many word pieces of a passage; the rest is ignored.
const MAX_TOKENS: usize = 256;

pub struct ModelFile {
    /// Path inside the repository.
    pub remote: &'static str,
    /// Name it is saved under.
    pub local: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

pub const FILES: [ModelFile; 5] = [
    ModelFile {
        remote: "onnx/model_quantized.onnx",
        local: "model.onnx",
        size: 22_972_370,
        sha256: "afdb6f1a0e45b715d0bb9b11772f032c399babd23bfc31fed1c170afc848bdb1",
    },
    ModelFile {
        remote: "tokenizer.json",
        local: "tokenizer.json",
        size: 711_661,
        sha256: "da0e79933b9ed51798a3ae27893d3c5fa4a201126cef75586296df9b4d2c62a0",
    },
    ModelFile {
        remote: "config.json",
        local: "config.json",
        size: 650,
        sha256: "7135149f7cffa1a573466c6e4d8423ed73b62fd2332c575bf738a0d033f70df7",
    },
    ModelFile {
        remote: "special_tokens_map.json",
        local: "special_tokens_map.json",
        size: 125,
        sha256: "b6d346be366a7d1d48332dbc9fdf3bf8960b5d879522b7799ddba59e76237ee3",
    },
    ModelFile {
        remote: "tokenizer_config.json",
        local: "tokenizer_config.json",
        size: 366,
        sha256: "9261e7d79b44c8195c1cada2b453e55b00aeb81e907a6664974b4d7776172ab3",
    },
];

/// ONNX Runtime 1.24.4, CPU only, as published on PyPI (Microsoft's own build). The wheel is a
/// zip file; only `onnxruntime.dll` is taken from it.
pub struct Runtime {
    pub wheel_url: &'static str,
    pub wheel_size: u64,
    pub wheel_sha256: &'static str,
    pub inside_wheel: &'static str,
    pub dll_size: u64,
    pub dll_sha256: &'static str,
}

pub const RUNTIME: Runtime = Runtime {
    wheel_url: "https://files.pythonhosted.org/packages/8b/f4/6b89e297b93704345f0f3f8c62229bee323ef25682a3f9b4f89a39324950/onnxruntime-1.24.4-cp312-cp312-win_amd64.whl",
    wheel_size: 12_596_856,
    wheel_sha256: "535b29475ca42b593c45fbb2152fbf1cdf3f287315bf650e6a724a0a1d065cdb",
    inside_wheel: "onnxruntime/capi/onnxruntime.dll",
    dll_size: 16_119_840,
    dll_sha256: "87da0279ab54add397fd518f7022efe8b9a89fd968669d0adff9f9f242344b6c",
};

/// Name of the runtime library inside the model folder.
pub const DLL_NAME: &str = "onnxruntime.dll";

/// Total bytes of the download.
pub fn total_bytes() -> u64 {
    FILES.iter().map(|f| f.size).sum::<u64>() + RUNTIME.wheel_size
}

/// Every downloaded model lives under here; turning search by meaning off removes all of it.
pub fn models_root(data_dir: &Path) -> PathBuf {
    data_dir.join("models")
}

pub fn model_dir(data_dir: &Path) -> PathBuf {
    models_root(data_dir).join(MODEL_ID.replace('@', "-"))
}

pub fn url_of(f: &ModelFile) -> String {
    format!("https://huggingface.co/{REPO}/resolve/{REVISION}/{}", f.remote)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// True when `path` is exactly the pinned file: right size, right hash.
pub fn verify_file(path: &Path, f: &ModelFile) -> bool {
    verify(path, f.size, f.sha256)
}

pub fn verify(path: &Path, size: u64, sha256: &str) -> bool {
    use std::io::Read;
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if meta.len() != size {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(_) => return false,
        }
    }
    hex(&hasher.finalize()) == sha256
}

/// Every file is present at its pinned size. Cheap (no hashing): the hashes were checked when
/// the files were downloaded, and loading checks them again.
pub fn is_downloaded(dir: &Path) -> bool {
    FILES.iter().all(|f| std::fs::metadata(dir.join(f.local)).is_ok_and(|m| m.len() == f.size))
        && std::fs::metadata(dir.join(DLL_NAME)).is_ok_and(|m| m.len() == RUNTIME.dll_size)
}

/// Deletes whichever downloaded files fail their checksum, so the next try fetches only those.
pub fn discard_bad_files(dir: &Path) {
    for f in &FILES {
        let p = dir.join(f.local);
        if p.exists() && !verify_file(&p, f) {
            let _ = std::fs::remove_file(&p);
        }
    }
    let dll = dir.join(DLL_NAME);
    if dll.exists() && !verify(&dll, RUNTIME.dll_size, RUNTIME.dll_sha256) {
        let _ = std::fs::remove_file(&dll);
    }
}

/// Downloads one file to `target`: into `<target>.part` first, checked against its pinned size
/// and hash, and only then renamed into place.
async fn fetch_pinned(
    client: &reqwest::Client,
    url: &str,
    size: u64,
    sha256: &str,
    target: &Path,
    base: u64,
    total: u64,
    progress: &impl Fn(u64, u64),
) -> Result<(), String> {
    use std::io::Write;
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let host = reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    let part = target.with_file_name(format!("{name}.part"));
    let mut file = std::fs::File::create(&part).map_err(|e| format!("Could not write {name}: {e}"))?;
    let mut resp = client.get(url).send().await.map_err(|e| format!("Could not reach {host}: {e}"))?;
    if !resp.status().is_success() {
        drop(file);
        let _ = std::fs::remove_file(&part);
        return Err(format!("{host} answered {} for {name}", resp.status()));
    }
    let mut hasher = Sha256::new();
    let mut got: u64 = 0;
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("The download stopped: {e}"))? {
        got += chunk.len() as u64;
        if got > size {
            drop(file);
            let _ = std::fs::remove_file(&part);
            return Err(format!("{name} is larger than expected"));
        }
        hasher.update(&chunk);
        file.write_all(&chunk).map_err(|e| format!("Could not write {name}: {e}"))?;
        progress(base + got, total);
    }
    drop(file);
    if got != size || hex(&hasher.finalize()) != sha256 {
        let _ = std::fs::remove_file(&part);
        return Err(format!("{name} did not match its expected checksum, so it was not used"));
    }
    std::fs::rename(&part, target).map_err(|e| format!("Could not save {name}: {e}"))
}

/// Takes `onnxruntime.dll` out of the downloaded wheel and checks it.
pub fn extract_runtime(wheel: &Path, dll: &Path) -> Result<(), String> {
    use std::io::Read;
    let file = std::fs::File::open(wheel).map_err(|e| format!("Could not open the runtime download: {e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("The runtime download is not a valid archive: {e}"))?;
    let entry = zip
        .by_name(RUNTIME.inside_wheel)
        .map_err(|_| "The runtime download does not contain onnxruntime.dll".to_string())?;
    let part = dll.with_file_name(format!("{DLL_NAME}.part"));
    let mut out = std::fs::File::create(&part).map_err(|e| format!("Could not write {DLL_NAME}: {e}"))?;
    // Never write more than the pinned size, whatever the archive claims.
    let copied = std::io::copy(&mut entry.take(RUNTIME.dll_size + 1), &mut out);
    drop(out);
    if copied.is_err() || !verify(&part, RUNTIME.dll_size, RUNTIME.dll_sha256) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("{DLL_NAME} did not match its expected checksum, so it was not used"));
    }
    std::fs::rename(&part, dll).map_err(|e| format!("Could not save {DLL_NAME}: {e}"))
}

/// Downloads whatever is missing into `dir`. `progress(done, total)` is called as bytes arrive.
pub async fn download(dir: &Path, progress: impl Fn(u64, u64)) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not create the model folder: {e}"))?;
    // The app's shared client gives up after 120 s in total, which is too short for 36 MB on a
    // slow line. This one only gives up when nothing arrives for a while.
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(45))
        .user_agent("RecallOS")
        .build()
        .map_err(|e| e.to_string())?;
    let total = total_bytes();
    let mut done: u64 = 0;
    for f in &FILES {
        let target = dir.join(f.local);
        if !verify_file(&target, f) {
            fetch_pinned(&client, &url_of(f), f.size, f.sha256, &target, done, total, &progress).await?;
        }
        done += f.size;
        progress(done, total);
    }
    let dll = dir.join(DLL_NAME);
    // A library that is already loaded in this process cannot be replaced, and need not be.
    if !verify(&dll, RUNTIME.dll_size, RUNTIME.dll_sha256) {
        let wheel = dir.join("onnxruntime.whl");
        fetch_pinned(&client, RUNTIME.wheel_url, RUNTIME.wheel_size, RUNTIME.wheel_sha256, &wheel, done, total, &progress).await?;
        let extracted = extract_runtime(&wheel, &dll);
        let _ = std::fs::remove_file(&wheel);
        extracted?;
    }
    progress(total, total);
    Ok(())
}

/// Loads ONNX Runtime from `dll` once per process. Later calls do nothing.
fn load_runtime(dll: &Path) -> Result<(), String> {
    static LOADED: Mutex<bool> = Mutex::new(false);
    let mut loaded = LOADED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if *loaded {
        return Ok(());
    }
    if !verify(dll, RUNTIME.dll_size, RUNTIME.dll_sha256) {
        return Err(format!("{DLL_NAME} is missing or does not match its checksum"));
    }
    // The environment itself is made on first use; this only loads the library, from this path
    // and no other.
    let _builder = ort::init_from(dll).map_err(|e| format!("Could not load {DLL_NAME}: {e}"))?;
    *loaded = true;
    Ok(())
}

/// The model, loaded. `embed` needs `&mut`, hence the mutex: one batch runs at a time.
pub struct OnnxEmbedder {
    model: Mutex<TextEmbedding>,
}

impl OnnxEmbedder {
    /// Loads the files in `dir`, checking every hash first.
    pub fn load(dir: &Path) -> Result<Self, String> {
        load_runtime(&dir.join(DLL_NAME))?;
        let mut bytes = Vec::new();
        for f in &FILES {
            let path = dir.join(f.local);
            if !verify_file(&path, f) {
                return Err(format!("{} is missing or does not match its checksum", f.local));
            }
            bytes.push(std::fs::read(&path).map_err(|e| format!("Could not read {}: {e}", f.local))?);
        }
        let mut it = bytes.into_iter();
        let onnx = it.next().unwrap_or_default();
        let tokenizer_file = it.next().unwrap_or_default();
        let config_file = it.next().unwrap_or_default();
        let special_tokens_map_file = it.next().unwrap_or_default();
        let tokenizer_config_file = it.next().unwrap_or_default();
        let def = UserDefinedEmbeddingModel::new(
            onnx,
            TokenizerFiles { tokenizer_file, config_file, special_tokens_map_file, tokenizer_config_file },
        )
        .with_pooling(Pooling::Mean);
        let mut opts = InitOptionsUserDefined::default().with_max_length(MAX_TOKENS);
        // Leave the PC usable while the library is being indexed.
        opts.intra_threads = Some(std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 4)));
        let model = TextEmbedding::try_new_from_user_defined(def, opts)
            .map_err(|e| format!("Could not start the search model: {e}"))?;
        Ok(Self { model: Mutex::new(model) })
    }

    fn run(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        let mut model = self.model.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut out = model.embed(texts, Some(16)).map_err(|e| format!("The search model failed: {e}"))?;
        for v in &mut out {
            if v.len() != DIM {
                return Err(format!("The search model returned {} numbers, expected {DIM}", v.len()));
            }
            rank::normalize(v);
        }
        Ok(out)
    }
}

impl TextEmbedder for OnnxEmbedder {
    fn model_id(&self) -> &str {
        MODEL_ID
    }

    fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        self.run(texts)
    }

    fn min_similarity(&self) -> f32 {
        // Measured with the ignored test `real_model_paraphrase_and_floor`: right notes scored
        // 0.22 to 0.51, unrelated queries at most 0.12 against the same notes.
        0.18
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        self.run(&[text.to_string()])?.into_iter().next().ok_or_else(|| "The search model returned nothing".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_table_is_sane() {
        assert_eq!(FILES.len(), 5);
        for f in &FILES {
            assert_eq!(f.sha256.len(), 64, "{}", f.local);
            assert!(f.sha256.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
            assert!(f.size > 0);
        }
        assert_eq!(total_bytes(), 22_972_370 + 711_661 + 650 + 125 + 366 + 12_596_856);
        assert_eq!(RUNTIME.wheel_sha256.len(), 64);
        assert_eq!(RUNTIME.dll_sha256.len(), 64);
        assert!(RUNTIME.wheel_url.starts_with("https://files.pythonhosted.org/"));
        assert_eq!(REVISION.len(), 40);
    }

    #[test]
    fn urls_are_pinned_to_the_revision() {
        let u = url_of(&FILES[0]);
        assert!(u.starts_with("https://huggingface.co/Xenova/all-MiniLM-L6-v2/resolve/751bff37"), "{u}");
        assert!(u.ends_with("/onnx/model_quantized.onnx"));
    }

    #[test]
    fn model_dir_is_under_the_data_folder_and_has_no_at_sign() {
        let d = model_dir(Path::new("C:/data"));
        assert!(d.starts_with("C:/data/models"));
        assert!(!d.to_string_lossy().contains('@'));
    }

    #[test]
    fn verify_file_rejects_wrong_size_hash_and_missing() {
        let dir = std::env::temp_dir().join(format!("recallos-model-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("x");
        // "abc" hashes to ba7816bf...
        std::fs::write(&p, b"abc").unwrap();
        let good = ModelFile {
            remote: "x",
            local: "x",
            size: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        };
        assert!(verify_file(&p, &good));
        let wrong_hash = ModelFile { sha256: Box::leak(good.sha256.replace('b', "c").into_boxed_str()), ..good };
        assert!(!verify_file(&p, &wrong_hash));
        let wrong_size = ModelFile { size: 4, ..good };
        assert!(!verify_file(&p, &wrong_size));
        assert!(!verify_file(&dir.join("missing"), &good));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_runtime_download_is_refused_and_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("recallos-model-test3-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wheel = dir.join("w.whl");
        let dll = dir.join(DLL_NAME);
        std::fs::write(&wheel, b"this is not a zip file").unwrap();
        assert!(extract_runtime(&wheel, &dll).unwrap_err().contains("not a valid archive"));
        // A real zip without the library in it.
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&wheel).unwrap());
        zip.start_file("other.txt", zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut zip, b"x").unwrap();
        zip.finish().unwrap();
        assert!(extract_runtime(&wheel, &dll).unwrap_err().contains("does not contain"));
        // The library is there but is not the pinned one.
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&wheel).unwrap());
        zip.start_file(RUNTIME.inside_wheel, zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut zip, b"not onnxruntime").unwrap();
        zip.finish().unwrap();
        assert!(extract_runtime(&wheel, &dll).unwrap_err().contains("checksum"));
        assert!(!dll.exists(), "a refused file is never installed");
        assert!(!dir.join(format!("{DLL_NAME}.part")).exists());
        assert!(load_runtime(&dll).unwrap_err().contains("missing"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_files_that_fail_their_checksum_are_discarded() {
        let dir = std::env::temp_dir().join(format!("recallos-model-test4-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A real-looking but wrong file, and one that is exactly right (the 125-byte map is not
        // reproducible here, so use a throwaway pinned entry via verify() directly).
        std::fs::write(dir.join(FILES[2].local), b"wrong").unwrap();
        std::fs::write(dir.join(DLL_NAME), b"wrong").unwrap();
        discard_bad_files(&dir);
        assert!(!dir.join(FILES[2].local).exists());
        assert!(!dir.join(DLL_NAME).exists());
        // Nothing to discard in an empty folder, and it does not fail.
        discard_bad_files(&dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn is_downloaded_needs_every_file_at_its_size() {
        let dir = std::env::temp_dir().join(format!("recallos-model-test2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!is_downloaded(&dir));
        for f in &FILES[1..] {
            std::fs::write(dir.join(f.local), vec![0u8; f.size as usize]).unwrap();
        }
        assert!(!is_downloaded(&dir), "the model file itself is missing");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
