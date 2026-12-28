use std::io;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use crossterm::event::KeyCode;

use super::action::{self, Decision, Outcome};
use super::dashboard::Dashboard;
use super::state::{Data, Link};
use super::terminal::Screen;
use super::{Options, load};

pub fn run(opts: Options) -> io::Result<()> {
    let screen = Screen::enter()?;
    let demo = opts.demo.is_some();
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let key = opts
        .agent_socket
        .as_ref()
        .map(|_| opts.connection.identity.clone());
    let (tx, rx) = mpsc::sync_channel(1);
    let (requests, inbox) = mpsc::sync_channel::<Decision>(1);
    let data = if let Some(scene) = opts.demo {
        scene.data()
    } else {
        let requested = opts.review.clone();
        std::thread::Builder::new()
            .name("member".into())
            .spawn(move || {
                let mut interval = opts.refresh;
                let mut outcome = None;
                loop {
                    let data = load(
                        &opts.connection,
                        opts.inbox.as_deref(),
                        requested.as_deref(),
                        opts.services,
                    );
                    let lost = data.link == Link::Offline;
                    if tx.send((data, outcome.take())).is_err() {
                        return;
                    }
                    match inbox.recv_timeout(Duration::from_secs(if lost {
                        interval
                    } else {
                        opts.refresh
                    })) {
                        Ok(choice) => {
                            outcome = Some(opts.inbox.as_deref().map_or(Outcome::Blocked, |dir| {
                                action::apply(dir, &opts.connection, choice)
                            }));
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Err(mpsc::RecvTimeoutError::Timeout) => (),
                    }
                    interval = if lost {
                        (interval * 2).min(60.max(opts.refresh))
                    } else {
                        opts.refresh
                    };
                }
            })?;
        let Some(data) = initial(&screen, &rx)? else {
            return Ok(());
        };
        data
    };
    let view = data.start(opts.job.as_deref(), opts.review.as_deref(), &opts.start);
    let view = super::inventory::focus(&data, opts.device.as_deref(), opts.generation, view);
    let mut dash = Dashboard::new(data, view, demo);
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        dash.sharing.destination = opts.agent_socket;
        dash.sharing.readers = opts.reader_uid;
        dash.sharing.identity = key;
    }
    let mut dirty = true;
    let mut last_draw = std::time::Instant::now();
    loop {
        if !demo {
            match rx.try_recv() {
                Ok((data, outcome)) => {
                    dash.receive(data);
                    if let Some(outcome) = outcome {
                        dash.finish(outcome);
                    }
                    dirty = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err(io::Error::other("member feed ended"));
                }
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
        dirty |= dash.tick();
        if dirty || (dash.stale() && last_draw.elapsed() >= Duration::from_secs(1)) {
            let (cols, rows) = crossterm::terminal::size()?;
            dash.viewport(cols, rows);
            let frame = dash.frame(cols.min(500).into(), rows.min(250).into());
            screen.draw(&frame, cols.min(500).into())?;
            dirty = false;
            last_draw = std::time::Instant::now();
        }
        if let Some(key) = screen.key(Duration::from_millis(80))? {
            if key == KeyCode::Char('q') {
                return Ok(());
            }
            dash.key(key);
            if let Some(choice) = dash.decision() {
                requests
                    .try_send(choice)
                    .map_err(|_| io::Error::other("decision feed closed"))?;
            }
            dirty = true;
        }
    }
}

fn initial(screen: &Screen, rx: &Receiver<(Data, Option<Outcome>)>) -> io::Result<Option<Data>> {
    let (width, _) = crossterm::terminal::size()?;
    screen.draw(
        &["hearth   /   checking membership ...   q quit".into()],
        width.into(),
    )?;
    loop {
        match rx.try_recv() {
            Ok((data, _)) => return Ok(Some(data)),
            Err(mpsc::TryRecvError::Disconnected) => {
                return Err(io::Error::other("member feed ended"));
            }
            Err(mpsc::TryRecvError::Empty) => (),
        }
        if screen.key(Duration::from_millis(60))? == Some(KeyCode::Char('q')) {
            return Ok(None);
        }
    }
}
