use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde_json::Value;
use tokio_tungstenite::connect_async;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures");

fn blimey() -> Command {
    Command::new(env!("CARGO_BIN_EXE_blimey"))
}

fn fire(show: &str, args: &[&str]) -> Output {
    blimey()
        .arg("fire")
        .arg(format!("{FIXTURES}/shows/{show}"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn setting_a_look_by_name_matches_the_reference_dump() {
    let output = fire(
        "four-washes",
        &["--set", "all-wash", "color=deep-blue", "dimmer=60%"],
    );

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let reference = fs::read_to_string(format!(
        "{FIXTURES}/dumps/four-washes-all-wash-deep-blue-60.dump"
    ))
    .unwrap();
    assert_eq!(String::from_utf8(output.stdout).unwrap(), reference);
}

#[test]
fn overlapping_addresses_are_rejected_at_load() {
    let output = fire(
        "overlapping-addresses",
        &["--set", "wash-a", "color=#ff0000"],
    );

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(r#"fixtures "wash-a" (DMX 1-16) and "wash-b" (DMX 16-31) overlap"#),
        "{stderr}"
    );
}

#[test]
fn an_unknown_target_names_itself() {
    let output = fire("four-washes", &["--set", "back-wash", "color=deep-blue"]);

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "error: --set back-wash: \"back-wash\" is neither a fixture nor a group in the rig\n"
    );
}

#[test]
fn a_target_without_settings_is_refused() {
    let output = fire(
        "four-washes",
        &["--set", "wash-1", "wash-2", "color=deep-blue"],
    );

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "error: --set wash-1: give at least one key=value, e.g. --set wash-1 color=red\n"
    );
}

/// Kills the streaming engine when the test ends, pass or fail.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

#[test]
fn the_engine_keeps_serving_when_its_stdout_is_closed() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut child = blimey()
        .arg("fire")
        .arg(format!("{FIXTURES}/shows/four-washes"))
        .args(["--set", "all-wash", "color=deep-blue"])
        .args(["--listen", &format!("127.0.0.1:{port}")])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let mut engine = Running(child);

    let deadline = Instant::now() + Duration::from_secs(5);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(
            Instant::now() < deadline,
            "the engine never started serving"
        );
        thread::sleep(Duration::from_millis(20));
    }
    thread::sleep(Duration::from_millis(200));

    assert!(
        engine.0.try_wait().unwrap().is_none(),
        "the engine died after printing its banner to a closed stdout"
    );
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// The status line of the engine's answer to MIDI posted to its API.
fn post_midi(address: &str, message: &[u8]) -> String {
    let body = serde_json::json!({ "message": message }).to_string();
    let mut stream = TcpStream::connect(address).expect("the engine is gone");
    write!(
        stream,
        "POST /api/midi HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response.lines().next().unwrap_or_default().to_string()
}

/// A log the engine can't write, such as a launchd log on a full disk, must not stop the light:
/// selecting a song and reloading the show both log a line from the render loop.
#[test]
fn the_engine_keeps_rendering_when_its_stderr_can_no_longer_be_written() {
    let show = std::env::temp_dir().join(format!("blimey-closed-stderr-{}", std::process::id()));
    let _ = fs::remove_dir_all(&show);
    copy_dir(Path::new(&format!("{FIXTURES}/shows/cues")), &show);
    let mut child = blimey()
        .arg("fire")
        .arg(&show)
        .args(["--set", "dimmer-par", "dimmer=0%"])
        .args(["--listen", "127.0.0.1:0", "--edit"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut banner = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut banner)
        .unwrap();
    drop(child.stderr.take());
    let mut engine = Running(child);
    let address = banner
        .trim()
        .strip_prefix("streaming on ws://")
        .and_then(|url| url.strip_suffix("/ws"))
        .unwrap()
        .to_string();

    let selected = post_midi(&address, &[0xC1, 1]);
    let song = show.join("songs/first.yaml");
    let edited = fs::read_to_string(&song).unwrap() + "\n";
    fs::write(&song, edited).unwrap();
    thread::sleep(Duration::from_millis(300));

    assert!(selected.contains("204"), "{selected}");
    assert!(
        engine.0.try_wait().unwrap().is_none(),
        "the engine died writing its log to a closed stderr"
    );
    let fired = post_midi(&address, &[0x91, 37, 127]);
    assert!(fired.contains("204"), "{fired}");
    fs::remove_dir_all(show).unwrap();
}

#[tokio::test]
async fn streams_the_rig_then_frames_with_output_and_preview_colours() {
    let child = blimey()
        .arg("fire")
        .arg(format!("{FIXTURES}/shows/four-washes"))
        .args([
            "--set",
            "outer-wash",
            "color=#ff0000",
            "dimmer=100%",
            "--listen",
            "127.0.0.1:0",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut engine = Running(child);
    let mut banner = String::new();
    BufReader::new(engine.0.stdout.take().unwrap())
        .read_line(&mut banner)
        .unwrap();
    let url = banner.trim().strip_prefix("streaming on ").unwrap();

    let (mut socket, _) = connect_async(url).await.unwrap();
    let mut next = async || -> Value {
        let message = socket.next().await.unwrap().unwrap();
        serde_json::from_str(message.to_text().unwrap()).unwrap()
    };

    let rig = next().await;
    assert_eq!(rig["type"], "rig");
    assert_eq!(rig["protocol"], 1);
    assert_eq!(rig["fixtures"][3]["name"], "wash-4");
    assert_eq!(rig["fixtures"][3]["address"], 101);
    assert_eq!(rig["fixtures"][3]["channels"][0], "Red 1");
    assert_eq!(rig["fixtures"][0]["pixels"].as_array().unwrap().len(), 4);
    assert_eq!(rig["groups"]["outer-wash"][1], "wash-4");

    let first = next().await;
    let second = next().await;
    assert_eq!(first["type"], "frame");
    assert!(second["at_ms"].as_u64() > first["at_ms"].as_u64());
    let dmx = second["dmx"].as_array().unwrap();
    assert_eq!(dmx.len(), 512);
    assert_eq!(
        (dmx[0].as_u64(), dmx[16].as_u64(), dmx[100].as_u64()),
        (Some(255), Some(0), Some(255))
    );
    assert_eq!(second["pixels"]["wash-1"][3], "#ff0000");
    assert_eq!(second["pixels"]["wash-2"][0], "#000000");
    assert_eq!(second["song"], Value::Null, "fire selects no song");
    assert_eq!(second["cues"], serde_json::json!([]));
    assert_eq!(second["master"], 1.0);
}
