use super::{IndexError, selection::Selection, shared::Shared};
use crate::worker::{WorkerRequest, WorkerResponse};
use std::{collections::BTreeSet, sync::Arc, time::Duration};

const CACHE_OPEN_POLLS: usize = 200;
const CACHE_OPEN_POLL_INTERVAL: Duration = Duration::from_millis(10);

pub(super) async fn sync_paths(shared: &Arc<Shared>, paths: &[String]) -> Result<(), IndexError> {
    let unique = normalize_paths(paths);
    if unique.is_empty() || shared.stopped.is_cancelled() {
        return Ok(());
    }
    wait_for_cache(shared).await?;
    let targets = classify_paths(shared, &unique).await?;
    for (path, admitted) in targets {
        if shared.stopped.is_cancelled() {
            return Err(IndexError::Unavailable("index stopped".into()));
        }
        if !admitted {
            remove_path(shared, &path).await?;
        } else {
            sync_file(shared, &path).await?;
        }
    }
    Ok(())
}

fn normalize_paths(paths: &[String]) -> BTreeSet<String> {
    paths
        .iter()
        .filter_map(|path| {
            let normalized = path.replace('\\', "/").trim_start_matches("./").to_owned();
            if normalized.is_empty() || normalized == "." {
                None
            } else {
                Some(normalized)
            }
        })
        .collect()
}

fn try_cache_open(shared: &Shared) -> Option<bool> {
    match shared.cache.try_lock() {
        Ok(guard) => Some(guard.is_some()),
        Err(std::sync::TryLockError::Poisoned(guard)) => Some(guard.into_inner().is_some()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

async fn wait_for_cache(shared: &Arc<Shared>) -> Result<(), IndexError> {
    for _ in 0..CACHE_OPEN_POLLS {
        if shared.stopped.is_cancelled() {
            break;
        }
        let opened = match try_cache_open(shared) {
            Some(opened) => opened,
            None => {
                let probe = Arc::clone(shared);
                tokio::task::spawn_blocking(move || {
                    probe
                        .cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .is_some()
                })
                .await
                .map_err(|e| IndexError::Unavailable(e.to_string()))?
            }
        };
        if opened {
            return Ok(());
        }
        tokio::time::sleep(CACHE_OPEN_POLL_INTERVAL).await;
    }
    Err(IndexError::Unavailable("Index cache is not open".into()))
}

async fn classify_paths(
    shared: &Arc<Shared>,
    paths: &BTreeSet<String>,
) -> Result<Vec<(String, bool)>, IndexError> {
    let probe = Arc::clone(shared);
    let paths: Vec<String> = paths.iter().cloned().collect();
    tokio::task::spawn_blocking(move || {
        let mut admitted = Selection::admission(&probe.root);
        paths
            .into_iter()
            .map(|path| {
                let keep = admitted(&path)
                    && std::fs::symlink_metadata(probe.root.join(&path))
                        .is_ok_and(|meta| meta.file_type().is_file());
                (path, keep)
            })
            .collect()
    })
    .await
    .map_err(|e| IndexError::Unavailable(e.to_string()))
}

async fn remove_path(shared: &Arc<Shared>, path: &str) -> Result<(), IndexError> {
    let shared = Arc::clone(shared);
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let (generation, files) = {
            let mut guard = shared.cache.lock().unwrap_or_else(|e| e.into_inner());
            let cache = guard
                .as_mut()
                .ok_or_else(|| IndexError::Unavailable("cache closed".into()))?;
            cache.remove(&path)?;
            (cache.generation()?, cache.counts()?.files as usize)
        };
        let mut status = shared.status.lock().unwrap_or_else(|e| e.into_inner());
        status.generation = generation;
        status.files = files;
        Ok(())
    })
    .await
    .map_err(|e| IndexError::Unavailable(e.to_string()))?
}

async fn sync_file(shared: &Arc<Shared>, path: &str) -> Result<(), IndexError> {
    let read = Arc::clone(shared);
    let owned_path = path.to_owned();
    let mut observed = tokio::task::spawn_blocking(move || read.observe(&owned_path))
        .await
        .map_err(|e| IndexError::Unavailable(e.to_string()))??;
    if let (Some(language), Some(source)) = (&observed.file.language, &observed.file.content) {
        let response = shared
            .worker
            .call(
                WorkerRequest::Extract {
                    path: observed.file.path.clone(),
                    language: language.clone(),
                    source: source.clone(),
                },
                shared.options.worker_timeout,
                &shared.stopped,
            )
            .await;
        match response {
            Ok(WorkerResponse::Extract {
                symbols,
                imports,
                test_ranges,
            }) => {
                observed.file.symbols = symbols;
                observed.file.imports = imports;
                observed.file.test_ranges = test_ranges;
            }
            Ok(other) => {
                return Err(IndexError::Unavailable(format!(
                    "{}: unexpected extraction response: {other:?}",
                    observed.file.path
                )));
            }
            Err(error) => {
                return Err(IndexError::Unavailable(format!(
                    "{}: extraction unavailable: {error}",
                    observed.file.path
                )));
            }
        }
    }
    let commit = Arc::clone(shared);
    tokio::task::spawn_blocking(move || {
        let live = commit.observe(&observed.file.path)?;
        if !observed.file.content_hash.is_empty() && !live.same(&observed.file) {
            return Err(IndexError::Unavailable(
                "file changed during synchronous index update".into(),
            ));
        }
        let (generation, files) = {
            let mut guard = commit.cache.lock().unwrap_or_else(|e| e.into_inner());
            let cache = guard
                .as_mut()
                .ok_or_else(|| IndexError::Unavailable("cache closed".into()))?;
            cache.update(&observed.file)?;
            (cache.generation()?, cache.counts()?.files as usize)
        };
        let mut status = commit.status.lock().unwrap_or_else(|e| e.into_inner());
        status.generation = generation;
        status.files = files;
        Ok(())
    })
    .await
    .map_err(|e| IndexError::Unavailable(e.to_string()))?
}

#[cfg(test)]
#[path = "sync.tests.rs"]
mod tests;
