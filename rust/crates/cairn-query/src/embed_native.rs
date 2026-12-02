//! In-process bge-m3 embedding behind the local-embed cargo feature.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use fastembed::{EmbeddingModel, TextEmbedding, TextInitOptions};

use crate::tools_search::NATIVE_HF_MODEL_ID;

/// The warm model; one instance process-wide, every batch serialized.
static MODEL: OnceLock<Result<Mutex<TextEmbedding>, String>> = OnceLock::new();

/// Cache root: HF_HOME, then FASTEMBED_CACHE_DIR, else an absolute
/// `<cairn home>/fastembed-cache`, the same directory from any working directory.
pub fn cache_root() -> PathBuf {
    if let Ok(home) = std::env::var("HF_HOME") {
        return PathBuf::from(home);
    }
    if let Ok(dir) = std::env::var("FASTEMBED_CACHE_DIR") {
        return PathBuf::from(dir);
    }
    cairn_store::paths::current_cairn_home().join("fastembed-cache")
}

fn repo_dir(root: &Path) -> PathBuf {
    root.join(format!("models--{}", NATIVE_HF_MODEL_ID.replace('/', "--")))
}

/// True when a model snapshot carries the ONNX files; never downloads.
pub fn model_cached() -> bool {
    let snapshots = repo_dir(&cache_root()).join("snapshots");
    let Ok(entries) = std::fs::read_dir(snapshots) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let onnx = entry.path().join("onnx");
        ["model.onnx", "model.onnx_data"]
            .iter()
            .all(|file| onnx.join(file).is_file())
    })
}

fn init_options() -> TextInitOptions {
    TextInitOptions::new(EmbeddingModel::BGEM3)
        .with_show_download_progress(true)
        .with_cache_dir(cache_root())
}

/// Download the model weights on a cold cache by constructing the model once; never embeds.
pub fn warm_model() -> Result<(), String> {
    TextEmbedding::try_new(init_options())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn model() -> Result<&'static Mutex<TextEmbedding>, String> {
    let cell = MODEL.get_or_init(|| {
        TextEmbedding::try_new(init_options())
            .map(Mutex::new)
            .map_err(|e| e.to_string())
    });
    cell.as_ref().map_err(Clone::clone)
}

/// Dense vectors for `texts`; `batch_size` sub-batches inference.
pub fn embed(texts: &[String], batch_size: usize) -> Result<Vec<Vec<f32>>, String> {
    let mut model = model()?
        .lock()
        .map_err(|_| "native model lock poisoned".to_string())?;
    model
        .embed(texts, Some(batch_size.max(1)))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_root_defaults_to_an_absolute_per_user_directory() {
        let _guard = crate::EMBED_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let keys = ["HF_HOME", "FASTEMBED_CACHE_DIR", "CAIRN_HOME"];
        let saved: Vec<(&str, Option<String>)> = keys
            .iter()
            .map(|key| (*key, std::env::var(key).ok()))
            .collect();
        let home = std::env::temp_dir().join(format!("cairn-native-cache-{}", std::process::id()));
        // SAFETY: EMBED_ENV_LOCK serializes every env-mutating embedding test.
        unsafe {
            std::env::remove_var("HF_HOME");
            std::env::remove_var("FASTEMBED_CACHE_DIR");
            std::env::set_var("CAIRN_HOME", &home);
        }
        let root = cache_root();
        // SAFETY: still holding EMBED_ENV_LOCK.
        unsafe {
            for (key, value) in saved {
                match value {
                    Some(previous) => std::env::set_var(key, previous),
                    None => std::env::remove_var(key),
                }
            }
        }

        assert!(root.is_absolute(), "{}", root.display());
        assert_eq!(root, home.join("fastembed-cache"));
    }
}
