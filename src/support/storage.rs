//! Disk access with the package's errors: the PHP twin's `DiskResolver` and `FileTransfer`.

use laravel::storage::{Disk, NotFound};

use crate::error::MediaError;

/// The disk `name`, or `DiskDoesNotExist`.
pub(crate) fn disk(name: &str) -> Result<Disk, MediaError> {
    laravel::storage::disk(name).map_err(|_| MediaError::DiskDoesNotExist { disk: name.to_owned() })
}

/// Refuses a disk the application doesn't configure.
pub(crate) fn ensure_disk_exists(name: &str) -> Result<(), MediaError> {
    disk(name).map(|_| ())
}

/// Reads a whole file, `FileDoesNotExist` when missing.
pub(crate) async fn read(disk_name: &str, path: &str) -> Result<Vec<u8>, MediaError> {
    let storage = disk(disk_name)?;
    storage
        .get(path)
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|error| missing(&error, disk_name, path))
}

/// Reads a whole file as a stream, stopping once it passes `max` bytes: `Ok(Err(seen))` then, with
/// the bytes counted so far. A size probe before the read can't bound it: the object can change
/// in between (a re-`PUT` through a still-valid upload URL).
pub(crate) async fn read_capped(
    disk_name: &str,
    path: &str,
    max: Option<u64>,
) -> Result<Result<Vec<u8>, u64>, MediaError> {
    use futures_util::StreamExt;

    let storage = disk(disk_name)?;
    let mut file = storage
        .read_stream(path)
        .await
        .map_err(|error| missing(&error, disk_name, path))?;
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = file.stream.next().await {
        let chunk = chunk.map_err(|error| missing(&error, disk_name, path))?;
        bytes.extend_from_slice(&chunk);
        let seen = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if max.is_some_and(|max| seen > max) {
            return Ok(Err(seen));
        }
    }
    Ok(Ok(bytes))
}

/// Writes a file, `FileCannotBeWritten` on failure.
pub(crate) async fn write(disk_name: &str, path: &str, bytes: Vec<u8>) -> Result<(), MediaError> {
    disk(disk_name)?
        .put(path, bytes)
        .await
        .map_err(|_| MediaError::FileCannotBeWritten {
            path: path.to_owned(),
            disk: disk_name.to_owned(),
        })
}

/// Copies a file between (or within) disks: `FileDoesNotExist` for a missing source,
/// `FileCannotBeWritten` for any other failure.
pub(crate) async fn copy(from_disk: &str, from_path: &str, to_disk: &str, to_path: &str) -> Result<(), MediaError> {
    let source = disk(from_disk)?;
    let target = disk(to_disk)?;
    if !source.exists(from_path).await.unwrap_or(false) {
        return Err(MediaError::FileDoesNotExist {
            path: from_path.to_owned(),
            disk: Some(from_disk.to_owned()),
        });
    }
    let result = if from_disk == to_disk {
        source.copy(from_path, to_path).await
    } else {
        source.copy_to_disk_as(&target, from_path, to_path).await
    };
    result.map_err(|_| MediaError::FileCannotBeWritten {
        path: to_path.to_owned(),
        disk: to_disk.to_owned(),
    })
}

/// Whether a file exists (a disk error counts as missing).
pub(crate) async fn exists(disk_name: &str, path: &str) -> bool {
    match disk(disk_name) {
        Ok(storage) => storage.exists(path).await.unwrap_or(false),
        Err(_) => false,
    }
}

fn missing(error: &laravel::Error, disk_name: &str, path: &str) -> MediaError {
    if error.is::<NotFound>() {
        MediaError::FileDoesNotExist {
            path: path.to_owned(),
            disk: Some(disk_name.to_owned()),
        }
    } else {
        MediaError::FileCannotBeWritten {
            path: path.to_owned(),
            disk: disk_name.to_owned(),
        }
    }
}
