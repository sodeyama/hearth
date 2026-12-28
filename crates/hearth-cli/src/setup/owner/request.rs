use super::{Fault, Route};
use hearth_client::{
    ClientError,
    control::ControllerClock,
    device::{Command, Response, Scope},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    NotSent,
    Refused,
    Unknown,
}

pub struct Failure {
    pub reason: Fault,
    pub delivery: Delivery,
}

impl Failure {
    pub fn before(reason: Fault) -> Self {
        Self {
            reason,
            delivery: Delivery::NotSent,
        }
    }
    fn unknown(reason: Fault) -> Self {
        Self {
            reason,
            delivery: Delivery::Unknown,
        }
    }
}

impl Route {
    pub async fn stop(
        &self,
        id: &str,
        scope: Scope,
    ) -> Result<(Response, ControllerClock), Failure> {
        let first = self.remember(id, &scope).map_err(Failure::before)?;
        self.send(id, first.then_some(scope)).await
    }

    pub async fn progress(&self, id: &str) -> Result<(Response, ControllerClock), Failure> {
        self.send(id, None).await
    }

    async fn send(
        &self,
        id: &str,
        scope: Option<Scope>,
    ) -> Result<(Response, ControllerClock), Failure> {
        if !hearth_core::names::is_lower_hex(id, 32) {
            return Err(Failure::before(Fault::Input("request_id")));
        }
        let (route, client) = Self::open(&self.name, None).map_err(Failure::before)?;
        if route != *self {
            return Err(Failure::before(Fault::Conflict));
        }
        let request_id = id.to_owned();
        let initial = scope.is_some();
        if !initial && let Some(reason) = self.refused(id).map_err(Failure::before)? {
            return Err(Failure {
                reason,
                delivery: Delivery::Refused,
            });
        }
        let cmd = match scope {
            Some(scope) => Command::Stop { request_id, scope },
            None => Command::Progress { request_id },
        };
        let result = client.observe(cmd).await;
        if Self::current(&self.name).is_none_or(|(route, _)| route != *self) {
            return Err(Failure::unknown(Fault::Conflict));
        }
        match result {
            Ok((data, clock)) => {
                let saved = match self.note(id, Some(&data), None) {
                    Ok(saved) => saved,
                    Err(reason) => {
                        self.note(id, None, None).map_err(Failure::unknown)?;
                        return Err(Failure::unknown(reason));
                    }
                };
                if let Some(saved) = saved
                    && let Response::Stop {
                        revision, targets, ..
                    } = &data
                {
                    let ack = targets
                        .iter()
                        .filter(|d| d.closed_through >= *revision)
                        .count();
                    if saved.acknowledged() != Some((ack, targets.len())) {
                        return Err(Failure::unknown(Fault::InvalidResponse));
                    }
                }
                Ok((data, clock))
            }
            Err(error) => {
                let reason = match error {
                    ClientError::Refused { status, .. } if status.as_u16() == 409 => {
                        Fault::Conflict
                    }
                    ClientError::Refused { status, .. } if status.is_client_error() => {
                        Fault::Unavailable
                    }
                    ClientError::InvalidAnswer(_) => Fault::InvalidResponse,
                    _ => Fault::Offline,
                };
                let refused = initial && matches!(reason, Fault::Conflict | Fault::Unavailable);
                self.note(id, None, refused.then_some(reason))
                    .map_err(Failure::unknown)?;
                Err(Failure {
                    reason,
                    delivery: if refused {
                        Delivery::Refused
                    } else {
                        Delivery::Unknown
                    },
                })
            }
        }
    }
}
