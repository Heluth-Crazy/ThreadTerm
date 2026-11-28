use crate::{
    TerminalHost,
    screen::{Screen, TerminalTheme},
};
use alacritty_terminal::{
    event::{Event, EventListener, WindowSize},
    grid::{Dimensions, Scroll},
    index::{Point, Side},
    selection::{Selection, SelectionType},
    term::{Config, Term},
    vte::ansi::{Processor, Rgb},
};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures::{
    channel::oneshot,
    executor::block_on,
    future::{AbortHandle, Abortable},
};
use serde::Deserialize;
use serde_json::json;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};
use threadterm_client::{
    Client, Endpoint,
    output::{Output, Subscription},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct GridSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}
impl Dimensions for GridSize {
    fn columns(&self) -> usize {
        self.cols.into()
    }
    fn screen_lines(&self) -> usize {
        self.rows.into()
    }
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }
}

pub(crate) enum Command {
    Bytes(Vec<u8>, u64, mpsc::Sender<()>),
    Gap(u64),
    Connection(Option<String>),
    Resize(GridSize),
    Scroll(Scroll),
    Theme(TerminalTheme),
    Hints(bool, bool),
    Select(Point, Side, bool),
    Copy(oneshot::Sender<Option<String>>),
    ClearSelection,
    Close,
}

pub(crate) struct Session {
    pub id: String,
    pub client: Client,
    pub endpoint: Endpoint,
}

pub(crate) struct Worker {
    pub tx: mpsc::Sender<Command>,
    replay: AbortHandle,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.replay.abort();
        let _ = self.tx.send(Command::Close);
    }
}

#[derive(Clone)]
struct Listener {
    replies: Rc<RefCell<Option<Vec<Event>>>>,
}
impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        if matches!(
            event,
            Event::PtyWrite(_) | Event::ColorRequest(..) | Event::TextAreaSizeRequest(_)
        ) && let Some(queue) = self.replies.borrow_mut().as_mut()
        {
            queue.push(event);
        }
    }
}

impl Listener {
    fn answer(
        &self,
        term: &Term<Self>,
        theme: TerminalTheme,
        host: &dyn TerminalHost,
        size: GridSize,
    ) {
        let mut queue = self.replies.borrow_mut();
        let Some(queue) = queue.as_mut() else { return };
        for event in queue.drain(..) {
            let data = match event {
                Event::PtyWrite(data) => data,
                Event::ColorRequest(index, format) => {
                    let [_, r, g, b] = theme.palette_color(index, term.colors()).to_be_bytes();
                    format(Rgb { r, g, b })
                }
                Event::TextAreaSizeRequest(format) => format(WindowSize {
                    num_lines: size.rows,
                    num_cols: size.cols,
                    cell_width: size.cell_width,
                    cell_height: size.cell_height,
                }),
                _ => continue,
            };
            host.input(data);
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    from_cursor: u64,
    next_cursor: u64,
    data: String,
}

async fn restore(
    session: &Session,
    term: &mut Term<Listener>,
    parser: &mut Processor,
) -> Result<(u64, Option<String>)> {
    let read = |params| session.client.call::<Page>("terminal.read", params);
    let end = read(json!({"sessionId":session.id,"tail":true,"limit":1}))
        .await?
        .next_cursor;
    let mut cursor = 0;
    let mut notice = None;
    while cursor < end {
        let page = read(
            json!({"sessionId":session.id,"cursor":cursor,"limit":(end-cursor).min(256*1024)}),
        )
        .await?;
        let bytes = STANDARD.decode(page.data)?;
        ensure!(
            page.from_cursor >= cursor
                && page.next_cursor
                    == page
                        .from_cursor
                        .checked_add(bytes.len() as u64)
                        .ok_or_else(|| anyhow::anyhow!("replay cursor overflow"))?
                && page.next_cursor > cursor,
            "terminal replay stalled or returned inconsistent cursors at {cursor}"
        );
        if page.from_cursor > cursor {
            ensure!(
                cursor == 0,
                "terminal history changed during replay at byte {cursor}"
            );
            notice = Some(format!(
                "Earlier output unavailable before byte {}.",
                page.from_cursor
            ));
        }
        // Retention may move the start while the request is in flight.
        let take = bytes
            .len()
            .min(end.saturating_sub(page.from_cursor) as usize);
        parser.advance(term, &bytes[..take]);
        cursor = page.from_cursor + take as u64;
    }
    Ok((cursor, notice))
}

impl Worker {
    pub fn start(
        session: Session,
        size: GridSize,
        theme: TerminalTheme,
        hint_settings: (bool, bool),
        host: Arc<dyn TerminalHost>,
        screens: async_channel::Sender<Screen>,
    ) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (replay, cancellation) = AbortHandle::new_pair();
        let delivery = tx.clone();
        thread::Builder::new()
            .name("terminal-grid".into())
            .spawn(move || {
                let listener = Listener {
                    replies: Default::default(),
                };
                let config = Config {
                    scrolling_history: 10_000,
                    ..Config::default()
                };
                let mut term = Term::new(config.clone(), &size, listener.clone());
                let mut parser = Processor::new();
                let (mut cursor, mut notice) = match block_on(Abortable::new(
                    restore(&session, &mut term, &mut parser),
                    cancellation,
                )) {
                    Err(_) => return,
                    Ok(Ok(state)) => state,
                    Ok(Err(e)) => {
                        let _ = screens.force_send(Screen::capture(
                            &term,
                            theme,
                            0,
                            Some(format!("Terminal history: {e}")),
                            false,
                        ));
                        return;
                    }
                };
                let subscription = Subscription::open_for_client(
                    session.endpoint,
                    &session.client,
                    session.id,
                    cursor,
                    move |event| {
                        let cmd = match event {
                            Output::Data { cursor, bytes } => {
                                let (taken, wait) = mpsc::channel();
                                if delivery
                                    .send(Command::Bytes(bytes.to_vec(), cursor, taken))
                                    .is_ok()
                                {
                                    let _ = wait.recv();
                                }
                                return;
                            }
                            Output::Gap { cursor } => Command::Gap(cursor),
                            Output::Connected => Command::Connection(None),
                            Output::Reconnecting(error) => {
                                Command::Connection(Some(format!("Reconnecting output: {error}")))
                            }
                        };
                        let _ = delivery.send(cmd);
                    },
                );
                let _subscription = match subscription {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = screens.force_send(Screen::capture(
                            &term,
                            theme,
                            cursor,
                            Some(e.to_string()),
                            false,
                        ));
                        return;
                    }
                };
                *listener.replies.borrow_mut() = Some(Vec::new());
                let mut hints = crate::hints::OutputHints::default();
                hints.configure(hint_settings.0, hint_settings.1);
                let mut theme = theme;
                let mut size = size;
                let mut connection = None;
                let mut ready = false;
                let mut dirty = true;
                let mut next = Instant::now();
                loop {
                    let now = Instant::now();
                    let mut sync_deadline = parser.sync_timeout().sync_timeout();
                    if sync_deadline.is_some_and(|d| d <= now) {
                        parser.stop_sync(&mut term);
                        listener.answer(&term, theme, host.as_ref(), size);
                        dirty = true;
                        sync_deadline = None;
                    }
                    if dirty && now >= next {
                        let mut frame = Screen::capture(
                            &term,
                            theme,
                            cursor,
                            connection.clone().or_else(|| notice.clone()),
                            ready,
                        );
                        frame.completion_hint = hints.complete;
                        frame.dev_offer = hints.offer.clone();
                        if screens.force_send(frame).is_err() {
                            return;
                        }
                        next = now + Duration::from_millis(16);
                        dirty = false;
                    }
                    let deadline = [dirty.then_some(next), sync_deadline]
                        .into_iter()
                        .flatten()
                        .min();
                    let cmd = match deadline {
                        Some(t) => {
                            match rx.recv_timeout(t.saturating_duration_since(Instant::now())) {
                                Ok(c) => c,
                                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                                Err(_) => return,
                            }
                        }
                        None => match rx.recv() {
                            Ok(c) => c,
                            Err(_) => return,
                        },
                    };
                    match cmd {
                        Command::Bytes(bytes, start, taken) => {
                            hints.push(&bytes);
                            parser.advance(&mut term, &bytes);
                            listener.answer(&term, theme, host.as_ref(), size);
                            cursor = start + bytes.len() as u64;
                            let _ = taken.send(());
                        }
                        Command::Gap(at) => {
                            parser = Processor::new();
                            term = Term::new(config.clone(), &size, listener.clone());
                            cursor = at;
                            notice = Some(format!("Output resumed at byte {at} after a gap."));
                        }
                        Command::Connection(message) => {
                            ready = message.is_none();
                            connection = message;
                        }
                        Command::Resize(grid) => {
                            size = grid;
                            term.resize(grid);
                        }
                        Command::Scroll(scroll) => term.scroll_display(scroll),
                        Command::Hints(completion, offers) => hints.configure(completion, offers),
                        Command::Theme(value) => theme = value,
                        Command::Select(p, side, start) => {
                            let p = p.grid_clamp(&term, alacritty_terminal::index::Boundary::Grid);
                            if start {
                                term.selection =
                                    Some(Selection::new(SelectionType::Simple, p, side))
                            } else if let Some(sel) = &mut term.selection {
                                sel.update(p, side)
                            }
                        }
                        Command::Copy(reply) => {
                            let _ =
                                reply.send(term.selection_to_string().filter(|s| !s.is_empty()));
                            continue;
                        }
                        Command::ClearSelection => {
                            term.selection = None;
                            term.scroll_display(Scroll::Bottom);
                        }
                        Command::Close => return,
                    }
                    dirty = true;
                }
            })?;
        Ok(Self { tx, replay })
    }
}
