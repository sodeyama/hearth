use std::io;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use crossterm::event::KeyCode;

use super::dashboard::Dashboard;
use super::state::{Data, Link};
use super::terminal::Screen;
use super::{Options, load};

pub fn run(opts: Options) -> io::Result<()> {
    let screen = Screen::enter()?;
    let demo = opts.demo.is_some();
    let (tx, rx) = mpsc::sync_channel(1);
    if let Some(scene) = opts.demo {
        tx.send(scene.data()).unwrap();
    } else {
        std::thread::Builder::new()
            .name("member".into())
            .spawn(move || {
                let mut interval = 3;
                loop {
                    let data = load(&opts.connection, opts.inbox.as_deref());
                    let lost = data.link == Link::Offline;
                    if tx.send(data).is_err() {
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(if lost { interval } else { 3 }));
                    interval = if lost { (interval * 2).min(60) } else { 3 };
                }
            })?;
    }
    let Some(data) = initial(&screen, &rx)? else {
        return Ok(());
    };
    let view = data.home(opts.job.as_deref(), opts.review.as_deref());
    let mut dash = Dashboard::new(data, view, demo);
    let mut dirty = true;
    let mut last_draw = std::time::Instant::now();
    loop {
        if !demo {
            match rx.try_recv() {
                Ok(data) => {
                    dash.receive(data);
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
            dirty = true;
        }
    }
}

fn initial(screen: &Screen, rx: &Receiver<Data>) -> io::Result<Option<Data>> {
    let (width, _) = crossterm::terminal::size()?;
    screen.draw(
        &["hearth   /   checking membership ...   q quit".into()],
        width.into(),
    )?;
    loop {
        match rx.try_recv() {
            Ok(data) => return Ok(Some(data)),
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
