//! A single-session subscription. Delivery is synchronous on the output thread. Returning from
//! the callback acknowledges the bytes and makes their end cursor eligible for reconnection.
use super::{Endpoint, MAX_FRAME, open_and_authenticate, read_frame};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::oneshot;

const WINDOW: usize = 64 * 1024;

pub enum Output<'a> {
    Data { cursor: u64, bytes: &'a [u8] },
    Gap { cursor: u64 },
    Reconnecting(String),
    Connected,
}

pub struct Subscription {
    _stop: oneshot::Sender<()>,
}

impl Subscription {
    /// Dropping the subscription interrupts an idle pipe or a reconnect delay. Use the
    /// control client's principal so the runtime sees the same caller on both pipes.
    pub fn open(
        endpoint: Endpoint,
        principal: String,
        session: String,
        cursor: u64,
        consume: impl FnMut(Output<'_>) + Send + 'static,
    ) -> Result<Self> {
        Self::subscribe(endpoint, principal, None, session, cursor, consume)
    }

    /// Bind peer output to the control connection's authenticated group and epoch.
    pub fn open_for_client(
        endpoint: Endpoint,
        client: &super::Client,
        session: String,
        cursor: u64,
        consume: impl FnMut(Output<'_>) + Send + 'static,
    ) -> Result<Self> {
        Self::subscribe(endpoint, client.principal.clone(), client.peer_output.clone(), session, cursor, consume)
    }

    fn subscribe(
        endpoint: Endpoint,
        principal: String,
        peer: Option<super::peer::OutputGroup>,
        session: String,
        mut cursor: u64,
        mut consume: impl FnMut(Output<'_>) + Send + 'static,
    ) -> Result<Self> {
        let (stop, mut stopped) = oneshot::channel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        std::thread::Builder::new()
            .name("terminal-output".into())
            .spawn(move || {
                runtime.block_on(async {
                    let pipe = format!("{}-output", endpoint.pipe_base);
                    let mut delay = Duration::from_millis(100);
                    loop {
                        let connect = async {
                            if let Some(group) = &peer {
                                let (stream, _, _) = group.profile.authenticate("output", &group.id, Some(&group.epoch)).await?;
                                Ok::<_, anyhow::Error>(stream)
                            } else {
                                let (stream, _) = open_and_authenticate(&pipe, &endpoint.credential()?, &principal).await?;
                                Ok(Box::new(stream) as super::peer::Stream)
                            }
                        };
                        let connected = tokio::select! {
                            _ = &mut stopped => return,
                            result = connect => result,
                        };
                        let error = match connected {
                            Ok(mut stream) => {
                                delay = Duration::from_millis(100);
                                match follow(
                                    &mut stream,
                                    &session,
                                    &mut cursor,
                                    &mut consume,
                                    &mut stopped,
                                )
                                .await
                                {
                                    Ok(()) => return,
                                    Err(error) => error,
                                }
                            }
                            Err(error) => error,
                        };
                        consume(Output::Reconnecting(error.to_string()));
                        tokio::select! {
                            _ = &mut stopped => return,
                            _ = tokio::time::sleep(delay) => {}
                        }
                        delay = (delay * 2).min(Duration::from_secs(3));
                    }
                });
            })?;
        Ok(Self { _stop: stop })
    }
}

async fn send(stream: &mut (impl AsyncWrite + Unpin), kind: u8, header: Value) -> Result<()> {
    let bytes = serde_json::to_vec(&header)?;
    ensure!(bytes.len() <= MAX_FRAME - 5, "oversized output header");
    let mut frame = Vec::with_capacity(9 + bytes.len());
    frame.extend_from_slice(&((5 + bytes.len()) as u32).to_le_bytes());
    frame.push(kind);
    frame.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    frame.extend_from_slice(&bytes);
    tokio::time::timeout(Duration::from_secs(2), async {
        stream.write_all(&frame).await?;
        stream.flush().await
    })
    .await
    .context("output pipe write timed out")??;
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Header {
    session_id: String,
    cursor: u64,
}

fn decode(frame: &[u8]) -> Result<(u8, Header, &[u8])> {
    ensure!(
        (5..=MAX_FRAME).contains(&frame.len()),
        "invalid output frame length"
    );
    let len = u32::from_le_bytes(frame[1..5].try_into()?) as usize;
    let metadata = frame
        .get(5..)
        .and_then(|rest| rest.get(..len))
        .context("invalid output header length")?;
    Ok((
        frame[0],
        serde_json::from_slice(metadata)?,
        &frame[5 + len..],
    ))
}

async fn follow(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    session: &str,
    cursor: &mut u64,
    consume: &mut impl FnMut(Output<'_>),
    stopped: &mut oneshot::Receiver<()>,
) -> Result<()> {
    send(stream, 3, json!({"sessionId":session,"cursor":*cursor})).await?;
    send(stream, 2, json!({"sessionId":session,"credit":WINDOW})).await?;
    consume(Output::Connected);
    loop {
        let frame = tokio::select! {
            biased;
            _ = &mut *stopped => {
                let _ = send(stream, 5, json!({"sessionId":session})).await;
                return Ok(());
            }
            result = read_frame(stream) => result?,
        };
        let (kind, header, bytes) = decode(&frame)?;
        ensure!(header.session_id == session, "unexpected output session");
        match kind {
            1 => {
                ensure!(
                    header.cursor == *cursor && bytes.len() <= WINDOW && !bytes.is_empty(),
                    "invalid output cursor or credit"
                );
                let end = cursor
                    .checked_add(bytes.len() as u64)
                    .context("output cursor overflow")?;
                consume(Output::Data {
                    cursor: *cursor,
                    bytes,
                });
                *cursor = end;
                send(stream, 2, json!({"sessionId":session,"credit":bytes.len()})).await?;
            }
            4 => {
                ensure!(
                    bytes.is_empty() && header.cursor >= *cursor,
                    "invalid loss marker"
                );
                *cursor = header.cursor;
                consume(Output::Gap { cursor: *cursor });
            }
            _ => bail!("unexpected output kind {kind}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(kind: u8, cursor: u64, data: &[u8]) -> Vec<u8> {
        let head = serde_json::to_vec(&json!({"sessionId":"s","cursor":cursor})).unwrap();
        let mut result = vec![kind];
        result.extend_from_slice(&(head.len() as u32).to_le_bytes());
        result.extend(head);
        result.extend(data);
        result
    }

    #[test]
    fn codec_preserves_binary_and_rejects_invalid_lengths_and_metadata() {
        let msg = packet(1, 100, &[0, 255, 13]);
        let (kind, head, bytes) = decode(&msg).unwrap();
        assert_eq!((kind, head.cursor, bytes), (1, 100, &[0, 255, 13][..]));
        for malformed in [&msg[..4], &msg[..10], &[1, 1, 0, 0, 0, b'!'][..]] {
            assert!(decode(malformed).is_err());
        }
    }

    #[tokio::test]
    async fn a_blocked_consumer_holds_the_credit_on_its_pipe() {
        use futures::FutureExt;

        let (mut client, mut server) = tokio::io::duplex(2048);
        let (entered, waiting) = oneshot::channel();
        let (resume, resumed) = std::sync::mpsc::channel();
        let (stop, mut stopped) = oneshot::channel();
        let reader = std::thread::spawn(move || {
            let mut entered = Some(entered);
            let mut cursor = 0;
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(follow(
                    &mut client,
                    "s",
                    &mut cursor,
                    &mut |event| {
                        if let Output::Data { .. } = event {
                            entered.take().unwrap().send(()).unwrap();
                            resumed.recv().unwrap();
                        }
                    },
                    &mut stopped,
                ))
                .unwrap();
            cursor
        });
        assert_eq!(read_frame(&mut server).await.unwrap()[0], 3);
        assert_eq!(read_frame(&mut server).await.unwrap()[0], 2);
        let data = packet(1, 0, b"credit");
        server.write_u32_le(data.len() as u32).await.unwrap();
        server.write_all(&data).await.unwrap();
        waiting.await.unwrap();
        assert!(read_frame(&mut server).now_or_never().is_none());
        resume.send(()).unwrap();
        let credit = read_frame(&mut server).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&credit[5..]).unwrap()["credit"],
            6
        );
        drop(stop);
        assert_eq!(read_frame(&mut server).await.unwrap()[0], 5);
        assert_eq!(reader.join().unwrap(), 6);
    }

    #[tokio::test]
    async fn gap_and_consumed_bytes_determine_resume_and_credit() {
        let (mut client, mut server) = tokio::io::duplex(2048);
        let (delivered, observed) = oneshot::channel();
        let mut delivered = Some(delivered);
        let peer = async {
            let sub = read_frame(&mut server).await.unwrap();
            assert_eq!(sub[0], 3);
            assert_eq!(
                serde_json::from_slice::<Value>(&sub[5..]).unwrap()["cursor"],
                9
            );
            let window = read_frame(&mut server).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&window[5..]).unwrap()["credit"],
                WINDOW
            );
            for frame in [packet(4, 50, &[]), packet(1, 50, b"abc")] {
                server.write_u32_le(frame.len() as u32).await.unwrap();
                server.write_all(&frame).await.unwrap();
            }
            observed.await.unwrap();
            let credit = read_frame(&mut server).await.unwrap();
            assert_eq!(credit[0], 2);
            assert_eq!(
                serde_json::from_slice::<Value>(&credit[5..]).unwrap()["credit"],
                3
            );
            drop(server);
        };
        let mut cursor = 9;
        let mut sink = |event: Output<'_>| match event {
            Output::Gap { cursor } => assert_eq!(cursor, 50),
            Output::Data { cursor, bytes } => {
                assert_eq!((cursor, bytes), (50, &b"abc"[..]));
                delivered.take().unwrap().send(()).unwrap();
            }
            _ => {}
        };
        let (_stop, mut stopped) = oneshot::channel();
        let (_, result) = tokio::join!(
            peer,
            follow(&mut client, "s", &mut cursor, &mut sink, &mut stopped)
        );
        assert!(result.is_err());
        assert_eq!(cursor, 53);
        // The next pipe starts exactly after the last consumed bytes. Closing it while
        // idle must unsubscribe without waiting for another byte of terminal output.
        let (mut client, mut server) = tokio::io::duplex(2048);
        let (stop, mut stopped) = oneshot::channel();
        let peer = async {
            let sub = read_frame(&mut server).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&sub[5..]).unwrap()["cursor"],
                53
            );
            assert_eq!(read_frame(&mut server).await.unwrap()[0], 2);
            drop(stop);
            assert_eq!(read_frame(&mut server).await.unwrap()[0], 5);
        };
        let (_, result) = tokio::join!(
            peer,
            follow(&mut client, "s", &mut cursor, &mut sink, &mut stopped)
        );
        result.unwrap();
    }
}
