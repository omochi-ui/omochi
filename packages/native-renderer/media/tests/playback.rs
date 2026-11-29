//! Run on a native host with libmpv installed (including headless CI).
use omochi_renderer_media::Player;
use std::time::{Duration, Instant};

fn data_url(mime: &str, bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut url = format!("data:{mime},");
    for byte in bytes {
        write!(&mut url, "%{byte:02X}").unwrap();
    }
    url
}
fn wait_for(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "media state timed out"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "requires the native libmpv playback runtime"]
fn decode_video_play_pause_and_seek() {
    let mut clip = b"YUV4MPEG2 W16 H16 F10:1 Ip A1:1 C420jpeg\n".to_vec();
    for index in 0..30 {
        clip.extend_from_slice(b"FRAME\n");
        clip.extend_from_slice(&[if index < 10 { 80 } else { 200 }; 256]);
        clip.extend_from_slice(&[128; 128]);
    }
    let (mut player, updates) =
        Player::open_notifying(&data_url("video/x-yuv4mpeg", &clip), true).unwrap();
    wait_for(|| {
        if updates.try_recv().is_err() {
            return false;
        }
        assert_eq!(player.error(), None);
        player.playback_ready()
            && player.dimensions() == Some((16, 16))
            && player.frame(32, 32).is_some_and(|pixels| {
                let center = &pixels[(16 * 32 + 16) * 4..][..4];
                (40..120).contains(&center[0]) && center[3] == 255
            })
    });
    assert!(player.paused());
    assert!((player.duration() - 3.).abs() < 0.2);
    player.set_paused(false).unwrap();
    wait_for(|| player.position() > 0.1);
    player.set_paused(true).unwrap();
    player.seek(1.5).unwrap();
    wait_for(|| {
        if updates.try_recv().is_err() {
            return false;
        }
        assert_eq!(player.error(), None);
        (player.position() - 1.5).abs() < 0.2
            && player.frame(32, 32).is_some_and(|pixels| {
                let center = &pixels[(16 * 32 + 16) * 4..][..4];
                center[0] > 160 && center[3] == 255
            })
    });
}

#[test]
#[ignore = "requires the native libmpv playback runtime"]
fn load_audio_duration() {
    let samples = vec![0u8; 16000];
    let mut wav = b"RIFF".to_vec();
    wav.extend_from_slice(&(36 + samples.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&8000u32.to_le_bytes());
    wav.extend_from_slice(&16000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples.len() as u32).to_le_bytes());
    wav.extend_from_slice(&samples);
    let player = Player::open(&data_url("audio/wav", &wav), false).unwrap();
    wait_for(|| {
        assert_eq!(player.error(), None);
        player.playback_ready() && (player.duration() - 1.).abs() < 0.02
    });
}

#[test]
#[ignore = "requires the native libmpv playback runtime"]
fn invalid_media_reports_a_decoder_error() {
    let player = Player::open("data:application/octet-stream,unsupported", true).unwrap();
    wait_for(|| player.error().is_some());
}

#[test]
#[ignore = "requires the native libmpv playback runtime and loopback"]
fn drop_interrupts_a_pending_media_open() {
    use std::{
        io::{ErrorKind, Read},
        net::TcpListener,
        sync::mpsc,
        thread,
    };

    // Isolate proxy configuration from the other tests and libmpv threads.
    if ["NO_PROXY", "no_proxy"]
        .iter()
        .any(|key| std::env::var(key).as_deref() != Ok("127.0.0.1"))
    {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                stringify!(drop_interrupts_a_pending_media_open),
            ])
            .env("NO_PROXY", "127.0.0.1")
            .env("no_proxy", "127.0.0.1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/clip", listener.local_addr().unwrap());
    let players: Vec<_> = (0..4).map(|_| Player::open(&url, false).unwrap()).collect();
    let mut sockets = Vec::new();
    wait_for(|| {
        if let Ok((socket, _)) = listener.accept() {
            sockets.push(socket);
        }
        sockets.len() == players.len()
    });
    let (closed, done) = mpsc::channel();
    let teardown = thread::spawn(move || {
        drop(players);
        let _ = closed.send(());
    });
    // All four server sockets stay open and send no response. A replacement
    // must reach the server without waiting for an obsolete request to time out.
    done.recv_timeout(Duration::from_secs(2)).unwrap();
    teardown.join().unwrap();
    for mut socket in sockets {
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        // Consume any request bytes, then observe that cancellation closed the peer.
        match socket.read_to_end(&mut Vec::new()) {
            Ok(_) => (),
            Err(e) if e.kind() == ErrorKind::ConnectionReset => (),
            Err(e) => panic!("cancelled request remained open: {e}"),
        }
    }
    let replacement = Player::open(&url, false).unwrap();
    wait_for(|| listener.accept().is_ok());
    drop(replacement);
}
