use super::*;
use std::collections::BTreeSet;
use tokio::process::Command;

type Pids = BTreeSet<u32>;

fn number(s: &str) -> io::Result<u32> {
    let n = s.parse::<u32>().map_err(|_| unknown())?;
    (n.to_string() == s).then_some(n).ok_or_else(unknown)
}

fn lines(bytes: &[u8]) -> io::Result<impl Iterator<Item = &str>> {
    let text = std::str::from_utf8(bytes).map_err(|_| unknown())?;
    if text.len() > 8192 || (!text.is_empty() && !text.ends_with('\n')) || text.contains('\r') {
        return Err(unknown());
    }
    Ok(text.lines())
}

fn clients(gpu: NvidiaGpu, bytes: &[u8]) -> io::Result<Pids> {
    let prefix = format!("{}, ", gpu.uuid());
    let mut ids = Pids::new();
    for line in lines(bytes)? {
        let pid = number(line.strip_prefix(&prefix).ok_or_else(unknown)?)?;
        if pid == 0 || !ids.insert(pid) {
            return Err(unknown());
        }
    }
    Ok(ids)
}

fn members(bytes: &[u8]) -> io::Result<Pids> {
    let mut rows = lines(bytes)?;
    if rows.next().map(str::trim) != Some("PID") {
        return Err(unknown());
    }
    let mut ids = Pids::new();
    for row in rows {
        let pid = number(row.trim())?;
        if pid == 0 || !ids.insert(pid) {
            return Err(unknown());
        }
    }
    (!ids.is_empty()).then_some(ids).ok_or_else(unknown)
}

fn usage(gpu: NvidiaGpu, bytes: &[u8]) -> io::Result<u32> {
    let prefix = format!("{}, ", gpu.uuid());
    let mut rows = lines(bytes)?;
    let percent = number(
        rows.next()
            .and_then(|s| s.strip_prefix(&prefix))
            .ok_or_else(unknown)?,
    )?;
    if rows.next().is_some() {
        return Err(unknown());
    }
    (percent <= 100).then_some(percent).ok_or_else(unknown)
}

fn observed(before: &Pids, after: &Pids, processes: &Pids, percent: u32) -> io::Result<bool> {
    if before != after || !before.is_subset(processes) {
        return Err(unknown());
    }
    Ok(!before.is_empty() && percent > 0)
}

impl LocalEngine {
    async fn counters(&self, query: &str) -> io::Result<Vec<u8>> {
        self.reply(
            Command::new("/usr/bin/nvidia-smi")
                .env_clear()
                .args([query, "--format=csv,noheader,nounits"])
                .kill_on_drop(true)
                .process_group(0),
        )
        .await
    }

    async fn compute_clients(&self, gpu: NvidiaGpu) -> io::Result<Pids> {
        clients(
            gpu,
            &self.counters("--query-compute-apps=gpu_uuid,pid").await?,
        )
    }

    pub async fn observed_gpu_use(&self, unit: &Unit) -> io::Result<bool> {
        let gpu = unit.binding.gpu.ok_or_else(unknown)?;
        if self.state(unit).await? != State::Running {
            return Err(unknown());
        }
        let before = self.compute_clients(gpu).await?;
        if before.is_empty() {
            return Ok(false);
        }
        let percent = usage(
            gpu,
            &self.counters("--query-gpu=uuid,utilization.gpu").await?,
        )?;
        let after = self.compute_clients(gpu).await?;
        let processes = members(
            &self
                .reply(self.command("top")?.args([&unit.id(), "-eo", "pid"]))
                .await?,
        )?;
        if self.state(unit).await? != State::Running {
            return Err(unknown());
        }
        observed(&before, &after, &processes, percent)
    }

    pub async fn check_gpu_after_exit(&self, unit: &Unit, exit: &Terminal) -> io::Result<()> {
        let gpu = unit.binding.gpu.ok_or_else(unknown)?;
        if !exit.matches(unit)
            || self.exit(unit).await?.as_ref() != Some(exit)
            || NvidiaGpu::from_inventory(&self.counters("--query-gpu=uuid").await?) != Some(gpu)
            || !self.compute_clients(gpu).await?.is_empty()
        {
            return Err(unknown());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "GPU-00010203-0405-0607-0809-0a0b0c0d0e0f";

    #[test]
    fn a_device_index_or_a_second_board_cannot_establish_compute_activity() {
        let gpu = NvidiaGpu::from_inventory(ID.as_bytes()).unwrap();
        let good = format!("{ID}, 4\n");
        assert_eq!(clients(gpu, good.as_bytes()).unwrap(), Pids::from([4]));
        assert_eq!(usage(gpu, good.as_bytes()).unwrap(), 4);
        assert!(clients(gpu, b"").unwrap().is_empty());
        for bad in [
            "0, 4\n",
            &format!("{good}{good}"),
            &good.replace("0f", "10"),
            &format!("{ID}, N/A\n"),
        ] {
            assert!(clients(gpu, bad.as_bytes()).is_err());
            assert!(usage(gpu, bad.as_bytes()).is_err());
        }
        assert!(clients(gpu, format!("{ID}, 0\n").as_bytes()).is_err());
        assert!(clients(gpu, good.trim().as_bytes()).is_err());
        assert!(usage(gpu, good.trim().as_bytes()).is_err());
        assert!(usage(gpu, format!("{ID}, 101\n").as_bytes()).is_err());
        for table in [
            "",
            "PID\n",
            "PID\n0\n",
            "PID\n4\n4\n",
            "PID\n4 5\n",
            "PID\n-4\n",
        ] {
            assert!(members(table.as_bytes()).is_err());
        }
    }

    #[test]
    fn utilization_requires_the_same_nonempty_clients_inside_the_bound_unit() {
        let procs = members(b"PID\n  4\n  5\n").unwrap();
        let client = Pids::from([4]);
        let other = Pids::from([9]);
        let empty = Pids::new();
        assert!(observed(&client, &client, &procs, 1).unwrap());
        assert!(!observed(&client, &client, &procs, 0).unwrap());
        assert!(!observed(&empty, &empty, &procs, 1).unwrap());
        assert!(observed(&client, &empty, &procs, 1).is_err());
        assert!(observed(&other, &other, &procs, 1).is_err());
        assert!(observed(&client, &procs, &procs, 1).is_err());
    }
}
