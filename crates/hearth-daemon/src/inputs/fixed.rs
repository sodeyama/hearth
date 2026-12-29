use super::*;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "unconfirmed cached model")
}

pub(crate) fn cached_model(
    root: &Path,
    uri: &str,
    revision: &str,
    limit: u64,
) -> io::Result<PathBuf> {
    let repo = uri
        .strip_prefix("hf://")
        .filter(|name| is_repository(name) && is_commit(revision))
        .ok_or_else(invalid)?;
    let dir = root
        .canonicalize()?
        .join("models")
        .join(repo.replace('/', "--"))
        .join(revision);
    if dir.canonicalize()? != dir {
        return Err(invalid());
    }
    let mut remaining = limit;
    let mut weights = Vec::new();
    let mut index = false;
    for file in fs::read_dir(&dir)? {
        let entry = file?;
        let name = entry.file_name().into_string().map_err(|_| invalid())?;
        if !entry.file_type()?.is_file()
            || !is_file_name(&name)
            || !MODEL_FILES.iter().any(|end| name.ends_with(end))
        {
            return Err(invalid());
        }
        let length = entry.metadata()?.len();
        remaining = remaining.checked_sub(length).ok_or_else(invalid)?;
        if name.ends_with(WEIGHTS) {
            if length == 0 {
                return Err(invalid());
            }
            weights.push(name);
        } else if name == WEIGHTS_INDEX {
            index = true;
        }
    }
    let mut names = weights.iter().map(String::as_str).collect::<Vec<_>>();
    if names.is_empty() || !is_one_set(&mut names) || (names == [ONLY_WEIGHTS]) == index {
        return Err(invalid());
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn mount_only_one_local_pinned_weight_set_without_extra_programs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let repo = "hf://lab/tiny";
        let version = "f".repeat(40);
        let model = root.join("models/lab--tiny").join(&version);
        fs::create_dir_all(&model).unwrap();
        let read = || cached_model(root, repo, &version, 3);
        assert!(read().is_err());
        let file = model.join(ONLY_WEIGHTS);
        fs::write(&file, [1, 2, 3]).unwrap();
        assert_eq!(read().unwrap(), model.canonicalize().unwrap());
        for n in ["main", "../tiny", &"a".repeat(40)] {
            assert!(cached_model(root, repo, n, 3).is_err());
        }
        assert!(cached_model(root, repo, &version, 2).is_err());
        assert!(cached_model(root, "hf://../tiny", &version, 3).is_err());
        fs::write(model.join("loader.py"), "").unwrap();
        assert!(read().is_err());
        fs::rename(model.join("loader.py"), root.join("unmounted")).unwrap();
        symlink(root.join("unmounted"), model.join("other.json")).unwrap();
        assert!(read().is_err());
        fs::rename(model.join("other.json"), root.join("alias")).unwrap();
        fs::rename(&file, model.join("model-00001-of-00002.safetensors")).unwrap();
        assert!(read().is_err());
        fs::write(model.join("model-00002-of-00002.safetensors"), [1]).unwrap();
        assert!(cached_model(root, repo, &version, 4).is_err());
        fs::write(model.join(WEIGHTS_INDEX), "{}").unwrap();
        assert!(cached_model(root, repo, &version, 6).is_ok());
        let moved = root.join("outside");
        fs::rename(&model, &moved).unwrap();
        symlink(moved, &model).unwrap();
        assert!(cached_model(root, repo, &version, 6).is_err());
    }
}
