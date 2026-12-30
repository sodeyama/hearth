use super::*;
use crate::custody::{Binding, LocalEngine, Unit};
use hearth_client::{
    document::Record,
    managed::{OwnerRun, Role},
};

fn unavailable() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "managed vLLM unavailable")
}

fn decode(value: &str) -> io::Result<[u8; 32]> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(value, &mut bytes).map_err(|_| unavailable())?;
    Ok(bytes)
}

impl VllmRuntime {
    #[cfg(test)]
    pub(crate) async fn calibration(
        &self,
        engine: &LocalEngine,
        model: &Path,
        binding: Binding,
        phase: Option<&str>,
    ) -> io::Result<Unit> {
        let (_, dir) = self.layout()?;
        let options = ContainerOptions {
            image: IMAGE,
            mounts: &[(&dir, "/runtime"), (model, "/model")],
            environment: ENVIRONMENT,
            memory_gb: self
                .vram_gb
                .checked_add(EXTRA_MEMORY_GB)
                .ok_or_else(unavailable)?,
            gpu: true,
        };
        match phase {
            Some(phase) => engine.prepare_probe(binding, &options, phase).await,
            None => engine.prepare_vllm(binding, &options).await,
        }
    }

    pub(crate) fn pinned_model(
        &self,
        lease: &hearth_client::api::Lease,
        memory: u64,
    ) -> io::Result<PathBuf> {
        let (root, _) = self.layout()?;
        if memory != u64::from(self.vram_gb) << 30 {
            return Err(unavailable());
        }
        let w = &lease.workload;
        crate::inputs::cached_model(&root, &w.model_uri, &w.model_revision, memory)
    }

    fn layout(&self) -> io::Result<(PathBuf, PathBuf)> {
        let root = self
            .dir
            .parent()
            .and_then(Path::parent)
            .ok_or_else(unavailable)?
            .canonicalize()?;
        let expected = Self::new(&root, self.vram_gb).dir;
        let dir = self.dir.canonicalize()?;
        if dir != expected || self.vram_gb == 0 {
            return Err(unavailable());
        }
        for (name, bytes) in [("driver.py", DRIVER), ("backend.py", BACKEND), (MARKER, "")] {
            let path = dir.join(name);
            let info = path.symlink_metadata()?;
            if !info.is_file()
                || info.len() != bytes.len() as u64
                || fs::read(path)? != bytes.as_bytes()
            {
                return Err(unavailable());
            }
        }
        if fs::read_dir(&dir)?.count() != 3 {
            return Err(unavailable());
        }
        Ok((root, dir))
    }

    pub async fn prepare_inert(
        &self,
        engine: &LocalEngine,
        run: &OwnerRun<'_>,
    ) -> io::Result<Unit> {
        let job = run
            .reply
            .verify_own(run.plan, run.policy, run.request)
            .ok_or_else(unavailable)?;
        let a = run.reply.award.as_ref().ok_or_else(unavailable)?;
        let g = &a.grant.body;
        let p = &a.permit.body;
        if a.task.role != Role::Generate
            || a.task.runtime != Self::reference()
            || job.memory_gb() > self.vram_gb
            || self.vram_gb > run.request.hold.body.memory_gib
        {
            return Err(unavailable());
        }
        let binding = Binding::for_gpu(
            engine.gpu_for(&run.policy.host.pool)?,
            decode(&run.policy.host.pool)?,
            decode(&g.reservation)?,
            decode(&g.reference())?,
        )
        .ok_or_else(unavailable)?;
        let (root, dir) = self.layout()?;
        let w = job.workload();
        let model = crate::inputs::cached_model(
            &root,
            &w.model_uri,
            &w.model_revision,
            u64::from(self.vram_gb) << 30,
        )?;
        if !(p.issued..p.expires).contains(&chrono::Utc::now().timestamp_millis()) {
            return Err(unavailable());
        }
        let options = ContainerOptions {
            image: IMAGE,
            mounts: &[(&dir, "/runtime"), (&model, "/model")],
            environment: ENVIRONMENT,
            memory_gb: self
                .vram_gb
                .checked_add(EXTRA_MEMORY_GB)
                .ok_or_else(unavailable)?,
            gpu: true,
        };
        engine.prepare_vllm(binding, &options).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn an_installed_marker_cannot_substitute_for_the_pinned_driver_and_backend() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = VllmRuntime::new(dir.path(), 4);
        fs::create_dir_all(&runtime.dir).unwrap();
        fs::write(runtime.dir.join(MARKER), "").unwrap();
        assert!(runtime.layout().is_err());
        let driver = runtime.dir.join("driver.py");
        let backend = runtime.dir.join("backend.py");
        fs::write(&driver, DRIVER).unwrap();
        fs::write(&backend, BACKEND).unwrap();
        assert!(runtime.layout().is_ok());
        fs::write(&driver, " ".repeat(DRIVER.len())).unwrap();
        assert!(runtime.layout().is_err());
        fs::write(&driver, DRIVER).unwrap();
        fs::write(runtime.dir.join("extra.py"), "").unwrap();
        assert!(runtime.layout().is_err());
        fs::rename(runtime.dir.join("extra.py"), dir.path().join("outside")).unwrap();
        assert!(runtime.layout().is_ok());
        let external = dir.path().join("moved");
        fs::rename(&backend, &external).unwrap();
        symlink(external, backend).unwrap();
        assert!(runtime.layout().is_err());
    }
}
