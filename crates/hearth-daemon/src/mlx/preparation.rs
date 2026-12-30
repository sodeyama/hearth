use super::{BACKEND, DRIVER, LOCKFILE, MARKER, MlxRuntime};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

fn invalid() -> io::Error {
    io::Error::other("unavailable Apple silicon preparation")
}

fn installer() -> io::Result<(PathBuf, String)> {
    let path = fs::canonicalize("/opt/homebrew/bin/uv")?;
    let prefix = Path::new("/opt/homebrew/Cellar/uv");
    let suffix = path.strip_prefix(prefix).map_err(|_| invalid())?;
    if suffix.components().count() != 3 || !suffix.ends_with("bin/uv") {
        return Err(invalid());
    }
    let owner = rustix::process::geteuid().as_raw();
    if owner == 0 {
        return Err(invalid());
    }
    for part in path.ancestors() {
        let m = part.symlink_metadata()?;
        if (m.uid() != owner && m.uid() != 0)
            || m.mode() & 0o002 != 0
            || (m.mode() & 0o020 != 0
                && (m.gid() != 80 || part != Path::new("/opt/homebrew/Cellar")))
            || if part == path {
                !m.is_file() || m.mode() & 0o111 == 0 || m.len() > 256 * 1024 * 1024
            } else {
                !m.is_dir()
            }
        {
            return Err(invalid());
        }
    }
    let mut input = fs::File::open(&path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok((path, hex::encode(hash.finalize())))
}

impl MlxRuntime {
    pub fn installer_sha256() -> io::Result<String> {
        Ok(installer()?.1)
    }

    pub fn prepared_files(&self) -> io::Result<()> {
        let dir = &self.dir;
        if dir.canonicalize()? != *dir || !dir.is_dir() {
            return Err(invalid());
        }
        for (name, content) in [
            ("driver.py", DRIVER),
            ("backend.py", BACKEND),
            ("requirements.lock", LOCKFILE),
            (MARKER, ""),
        ] {
            let p = dir.join(name);
            let m = p.symlink_metadata()?;
            if !m.is_file()
                || m.nlink() != 1
                || m.len() != content.len() as u64
                || fs::read(&p)? != content.as_bytes()
            {
                return Err(invalid());
            }
        }
        let python = dir.join("env/bin/python").canonicalize()?;
        if !python.starts_with(dir.join("python"))
            || !python.is_file()
            || python.metadata()?.mode() & 0o111 == 0
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub fn prepare_new(&self, digest: &str) -> io::Result<()> {
        let (program, observed) = installer()?;
        if digest != observed {
            return Err(invalid());
        }
        let parent = self.dir.parent().ok_or_else(invalid)?;
        let attempt = parent.parent().ok_or_else(invalid)?;
        if !attempt.is_absolute()
            || attempt.canonicalize()? != attempt
            || !attempt.is_dir()
            || attempt.metadata()?.mode() & 0o077 != 0
            || attempt.metadata()?.uid() != rustix::process::geteuid().as_raw()
        {
            return Err(invalid());
        }
        fs::create_dir(parent)?;
        fs::create_dir(&self.dir)?;
        self.provision(Some(&program))?;
        self.prepared_files()?;
        let (_guard, mut command, _) = self.prepare_single(&self.dir)?;
        command
            .args([
                "-c",
                "import mlx.core as m; import mlx_lm; assert m.sum(m.array([1, 2])).item() == 3",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            let mut child = command.spawn()?;
            match tokio::time::timeout(Duration::from_secs(45), child.wait()).await {
                Ok(Ok(exit)) if exit.success() => Ok(()),
                _ => {
                    let _ = child.kill().await;
                    Err(invalid())
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    #[test]
    fn check_the_definition_and_interpreter_before_reusing_a_preparation() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let runtime = MlxRuntime::new(&base);
        assert!(runtime.prepare_new("different").is_err());
        assert!(!runtime.dir.exists());
        let dir = &runtime.dir;
        fs::create_dir_all(dir.join("env/bin")).unwrap();
        fs::create_dir(dir.join("python")).unwrap();
        fs::write(dir.join("python/test"), "").unwrap();
        for (name, contents) in [
            ("driver.py", DRIVER),
            ("backend.py", BACKEND),
            ("requirements.lock", LOCKFILE),
            (MARKER, ""),
        ] {
            fs::write(dir.join(name), contents).unwrap();
        }
        assert!(runtime.prepared_files().is_err());
        let python = dir.join("env/bin/python");
        symlink("/usr/bin/true", &python).unwrap();
        assert!(runtime.prepared_files().is_err());
        fs::remove_file(&python).unwrap();
        symlink(dir.join("python/test"), &python).unwrap();
        assert!(runtime.prepared_files().is_err());
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.join("python/test"), fs::Permissions::from_mode(0o700)).unwrap();
        runtime.prepared_files().unwrap();
        let file = dir.join("driver.py");
        fs::write(&file, "changed").unwrap();
        assert!(runtime.prepared_files().is_err());
        fs::write(&file, DRIVER).unwrap();
        fs::rename(dir.join("backend.py"), dir.join("copy")).unwrap();
        symlink(dir.join("copy"), dir.join("backend.py")).unwrap();
        assert!(runtime.prepared_files().is_err());
    }

    #[test]
    #[ignore = "requires Apple silicon, trusted Homebrew uv and runtime downloads"]
    fn a_fresh_preparation_runs_the_sandbox_probe_once_and_never_replaces_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let install = MlxRuntime::installer_sha256().unwrap();
        let runtime = MlxRuntime::new(&root);
        runtime.prepare_new(&install).unwrap();
        runtime.prepared_files().unwrap();
        assert_eq!(
            runtime.prepare_new(&install).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        runtime.prepared_files().unwrap();
    }
}
