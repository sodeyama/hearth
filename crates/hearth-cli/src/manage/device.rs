use super::{render, service};
use clap::{Args, Subcommand};
use hearth_cli::setup::{enrollment, reporting};
use hearth_cli::setup::{
    error::{Fault, Result},
    input, operation, roots,
    schema::Role,
    settings::Profile,
    store,
};
use hearth_client::{
    ClientError,
    control::{ControllerClock, OwnerClient},
    device::{Command, Device, Pairing, Response, Scope, Target},
};
use hearth_core::names::is_lower_hex;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};

#[derive(Debug, Args)]
pub struct Local {
    #[arg(
        long,
        help = "Use this exact local profile, ignoring connection environment variables."
    )]
    profile: String,
    #[arg(long, help = "Emit a single machine-readable reply.")]
    json: bool,
}

#[derive(Debug, Subcommand)]
pub enum Action {
    #[command(
        about = "Generate a private device key locally and export a short-lived public proof. No network."
    )]
    Enroll {
        #[command(flatten)]
        local: Local,
        #[arg(long, help = "Expected member such as github:alice@home.example.")]
        owner: String,
        #[arg(long, help = "Home broker public key verified out of band.")]
        broker_key: String,
        #[arg(
            long,
            help = "New file for the public proof. Transfer directly to the owner."
        )]
        out: PathBuf,
        #[arg(
            long,
            requires = "generation",
            conflicts_with = "renew",
            help = "Re-enroll an already revoked device ID."
        )]
        device: Option<String>,
        #[arg(
            long,
            requires = "device",
            help = "Exact next generation, starting at two."
        )]
        generation: Option<u32>,
        #[arg(
            long,
            help = "Fingerprint of the expired local proof. First establish that it was never confirmed."
        )]
        renew: Option<String>,
    },
    #[command(
        about = "Send one authenticated report. On confirmation allow future supervisor reports, with intake off."
    )]
    Sync {
        #[command(flatten)]
        local: Local,
        #[arg(
            long,
            help = "Recover this original enrollment request after a renewal for the same pending generation."
        )]
        request_id: Option<String>,
    },
    #[command(about = "Read the last local enrollment result without contacting the controller.")]
    Status(Local),
    #[command(
        about = "Silence a local reminder of unknown delivery. Does not revoke the stop or mark it confirmed."
    )]
    ArchiveUnknown {
        #[command(flatten)]
        local: Local,
        #[arg(long, help = "Expected canonical member ID.")]
        owner: String,
        #[arg(long, help = "Exact operation ID to keep in local history.")]
        request_id: String,
    },
    #[command(
        about = "Read saved stop evidence offline for this console and member. Recent 12 and next pending, or one ID."
    )]
    History {
        #[command(flatten)]
        local: Local,
        #[arg(long, help = "Exact stop request ID. Omit for recent requests.")]
        request_id: Option<String>,
    },

    #[command(about = "Read the controller's public key. Verify it independently before use.")]
    BrokerKey {
        #[command(flatten)]
        local: Local,
        #[arg(
            long,
            help = "Explicitly create a missing key. Restore lost keys from backup instead."
        )]
        create: bool,
    },
    #[command(
        about = "Approve the exact worker proof for this console member. No execution rights."
    )]
    Confirm {
        #[command(flatten)]
        local: Local,
        #[arg(long, help = "Public pairing file, or - for stdin.")]
        request: PathBuf,
        #[arg(long, help = "Full fingerprint verified separately on the worker.")]
        fingerprint: String,
    },
    #[command(
        about = "Name a verified enrollment on this console only. Reads the private device list. Never sends the name."
    )]
    Label {
        #[command(flatten)]
        local: Local,
        #[arg(long, help = "Expected canonical member ID, including the home Guild.")]
        owner: String,
        #[arg(
            long,
            help = "Full device ID from hearth devices. Names cannot select a device."
        )]
        device: String,
        #[arg(long, help = "Exact generation of this device.")]
        generation: u32,
        #[arg(
            long,
            required_unless_present = "clear",
            help = "Private name. Start with an ASCII letter, then letters, digits, underscores or hyphens. Up to 12 characters."
        )]
        name: Option<String>,
        #[arg(
            long,
            conflicts_with = "name",
            help = "Forget the local name without revoking the device."
        )]
        clear: bool,
    },
    #[command(about = "Revoke one generation permanently without moving its pending stops.")]
    Revoke {
        #[command(flatten)]
        local: Local,
        #[arg(long, help = "Expected canonical member ID, including the home Guild.")]
        owner: String,
        #[arg(long, help = "Device ID reported by hearth devices.")]
        device: String,
        #[arg(long, help = "Exact active generation.")]
        generation: u32,
    },
    #[command(
        about = "Request closed managed intake. Confirm delivery with device progress. No legacy process is stopped."
    )]
    Stop {
        #[command(flatten)]
        local: Local,
        #[arg(long, help = "Expected canonical member ID, including the home Guild.")]
        owner: String,
        #[arg(
            long,
            required_unless_present = "all",
            requires = "generation",
            help = "A specific device ID."
        )]
        device: Option<String>,
        #[arg(long, requires = "device", help = "Exact generation of that device.")]
        generation: Option<u32>,
        #[arg(long,conflicts_with_all=["device","generation"],help="Freeze all active generations of this owner, including disconnected ones.")]
        all: bool,
        #[arg(
            long,
            help = "Fresh 32-character lowercase hex ID. Reuse on the same profile only checks progress."
        )]
        request_id: String,
    },
    #[command(
        about = "Reconcile a prior stop by ID, including devices that have not acknowledged."
    )]
    Progress {
        #[command(flatten)]
        local: Local,
        #[arg(long, help = "Original stop request ID.")]
        request_id: String,
    },
}

pub(super) mod display;

impl Local {
    fn open(&self, role: Role) -> Result<(store::Store, Profile)> {
        let s = store::Store::open(&store::home()?, false)?;
        let (_, p) = operation::current(&s, &self.profile)?;
        if !p.roles.contains(&role) {
            return Err(Fault::Unavailable);
        }
        roots::isolated(&s.conn, &s.root, &self.profile, &p)?;
        let p = p.resolved(&roots::base(&s.root, &self.profile))?;
        Ok((s, p))
    }
    fn key(&self, create: bool) -> Result<Value> {
        let (_, p) = self.open(Role::Controller)?;
        let cfg = p.guild()?;
        roots::controller_dir(&cfg.data_dir)?;
        let key = if create {
            service::state_dir(&cfg.data_dir)?;
            hearth_daemon::create_missing_broker_key(&cfg.data_dir)
        } else {
            hearth_daemon::broker_key(&cfg.data_dir)
        }
        .map_err(|_| Fault::Unavailable)?;
        Ok(
            json!({"domain":cfg.domain,"broker_key":key.public_key(),"device_control_requested":p.get("controller.device_control")}),
        )
    }
    fn console(&self, expected: Option<&str>) -> Result<(String, OwnerClient)> {
        let (route, client) = hearth_cli::setup::owner::Route::open(&self.profile, expected)?;
        Ok((route.owner.canonical_id(), client))
    }
    fn request(&self, expected: Option<&str>, cmd: Command) -> Result<Value> {
        let (route, client) = hearth_cli::setup::owner::Route::open(&self.profile, expected)?;
        let owner = route.owner.canonical_id();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (data, clock) = runtime.block_on(client.observe(cmd)).map_err(transport)?;
        let labels = if let Response::Inventory { devices } = &data {
            Some(route.labels(devices)?)
        } else {
            None
        };
        Ok(present(&owner, data, clock, labels.as_ref()))
    }
    fn operation_receipt(
        &self,
        expected: Option<&str>,
        id: String,
        scope: Option<Scope>,
    ) -> ExitCode {
        use hearth_cli::setup::owner::{Delivery, Failure, Route};
        let id = match checked(id) {
            Ok(id) => id,
            Err(e) => return super::failure(e, self.json),
        };
        let report = || {
            let (route, _) = Route::open(&self.profile, expected).map_err(Failure::before)?;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| Failure::before(Fault::Unavailable))?;
            let (data, clock) = match scope {
                Some(scope) => runtime.block_on(route.stop(&id, scope))?,
                None => runtime.block_on(route.progress(&id))?,
            };
            Ok(present(&route.owner.canonical_id(), data, clock, None))
        };
        match report() {
            Ok(value) => render(Ok(value), self.json),
            Err(Failure { reason, delivery }) => {
                let (status, code, _) = reason.code();
                let state = match delivery {
                    Delivery::NotSent => "not_sent",
                    Delivery::Refused => "refused",
                    Delivery::Unknown => "delivery_unconfirmed",
                };
                if self.json {
                    let mut error = reason.object();
                    error["request_id"] = id.into();
                    error["delivery"] = state.into();
                    if delivery == Delivery::Unknown {
                        error["next_action"] = "check_device_progress".into();
                    }
                    let _ = crate::machine::emit(json!({"ok":false,"error":error}));
                } else {
                    eprintln!("hearth device {code} / {state} / {id}");
                    if delivery == Delivery::Unknown {
                        eprintln!(
                            "Check device progress with this ID or read device history offline."
                        );
                    }
                }
                ExitCode::from(status)
            }
        }
    }

    pub fn list(self) -> ExitCode {
        render(self.request(None, Command::List), self.json)
    }
}

fn transport(e: ClientError) -> Fault {
    match e {
        ClientError::Refused { status, .. } if status.as_u16() == 409 => Fault::Conflict,
        ClientError::Refused { .. } => Fault::Unavailable,
        ClientError::InvalidAnswer(_) => Fault::InvalidResponse,
        _ => Fault::Offline,
    }
}

fn row(device: &Device, clock: ControllerClock) -> Value {
    let fresh = clock.fresh(device);
    let mut v = json!(device);
    v["presence"] = json!(if device.revoked_at.is_some() {
        "revoked"
    } else if fresh {
        "connected"
    } else if device.last_seen.is_none() {
        "never_seen"
    } else {
        "stale"
    });
    v["available_slots"] = json!(fresh.then_some(0));
    v
}

fn present(
    owner: &str,
    data: Response,
    clock: ControllerClock,
    labels: Option<&hearth_cli::setup::owner::Labels>,
) -> Value {
    let mut v = match data {
        Response::Inventory { devices } => {
            let rows = devices
                .iter()
                .map(|d| {
                    let mut item = row(d, clock);
                    item["local_name"] = json!(labels.and_then(|names| names.get(&d.target.id)));
                    item
                })
                .collect::<Vec<_>>();
            json!({"devices":rows})
        }
        Response::Registration { device } => json!({"device":row(&device,clock)}),
        Response::Stop {
            request_id,
            scope,
            revision,
            targets,
        } => {
            let count = targets
                .iter()
                .filter(|d| d.closed_through >= revision)
                .count();
            let replies = targets
                .iter()
                .map(|d| {
                    let mut item = row(d, clock);
                    item["acknowledged"] = json!(d.closed_through >= revision);
                    item
                })
                .collect::<Vec<_>>();
            json!({"request_id":request_id,"requested_scope":scope,"revision":revision,"targets":replies,"acknowledged":count,
                "stop_counts":hearth_client::managed::Counts::control_only(count,targets.len()),
                "pending":targets.len()-count,"state":if count==targets.len(){"intake_closed"}else{"awaiting_confirmation"}})
        }
    };
    v["observed_at"] = clock.observed().into();
    v["owner"] = owner.into();
    v["scope"] = "control-only".into();
    v["process_termination_verified"] = false.into();
    v
}

fn target(id: String, generation: u32) -> Result<Target> {
    let t = Target { id, generation };
    if !t.valid() {
        return Err(Fault::Input("target"));
    }
    Ok(t)
}

fn checked(id: String) -> Result<String> {
    if !is_lower_hex(&id, 32) {
        return Err(Fault::Input("request_id"));
    }
    Ok(id)
}

impl Action {
    pub fn run(self) -> ExitCode {
        let selected = match &self {
            Self::Sync { request_id, .. } => Some(request_id.clone()),
            _ => None,
        };
        match self {
            Self::Enroll {
                local,
                owner,
                broker_key,
                out,
                device,
                generation,
                renew,
            } => {
                let result = (|| {
                    if out == Path::new("-") || out.try_exists()? {
                        return Err(Fault::Input("out"));
                    }
                    let mut s = store::Store::open(&store::home()?, false)?;
                    let replacement = device
                        .zip(generation)
                        .map(|(id, g)| target(id, g))
                        .transpose()?;
                    let intent = enrollment::Intent {
                        owner: &owner,
                        broker_key: &broker_key,
                        replacement,
                        renew: renew.as_deref(),
                    };
                    let doc = enrollment::prepare(
                        &mut s,
                        &local.profile,
                        intent,
                        chrono::Utc::now().timestamp(),
                    )?;
                    crate::draft::exclusive(&out, store::encode(&doc)?.as_bytes())?;
                    Ok(
                        json!({"state":"pending","request_id":doc.request_id,"target":doc.target,"fingerprint":doc.fingerprint(),"expires":doc.expires,
                    "owner":doc.owner,"scope":doc.scope,"intake":"off","broker_key":doc.broker_key}),
                    )
                })();
                render(result, local.json)
            }
            Self::ArchiveUnknown {
                local,
                owner,
                request_id,
            } => {
                let result = (|| {
                    let id = checked(request_id)?;
                    let (route, _) =
                        hearth_cli::setup::owner::Route::open(&local.profile, Some(&owner))?;
                    Ok(route.archive_unknown(&id)?.summary())
                })();
                render(result, local.json)
            }
            Self::History { local, request_id } => {
                let result = (|| {
                    let id = request_id.map(checked).transpose()?;
                    let (route, _) = hearth_cli::setup::owner::Route::open(&local.profile, None)?;
                    let stops = route.recent(id.as_deref())?;
                    let pending = if id.is_none() {
                        route.pending_stop()?.map(|v| v.request_id)
                    } else {
                        None
                    };
                    let items = stops.iter().map(|s| s.summary()).collect::<Vec<_>>();
                    Ok(
                        json!({"owner":route.owner.canonical_id(),"source":"saved","stops":items,"next_pending":pending}),
                    )
                })();
                render(result, local.json)
            }
            Self::Status(local) | Self::Sync { local, .. } => {
                let result = (|| {
                    let (mut s, _) = local.open(Role::Worker)?;
                    if let Some(request_id) = selected {
                        let runtime = tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()?;
                        let status = match request_id {
                            Some(id) => runtime.block_on(reporting::recover(
                                &mut s,
                                &local.profile,
                                &checked(id)?,
                            ))?,
                            None => runtime.block_on(reporting::sync(&mut s, &local.profile))?,
                        };
                        Ok(status.summary())
                    } else {
                        Ok(enrollment::latest(&s.conn, &local.profile)?.map_or_else(
                            || json!({"state":"not_enrolled","intake":"off"}),
                            |e| e.summary(),
                        ))
                    }
                })();
                render(result, local.json)
            }

            Self::BrokerKey { local, create } => render(local.key(create), local.json),
            Self::Confirm {
                local,
                request,
                fingerprint,
            } => {
                let result = (|| {
                    let proof: Pairing = serde_json::from_str(&input::read(&request)?)
                        .map_err(|_| Fault::Input("request"))?;
                    if !proof.authentic() || proof.fingerprint() != fingerprint {
                        return Err(Fault::Input("fingerprint"));
                    }
                    local.request(
                        None,
                        Command::Confirm {
                            pairing: Box::new(proof),
                        },
                    )
                })();
                render(result, local.json)
            }
            Self::Label {
                local,
                owner,
                device,
                generation,
                name,
                clear,
            } => {
                let result = (|| {
                    if name.is_some() == clear
                        || name
                            .as_deref()
                            .is_some_and(|s| !hearth_cli::setup::owner::valid_label(s))
                    {
                        return Err(Fault::Input("name"));
                    }
                    let target = target(device, generation)?;
                    let (route, client) =
                        hearth_cli::setup::owner::Route::open(&local.profile, Some(&owner))?;
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?;
                    let (Response::Inventory { devices }, _) = runtime
                        .block_on(client.observe(Command::List))
                        .map_err(transport)?
                    else {
                        return Err(Fault::InvalidResponse);
                    };
                    route.set_label(&devices, &target, name.as_deref())?;
                    Ok(json!({"owner":owner,"target":target,"local_name":name,"local_only":true}))
                })();
                render(result, local.json)
            }
            Self::Revoke {
                local,
                owner,
                device,
                generation,
            } => render(
                target(device, generation)
                    .and_then(|target| local.request(Some(&owner), Command::Revoke { target })),
                local.json,
            ),
            Self::Stop {
                local,
                owner,
                device,
                generation,
                all,
                request_id,
            } => {
                let scope = match (device, generation, all) {
                    (Some(id), Some(g), false) => match target(id, g) {
                        Ok(target) => Scope::One { target },
                        Err(err) => return super::failure(err, local.json),
                    },
                    (None, None, true) => Scope::All,
                    _ => return super::failure(Fault::Input("scope"), local.json),
                };
                local.operation_receipt(Some(&owner), request_id, Some(scope))
            }
            Self::Progress { local, request_id } => local.operation_receipt(None, request_id, None),
        }
    }
}
