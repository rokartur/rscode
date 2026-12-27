//! Opt-in recorder for port/fixtures/remote/transcript.md. Only connect to a disposable local REH.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::{env, fs, thread};

use anyhow::{Result, ensure};
use remote::connection::{Address, CONNECT_TIMEOUT, Client};
use remote::environment::{OS_LINUX, environment_data};
use remote::frame::{FrameType, HEADER_LENGTH};
use remote::management::Management;

fn mask(bytes: &mut [u8], value: &str, label: &str) -> Result<()> {
    ensure!(value.len() >= label.len(), "unexpected length for {label}");
    let mut found = false;
    while let Some(at) = bytes.windows(value.len()).position(|w| w == value.as_bytes()) {
        let field = &mut bytes[at..at + value.len()];
        field.fill(b'_');
        field[..label.len()].copy_from_slice(label.as_bytes());
        ensure!(field != value.as_bytes(), "unexpected placeholder in {label}");
        found = true;
    }
    ensure!(found, "missing field {label}");
    Ok(())
}

// Relay one complete unit at a time in the same order used by replays_recorded_pr277_server_transcript.
// The OS can split a frame between reads or coalesce the upgrade and the first frame.
fn capture(listener: TcpListener, port: u16) -> Result<Vec<u8>> {
    let (socket, _) = listener.accept()?;
    drop(listener);
    let mut client = BufReader::new(socket);
    let mut server = BufReader::new(TcpStream::connect(("127.0.0.1", port))?);
    for socket in [client.get_ref(), server.get_ref()] {
        socket.set_read_timeout(Some(CONNECT_TIMEOUT))?;
        socket.set_write_timeout(Some(CONNECT_TIMEOUT))?;
    }
    let mut recording = Vec::new();
    let mut secrets = Vec::new();
    // Upgrade, auth/sign, connectionType/ok, context+Initialize/Initialize, getEnvironmentData/reply, disconnect.
    for (step, &side) in b"CSCSCSCCSCSC".iter().enumerate() {
        let (from, to) = if side == b'C' {
            (&mut client, &mut server)
        } else {
            (&mut server, &mut client)
        };
        let mut unit = Vec::new();
        if step < 2 {
            while !unit.ends_with(b"\r\n\r\n") {
                ensure!(
                    from.by_ref().take(65536).read_until(b'\n', &mut unit)? > 0 && unit.len() < 65536,
                    "invalid upgrade"
                );
            }
            let (header, label) = if step == 0 {
                ("Sec-WebSocket-Key", "NONCE")
            } else {
                ("Sec-WebSocket-Accept", "ACCEPT")
            };
            let headers = std::str::from_utf8(&unit)?;
            let value = headers
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case(header))
                .ok_or_else(|| anyhow::anyhow!("missing {header}"))?;
            secrets.push((value.1.trim().to_owned(), label));
        } else {
            loop {
                unit.resize(HEADER_LENGTH, 0);
                from.read_exact(&mut unit)?;
                let len = u32::from_be_bytes(unit[9..13].try_into()?) as usize;
                ensure!(len <= 16 * 1024 * 1024, "oversize frame");
                unit.resize(HEADER_LENGTH + len, 0);
                from.read_exact(&mut unit[HEADER_LENGTH..])?;
                if ![FrameType::Ack as u8, FrameType::KeepAlive as u8].contains(&unit[0]) {
                    break;
                }
                to.get_mut().write_all(&unit)?;
            }
            let kind = match step {
                2..=5 => FrameType::Control,
                6..=10 => FrameType::Regular,
                _ => FrameType::Disconnect,
            };
            ensure!(unit[0] == kind as u8, "expected {kind:?} at step {step}");
            if step == 2 || step == 3 {
                let message: serde_json::Value = serde_json::from_slice(&unit[HEADER_LENGTH..])?;
                let field = |key: &str| message[key].as_str().map(str::to_owned).ok_or_else(|| anyhow::anyhow!("missing {key}"));
                if step == 2 {
                    secrets.push((field("data")?, "CLIENT_SIGN_DATA"));
                } else {
                    secrets.push((field("data")?, "SERVER_SIGN_DATA"));
                    secrets.push((field("signedData")?, "SERVER_SIGNED_DATA"));
                }
            }
        }
        to.get_mut().write_all(&unit)?;
        recording.push(side);
        recording.extend((unit.len() as u32).to_be_bytes());
        recording.extend(unit);
    }
    for (value, label) in secrets {
        mask(&mut recording, &value, label)?;
    }
    Ok(recording)
}

#[test]
#[ignore = "requires the local Linux server described in port/fixtures/remote/transcript.md"]
fn record_management() -> Result<()> {
    let token = fs::read_to_string(env::var("REMOTE_RECORD_TOKEN_FILE")?)?;
    let token = token.trim();
    let commit = env::var("REMOTE_RECORD_COMMIT")?;
    let port = env::var("REMOTE_RECORD_PORT")?.parse()?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = Address {
        host: "127.0.0.1".into(),
        port: listener.local_addr()?.port(),
        connection_token: Some(token.into()),
    };

    let client = Client {
        commit: Some(commit.clone()),
        quality: Some("stable".into()),
    };
    let request = thread::spawn(move || -> Result<_> {
        let authority = "ssh-remote+vsr-test";
        let management = Management::connect(address, client, authority, "renderer")?;
        let data = environment_data(&management, authority)?;
        management.close();
        ensure!(data.0["os"].as_u64() == Some(OS_LINUX) && data.pid() > 0 && !data.path("userHome").is_empty());
        Ok(management.reconnection_token.clone())
    });
    let mut recording = capture(listener, port)?;
    let reconnection_token = request.join().expect("management client")?;
    mask(&mut recording, token, "CONNECTION_TOKEN")?;
    mask(&mut recording, &commit, "COMMIT")?;
    mask(&mut recording, &reconnection_token, "RECONNECTION_TOKEN")?;
    let home = env::var("HOME")?;
    ensure!(
        !home.is_empty() && !recording.windows(home.len()).any(|w| w == home.as_bytes()),
        "local home in transcript"
    );
    fs::File::create_new(env::var("REMOTE_RECORD")?)?.write_all(&recording)?;
    Ok(())
}
