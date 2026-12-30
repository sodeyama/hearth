use super::*;
use hearth_client::{device::Device, managed::OwnerRun};

pub(in crate::setup::reservations) mod private {
    pub trait Sealed {}
}

pub trait Authority: private::Sealed {
    fn current(&self, run: OwnerRun<'_>, registration: &Registration) -> Result<(Device, i64)>;
    fn authorize<T>(&self, run: OwnerRun<'_>, launch: impl FnOnce() -> Result<T>) -> Result<T>;
}

impl private::Sealed for Broker {}
impl Authority for Broker {
    fn current(&self, r: OwnerRun<'_>, registration: &Registration) -> Result<(Device, i64)> {
        let device = self
            .current_assignment(r.plan, r.policy, r.request, r.reply)
            .map_err(|_| Fault::Unavailable)?;
        let enrolled = self
            .enrollment_time(&r.policy.host, registration)
            .map_err(|_| Fault::Unavailable)?;
        Ok((device, enrolled))
    }
    fn authorize<T>(&self, r: OwnerRun<'_>, launch: impl FnOnce() -> Result<T>) -> Result<T> {
        self.with_launch_authority(r.plan, r.policy, r.request, r.reply, launch)
            .map_err(|_| Fault::Unavailable)?
    }
}

#[cfg(test)]
impl private::Sealed for std::sync::Arc<Broker> {}
#[cfg(test)]
impl Authority for std::sync::Arc<Broker> {
    fn current(&self, r: OwnerRun<'_>, registration: &Registration) -> Result<(Device, i64)> {
        self.as_ref().current(r, registration)
    }
    fn authorize<T>(&self, r: OwnerRun<'_>, launch: impl FnOnce() -> Result<T>) -> Result<T> {
        self.as_ref().authorize(r, launch)
    }
}
