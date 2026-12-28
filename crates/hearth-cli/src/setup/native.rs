use super::{
    error::{Fault, Result},
    registration::Login,
    schema::Role,
    store,
};
use hearth_client::auth::sha256_hex;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Copy, Clone)]
enum Manager {
    Launchd,
    Systemd,
}

#[derive(Clone)]
pub struct Entry {
    directory: PathBuf,
    file: PathBuf,
    link: Option<PathBuf>,
    body: String,
}

fn trusted(path: &Path, owned: bool) -> Result<()> {
    let uid = rustix::process::geteuid().as_raw();
    for component in path.ancestors() {
        let meta = component.symlink_metadata()?;
        let sticky = meta.uid() == 0 && meta.mode() & 0o1000 != 0 && component != path;
        if !meta.is_dir()
            || (!sticky && meta.mode() & 0o022 != 0)
            || (meta.uid() != uid && (meta.uid() != 0 || owned && component == path))
        {
            return Err(Fault::Unavailable);
        }
    }
    Ok(())
}

fn create(path: &Path) -> Result<()> {
    if !path.try_exists()? {
        let parent = path.parent().ok_or(Fault::Unavailable)?;
        create(parent)?;
        fs::DirBuilder::new().mode(0o700).create(path)?;
    }
    trusted(path, true)
}

fn safe(path: &Path) -> Result<&str> {
    path.to_str()
        .filter(|s| {
            path.is_absolute()
                && !s.chars().any(|c| {
                    c.is_control()
                        || matches!(
                            c,
                            '"' | '\'' | '\\' | '$' | '%' | ';' | '<' | '>' | '&' | '~'
                        )
                })
        })
        .ok_or(Fault::Unavailable)
}

fn system(home: &Path) -> Result<Manager> {
    let uid = rustix::process::geteuid().as_raw();
    if uid == 0 {
        return Err(Fault::Unavailable);
    }
    trusted(home, true)?;
    let (manager, mut command) = if cfg!(target_os = "macos") {
        let mut probe = Command::new("/bin/launchctl");
        probe.env_clear().args(["print", &format!("gui/{uid}")]);
        (Manager::Launchd, probe)
    } else {
        if std::env::var_os("XDG_CONFIG_HOME")
            .is_some_and(|v| Path::new(&v) != home.join(".config"))
        {
            return Err(Fault::Unavailable);
        }
        let mut probe = Command::new("/usr/bin/systemctl");
        probe
            .env_clear()
            .env("XDG_RUNTIME_DIR", format!("/run/user/{uid}"))
            .args(["--user", "--quiet", "is-active", "default.target"]);
        (Manager::Systemd, probe)
    };
    let mut child = command
        .env("HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return status
                .success()
                .then_some(manager)
                .ok_or(Fault::Unavailable);
        }
        if start.elapsed() >= Duration::from_secs(4) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Fault::Unavailable);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

impl Entry {
    pub fn local(root: &Path, name: &str, role: Role, id: &str, revision: u32) -> Result<Self> {
        let home = PathBuf::from(std::env::var_os("HOME").ok_or(Fault::Unavailable)?);
        if !home.is_absolute() {
            return Err(Fault::Unavailable);
        }
        let manager = system(&home)?;
        let path = std::env::current_exe()?.canonicalize()?;
        Self::render(manager, &home, (&path, root), name, role, id, revision)
    }

    pub fn planned(root: &Path, name: &str, role: Role, id: &str, revision: u32) -> Result<Login> {
        let home = PathBuf::from(std::env::var_os("HOME").ok_or(Fault::Unavailable)?);
        if !home.is_absolute() {
            return Err(Fault::Unavailable);
        }
        let path = std::env::current_exe()?.canonicalize()?;
        let manager = if cfg!(target_os = "macos") {
            Manager::Launchd
        } else {
            Manager::Systemd
        };
        Ok(
            Self::render(manager, &home, (&path, root), name, role, id, revision)?
                .login(id, revision),
        )
    }
    fn render(
        manager: Manager,
        home: &Path,
        paths: (&Path, &Path),
        name: &str,
        role: Role,
        id: &str,
        revision: u32,
    ) -> Result<Self> {
        if !store::name_ok(name)
            || !hearth_core::names::is_lower_hex(id, 32)
            || role == Role::Console
        {
            return Err(Fault::Input("service"));
        }
        let exe = safe(paths.0)?;
        let storage = safe(paths.1.parent().ok_or(Fault::Unavailable)?)?;
        let role = role.name();
        let label = format!("io.github.sodeyama.hearth.{role}.{id}");
        let args = [
            "service",
            "run",
            "--role",
            role,
            "--profile",
            name,
            "--if-revision",
            &revision.to_string(),
            "--login-entry",
            id,
        ];
        Ok(match manager {
            Manager::Launchd => {
                let directory = home.join("Library/LaunchAgents");
                let file = directory.join(format!("{label}.plist"));
                let list = std::iter::once(exe)
                    .chain(args)
                    .map(|a| format!("<string>{a}</string>"))
                    .collect::<String>();
                let body = format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>{label}</string>
<key>ProgramArguments</key><array>{list}</array>
<key>EnvironmentVariables</key><dict><key>HEARTH_HOME</key><string>{storage}</string></dict>
<key>RunAtLoad</key><true/>
<key>Umask</key><integer>63</integer>
</dict></plist>
"#
                );
                Self {
                    directory,
                    file,
                    body,
                    link: None,
                }
            }
            Manager::Systemd => {
                let directory = home.join(".config/systemd/user");
                let name = format!("{label}.service");
                let file = directory.join(&name);
                let link = Some(directory.join("default.target.wants").join(&name));
                let args = args.join(" ");
                let body = format!(
                    r#"[Unit]
Description=Hearth {role}
[Service]
Type=exec
UMask=0077
Environment="HEARTH_HOME={storage}"
ExecStart="{exe}" {args}
[Install]
WantedBy=default.target
"#
                );
                Self {
                    directory,
                    file,
                    link,
                    body,
                }
            }
        })
    }

    pub fn login(&self, id: &str, revision: u32) -> Login {
        Login {
            id: id.into(),
            revision,
            home: sha256_hex(self.directory.as_os_str().as_encoded_bytes()),
            content: sha256_hex(self.body.as_bytes()),
            enabled: false,
        }
    }

    fn verify(&self, login: &Login) -> Result<bool> {
        if login.home != sha256_hex(self.directory.as_os_str().as_encoded_bytes()) {
            return Err(Fault::Conflict);
        }
        trusted(&self.directory, true)?;
        if let Some(link) = &self.link {
            let parent = link.parent().ok_or(Fault::Unavailable)?;
            if parent.try_exists()? {
                trusted(parent, true)?;
                if link.is_symlink() {
                    if fs::read_link(link)? != self.file {
                        return Err(Fault::Conflict);
                    }
                } else if link.try_exists()? {
                    return Err(Fault::Conflict);
                }
            }
        }
        if !self.file.try_exists()? && !self.file.is_symlink() {
            return Ok(false);
        }
        let meta = self.file.symlink_metadata()?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.uid() != rustix::process::geteuid().as_raw()
            || meta.len() > 16 * 1024
            || meta.mode() & 0o077 != 0
            || sha256_hex(&fs::read(&self.file)?) != login.content
        {
            return Err(Fault::Conflict);
        }
        Ok(true)
    }

    pub fn enable(&self, login: &Login) -> Result<()> {
        if login.content != sha256_hex(self.body.as_bytes()) {
            return Err(Fault::Conflict);
        }
        create(&self.directory)?;
        if let Some(link) = &self.link {
            create(link.parent().ok_or(Fault::Unavailable)?)?;
            if link.try_exists()? || link.is_symlink() {
                return Err(Fault::Conflict);
            }
        }
        if self.verify(login)? {
            return Err(Fault::Conflict);
        }
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&self.file)?;
        file.write_all(self.body.as_bytes())?;
        file.sync_all()?;
        if let Some(link) = &self.link {
            std::os::unix::fs::symlink(&self.file, link)?;
        }
        if !self.verify(login)? {
            return Err(Fault::Conflict);
        }
        Ok(())
    }

    pub fn disable(&self, login: &Login) -> Result<()> {
        if login.home != sha256_hex(self.directory.as_os_str().as_encoded_bytes()) {
            return Err(Fault::Conflict);
        }
        if !self.directory.try_exists()? {
            return Ok(());
        }
        let present = self.verify(login)?;
        if let Some(link) = &self.link
            && link.is_symlink()
        {
            fs::remove_file(link)?;
        }
        if present {
            fs::remove_file(&self.file)?
        }
        if self.verify(login)? {
            return Err(Fault::Conflict);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_exact_user_entry_can_be_withdrawn() {
        for manager in [Manager::Launchd, Manager::Systemd] {
            let temp = tempfile::tempdir().unwrap();
            let base = temp.path().canonicalize().unwrap();
            let root = base.join("Hearth Test/profiles-v1");
            let id = "ab".repeat(16);
            let entry = Entry::render(
                manager,
                &base,
                (Path::new("/example/bin/hearth"), &root),
                "desk",
                Role::Worker,
                &id,
                5,
            )
            .unwrap();
            assert!(entry.body.contains("--login-entry"));
            assert!(!entry.body.contains("HEARTH_IDENTITY"));
            let decision = entry.login(&id, 5);
            entry.enable(&decision).unwrap();
            assert!(entry.verify(&decision).unwrap());
            assert!(entry.enable(&decision).is_err());
            #[cfg(target_os = "macos")]
            if matches!(manager, Manager::Launchd) {
                assert!(
                    Command::new("/usr/bin/plutil")
                        .arg("-lint")
                        .arg(&entry.file)
                        .output()
                        .unwrap()
                        .status
                        .success()
                )
            }
            if let Some(link) = &entry.link {
                assert_eq!(link.canonicalize().unwrap(), entry.file);
                fs::remove_file(link).unwrap();
                std::os::unix::fs::symlink("elsewhere", link).unwrap();
                assert!(entry.disable(&decision).is_err());
                assert!(link.is_symlink());
                fs::remove_file(link).unwrap();
            }
            fs::write(&entry.file, b"external edit").unwrap();
            assert!(entry.disable(&decision).is_err());
            assert_eq!(fs::read(&entry.file).unwrap(), b"external edit");
            fs::write(&entry.file, &entry.body).unwrap();
            entry.disable(&decision).unwrap();
            assert!(!entry.file.exists());
        }
    }

    #[test]
    fn reject_foreign_paths_and_directive_injection() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let root = home.join("profiles-v1");
        let id = "01".repeat(16);
        for path in ["/foo\nSecond=x", "/foo/%s", "/foo\"", "$NAME", "/x&foo"] {
            assert!(
                Entry::render(
                    Manager::Systemd,
                    &home,
                    (Path::new(path), &root),
                    "lab",
                    Role::Worker,
                    &id,
                    1
                )
                .is_err()
            )
        }
        let entry = Entry::render(
            Manager::Launchd,
            &home,
            (Path::new("/usr/bin/hearth"), &root),
            "lab",
            Role::Worker,
            &id,
            1,
        )
        .unwrap();
        let unrelated = home.join("unrelated");
        fs::create_dir(&unrelated).unwrap();
        std::os::unix::fs::symlink(&unrelated, home.join("Library")).unwrap();
        assert!(entry.enable(&entry.login(&id, 1)).is_err());
        assert!(unrelated.read_dir().unwrap().next().is_none());
    }
}
